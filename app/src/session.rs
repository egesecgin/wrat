//! The one thread that records. It owns the microphone, the visualizer state
//! and the take in flight, hears about hotkeys and clicks as messages, and
//! tells the windows what to show. Nothing else touches audio, so there is
//! nothing to lock and nothing a slow window can stall.

use crate::viz::{self, Signal};
use rune::{LiveText, Pixels};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wrat_core::audio::{self, Capture, SystemState};
use wrat_core::config::Config;
use wrat_core::hotkeys::Fired;
use wrat_core::take::{self, TakeDone, TakeJob};
use wrat_core::{clipboard, history, paste};

/// Our own bundle id: dictating into wrat's own window isn't a thing.
pub const BUNDLE_ID: &str = "dev.wrat.desk";

pub enum Cmd {
    /// A global hotkey did something.
    Fired(Fired),
    /// Start or finish from a click or the menu. `Some(src)` pins the source.
    Toggle(Option<&'static str>),
    /// Throw the take away.
    Cancel,
    /// Settings were changed in a window: read them again.
    ConfigChanged,
    /// The main window is showing and wants a living preview.
    Preview(bool),
    Quit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Recording,
    Transcribing { polishing: bool },
    Done { pasted: bool },
    Failed(String),
}

/// Everything a window needs to draw the current state.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub phase: Phase,
    /// "mic", "system" or "mic+sys".
    pub source: &'static str,
    pub device: String,
    /// Something worth saying that isn't an error (waiting for a permission).
    pub notice: Option<String>,
    /// The latest transcript, and what was said before clean-up changed it.
    pub last: Option<String>,
    pub raw: Option<String>,
    /// A problem that didn't cost the transcript (could not paste, ...).
    pub warning: Option<String>,
    pub seconds: f32,
}

impl Default for Status {
    fn default() -> Self {
        Status {
            phase: Phase::Idle,
            source: "mic",
            device: String::new(),
            notice: None,
            last: None,
            raw: None,
            warning: None,
            seconds: 0.0,
        }
    }
}

/// Where the session draws and whom it tells.
pub struct Outputs {
    pub publish: Box<dyn Fn(Status) + Send>,
    pub history_changed: Box<dyn Fn() + Send>,
    /// The capsule's graph and the main window's big one.
    pub capsule: Pixels,
    pub stage: Pixels,
    pub clock: LiveText,
}

/// Points. The capsule's outer size for each setting.
pub fn capsule_size(size: &str) -> (f32, f32) {
    match size {
        "small" => (196.0, 34.0),
        "large" => (348.0, 52.0),
        _ => (256.0, 42.0),
    }
}

/// Points. The part of the capsule the graph gets.
pub fn capsule_graph(size: &str) -> (f32, f32) {
    let (w, h) = capsule_size(size);
    (w - 86.0, h - 14.0)
}

/// Points. The main window's graph.
pub const STAGE: (f32, f32) = (520.0, 150.0);
/// Images are drawn at twice their point size, crisp on any display.
const SCALE: f32 = 2.0;

/// Start the session thread. The channel is made by the caller, because the
/// windows that send on it have to exist before the session can talk to them.
pub fn spawn(rx: Receiver<Cmd>, out: Outputs) {
    std::thread::Builder::new()
        .name("wrat-session".into())
        .spawn(move || Session::new(out).run(rx))
        .expect("could not start the session thread");
}

struct Session {
    out: Outputs,
    cfg: Config,
    status: Status,
    capture: Option<Capture>,
    signals: [Signal; 2],
    live: usize,
    /// The app the take should go back to, noted when it starts.
    front: Option<String>,
    command: bool,
    job: Option<Receiver<Result<TakeDone, String>>>,
    stage: Arc<AtomicU8>,
    kept: Option<std::path::PathBuf>,
    /// When the capsule should stop showing "copied" or an error.
    settle_at: Option<Instant>,
    take_started: Instant,
    last_checkpoint: Instant,
    last_clock: u32,
    /// The preview's stand-in voice, and how long it has been talking.
    preview: bool,
    demo: VecDeque<f32>,
    demo_t: f32,
}

impl Session {
    fn new(out: Outputs) -> Session {
        Session {
            out,
            cfg: Config::load(),
            status: Status::default(),
            capture: None,
            signals: [Signal::new(16_000), Signal::new(16_000)],
            live: 0,
            front: None,
            command: false,
            job: None,
            stage: Arc::new(AtomicU8::new(0)),
            kept: None,
            settle_at: None,
            take_started: Instant::now(),
            last_checkpoint: Instant::now(),
            last_clock: u32::MAX,
            preview: false,
            demo: VecDeque::new(),
            demo_t: 0.0,
        }
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        let mut last = Instant::now();
        loop {
            // Asleep unless something moves: an idle wrat costs nothing.
            let wait = if self.capture.is_some() || self.preview {
                Some(Duration::from_millis(16))
            } else if self.job.is_some() || self.settle_at.is_some() {
                Some(Duration::from_millis(50))
            } else {
                None
            };
            let first = match wait {
                Some(d) => match rx.recv_timeout(d.saturating_sub(last.elapsed())) {
                    Ok(cmd) => Some(cmd),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(cmd) => {
                        last = Instant::now();
                        Some(cmd)
                    }
                    Err(_) => return,
                },
            };
            for cmd in first.into_iter().chain(rx.try_iter()) {
                if !self.handle(cmd) {
                    return;
                }
            }
            let dt = last.elapsed().as_secs_f32().min(0.1);
            last = Instant::now();
            self.tick(dt);
        }
    }

    fn handle(&mut self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Fired(Fired::Press(source)) | Cmd::Toggle(source) => match self.status.phase {
                Phase::Recording => self.stop(),
                // Let it finish; a second take can wait two seconds.
                Phase::Transcribing { .. } => {}
                _ => self.start(source),
            },
            // Push-to-talk let go: only ever ends a take, never starts one.
            Cmd::Fired(Fired::Release) => {
                if self.status.phase == Phase::Recording {
                    self.stop();
                }
            }
            Cmd::Cancel => {
                if self.capture.take().is_some() {
                    self.set_phase(Phase::Idle);
                }
            }
            Cmd::ConfigChanged => self.cfg = Config::load(),
            Cmd::Preview(on) => {
                self.preview = on;
                if on && self.capture.is_none() {
                    self.signals[0].reset(16_000);
                }
            }
            Cmd::Quit => {
                self.capture = None;
                return false;
            }
        }
        true
    }

    fn publish(&self) {
        (self.out.publish)(self.status.clone());
    }

    fn set_phase(&mut self, phase: Phase) {
        self.settle_at = match &phase {
            Phase::Done { .. } => Some(Instant::now() + Duration::from_millis(1700)),
            Phase::Failed(_) => Some(Instant::now() + Duration::from_millis(4200)),
            _ => None,
        };
        if phase == Phase::Idle {
            self.status.notice = None;
        }
        self.status.phase = phase;
        self.publish();
    }

    fn start(&mut self, pinned: Option<&'static str>) {
        // Another window, or the terminal app, may have changed the settings.
        self.cfg.refresh();
        self.command = pinned == Some("command");
        let source = match pinned {
            Some("desktop") => "desktop",
            Some("both") => "both",
            _ => self.cfg.source(),
        };
        // Where you are right now is where the words go back to. Noted before
        // anything else happens, and never our own window.
        self.front = front_app().filter(|id| id != BUNDLE_ID);

        let path = take::new_recording_path();
        match Capture::start_with(
            self.cfg.device.as_deref(),
            &path,
            audio::Source::from_name(source),
            self.cfg.desktop_device.as_deref(),
        ) {
            Ok(cap) => {
                self.live = cap.labels.len().clamp(1, 2);
                for (signal, rate) in self.signals.iter_mut().zip(cap.rates) {
                    signal.reset(rate);
                }
                self.status = Status {
                    phase: Phase::Recording,
                    source: match source {
                        "desktop" => "system",
                        "both" if self.live == 2 => "mic+sys",
                        _ => "mic",
                    },
                    device: cap.device_name.clone(),
                    notice: cap.warning.clone(),
                    last: self.status.last.take(),
                    raw: self.status.raw.take(),
                    warning: None,
                    seconds: 0.0,
                };
                self.capture = Some(cap);
                self.take_started = Instant::now();
                self.last_checkpoint = Instant::now();
                self.last_clock = u32::MAX;
                self.settle_at = None;
                self.out.clock.set("0:00");
                self.publish();
            }
            Err(e) => self.set_phase(Phase::Failed(e)),
        }
    }

    fn stop(&mut self) {
        let Some(capture) = self.capture.take() else { return };
        let (wav, seconds) = match capture.finish() {
            Ok(pair) => pair,
            Err(e) => return self.set_phase(Phase::Failed(e)),
        };
        if seconds < take::MIN_RECORDING_SECS {
            let _ = std::fs::remove_file(&wav);
            // A slipped finger, not a failed dictation: just go away.
            return self.set_phase(Phase::Idle);
        }
        self.status.seconds = seconds;
        let job = TakeJob::from_cfg(&self.cfg, wav, self.front.clone(), self.command);
        self.kept = job.archive.clone();
        let stage = self.stage.clone();
        stage.store(take::STAGE_TRANSCRIBING, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(job.run(&stage));
        });
        self.job = Some(rx);
        self.set_phase(Phase::Transcribing { polishing: false });
    }

    fn tick(&mut self, dt: f32) {
        if let Some(cap) = &self.capture {
            for (i, signal) in self.signals.iter_mut().enumerate().take(self.live) {
                let track = &cap.shared.tracks[i];
                if let Ok(samples) = track.viz.lock() {
                    signal.feed(&samples, track.level(), dt);
                }
            }
            let seconds = cap.seconds();
            self.status.seconds = seconds;
            let whole = seconds as u32;
            if whole != self.last_clock {
                self.last_clock = whole;
                self.out.clock.set(format!("{}:{:02}", whole / 60, whole % 60));
            }
            if self.last_checkpoint.elapsed() > Duration::from_secs(5) {
                self.last_checkpoint = Instant::now();
                cap.checkpoint();
            }
            // The system side fails without errors; say what is going on.
            let waited = self.take_started.elapsed();
            let notice = match cap.system_state() {
                SystemState::Waiting if waited > Duration::from_millis(1500) => {
                    Some("Waiting for system audio. If macOS is asking, allow Wrat Audio.".to_string())
                }
                SystemState::Silent if waited > Duration::from_secs(4) => {
                    Some("System audio is silent: nothing playing, or not allowed yet.".to_string())
                }
                SystemState::Waiting | SystemState::Silent => self.status.notice.clone(),
                _ => cap.warning.clone(),
            };
            let died = cap.error();
            if notice != self.status.notice {
                self.status.notice = notice;
                self.publish();
            }
            self.draw();
            if let Some(e) = died {
                // The device went away mid-sentence. What was said so far is
                // still worth transcribing.
                self.status.warning = Some(e);
                self.stop();
            }
        } else if self.preview {
            self.demo_t += dt;
            let peak = viz::demo_voice(&mut self.demo, self.demo_t, dt, 16_000);
            self.signals[0].feed(&self.demo, peak, dt);
            self.draw_stage(1);
        }

        if let Some(rx) = &self.job {
            let polishing = self.stage.load(Ordering::Relaxed) == take::STAGE_POLISHING;
            if self.status.phase == (Phase::Transcribing { polishing: !polishing }) {
                self.status.phase = Phase::Transcribing { polishing };
                self.publish();
            }
            match rx.try_recv() {
                Ok(result) => {
                    self.job = None;
                    self.finished(result);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    self.set_phase(Phase::Failed("the transcription stopped unexpectedly".into()));
                }
            }
        }

        if self.settle_at.is_some_and(|at| Instant::now() >= at) {
            self.set_phase(Phase::Idle);
        }
    }

    fn finished(&mut self, result: Result<TakeDone, String>) {
        let done = match result {
            Ok(done) if done.text.trim().is_empty() => {
                let why = if self.status.source != "mic" && cfg!(target_os = "macos") {
                    "Nothing was captured. Allow Wrat Audio under Privacy & Security > System Audio Recording."
                } else {
                    "No speech detected."
                };
                return self.set_phase(Phase::Failed(why.into()));
            }
            Ok(done) => done,
            Err(e) => return self.set_phase(Phase::Failed(e)),
        };
        if let Err(e) = clipboard::copy(&done.text) {
            self.status.last = Some(done.text);
            return self.set_phase(Phase::Failed(e));
        }
        let mut warning = done.warning.or(self.status.warning.take());
        let mut pasted = false;
        if (self.cfg.auto_paste || self.command) && self.front.is_some() {
            match paste_back(self.front.as_deref().unwrap_or_default()) {
                Ok(()) => pasted = true,
                Err(e) => warning = warning.or(Some(e)),
            }
        }
        history::append(&history::Entry {
            text: done.text.clone(),
            timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            engine: self.cfg.engine.clone(),
            model: self.cfg.model_for(&self.cfg.engine),
            audio: TakeJob::kept(self.kept.as_ref()).map(|p| p.to_string_lossy().to_string()),
        });
        if self.cfg.keep_days > 0 {
            history::prune_recordings(self.cfg.keep_days);
        }
        self.status.last = Some(done.text);
        self.status.raw = done.raw;
        self.status.warning = warning;
        self.command = false;
        (self.out.history_changed)();
        self.set_phase(Phase::Done { pasted });
    }

    fn draw(&mut self) {
        let pal = wrat_core::palette::by_name(&self.cfg.theme);
        let (w, h) = capsule_graph(&self.cfg.desk.size);
        let (w, h) = ((w * SCALE) as usize, (h * SCALE) as usize);
        let view = self.cfg.desk.viz.as_str();
        let rgba = if self.live == 2 {
            // Mic and system side by side, each in its own half.
            let gap = (6.0 * SCALE) as usize;
            let half = (w - gap) / 2;
            let left = viz::render(view, &self.signals[0], pal, half, h, SCALE);
            let right = viz::render(view, &self.signals[1], pal, half, h, SCALE);
            let mut out = vec![0u8; w * h * 4];
            for y in 0..h {
                let row = y * w * 4;
                out[row..row + half * 4].copy_from_slice(&left[y * half * 4..(y + 1) * half * 4]);
                let at = row + (w - half) * 4;
                out[at..at + half * 4].copy_from_slice(&right[y * half * 4..(y + 1) * half * 4]);
            }
            out
        } else {
            viz::render(view, &self.signals[0], pal, w, h, SCALE)
        };
        self.out.capsule.set(w as u32, h as u32, rgba);
        if self.preview {
            self.draw_stage(self.live);
        }
    }

    fn draw_stage(&mut self, live: usize) {
        let pal = wrat_core::palette::by_name(&self.cfg.theme);
        let (w, h) = ((STAGE.0 * SCALE) as usize, (STAGE.1 * SCALE) as usize);
        let _ = live;
        let signal = &self.signals[0];
        self.out.stage.set(w as u32, h as u32, viz::render(&self.cfg.desk.viz, signal, pal, w, h, SCALE));
    }
}

/// The app in front right now.
fn front_app() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        paste::frontmost()
    }
    #[cfg(not(target_os = "macos"))]
    {
        paste::remember_front_app();
        paste::front_app()
    }
}

/// Put the clipboard into the app the take came from.
fn paste_back(app: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        // The capsule never took focus, so that app is normally still in
        // front and the key press goes straight to it. If you clicked away
        // meanwhile, switch back first.
        if paste::frontmost().as_deref() != Some(app) {
            let _ = std::process::Command::new("open").args(["-b", app]).status();
            std::thread::sleep(Duration::from_millis(220));
        }
        paste::paste_here()
    }
    #[cfg(not(target_os = "macos"))]
    {
        paste::paste_into(app)
    }
}
