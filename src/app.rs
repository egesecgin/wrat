use crate::audio::{self, Capture};
use crate::config::Config;
use crate::dsp::Spectro;
use crate::engine::{self, Job, ModelStatus};
use crate::onboard::{self, Combo, HotkeyPhase, InputKind, Onboard, Step};
use crate::{clipboard, history, service, ui};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::DefaultTerminal;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(33);
const SILENT_SYSTEM_AUDIO: &str = "system audio is pure silence: nothing playing, or the terminal \
     needs System Settings → Privacy & Security → Screen & System Audio Recording";
const MIN_RECORDING_SECS: f32 = 0.4;

#[derive(Clone, Copy, PartialEq)]
pub enum Screen {
    Record,
    Transcribing,
    Result,
    /// Finished and copied: the window shrinks to a tiny idle badge and waits
    /// for the next hotkey tap (or `h`/`s` to look around).
    Tucked,
    Settings,
    History,
    Onboard,
}

#[derive(Clone, Copy, PartialEq)]
pub enum VizMode {
    Waterfall,
    Ridge,
    Bars,
    Rings,
    Duo,
    Lissa,
    Matrix,
    Swarm,
    Flame,
    Plasma,
    Warp,
    Scope,
}

impl VizMode {
    pub const ALL: [VizMode; 12] = [
        VizMode::Waterfall,
        VizMode::Ridge,
        VizMode::Bars,
        VizMode::Rings,
        VizMode::Duo,
        VizMode::Lissa,
        VizMode::Matrix,
        VizMode::Swarm,
        VizMode::Flame,
        VizMode::Plasma,
        VizMode::Warp,
        VizMode::Scope,
    ];

    pub fn name(self) -> &'static str {
        match self {
            VizMode::Waterfall => "waterfall",
            VizMode::Ridge => "ridge",
            VizMode::Bars => "bars",
            VizMode::Rings => "rings",
            VizMode::Duo => "duo",
            VizMode::Lissa => "lissa",
            VizMode::Matrix => "matrix",
            VizMode::Swarm => "swarm",
            VizMode::Flame => "flame",
            VizMode::Plasma => "plasma",
            VizMode::Warp => "warp",
            VizMode::Scope => "scope",
        }
    }

    pub fn from_name(name: &str) -> VizMode {
        Self::ALL
            .into_iter()
            .find(|m| m.name() == name)
            .unwrap_or(VizMode::Waterfall)
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|m| *m == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// Clickable region registered during draw; mouse events hit-test against it.
#[derive(Clone)]
pub enum Hit {
    /// Behave exactly as if this key was pressed.
    Key(KeyCode),
    /// Hover/click a row in a settings panel.
    SettingsRow { panel: usize, row: usize },
    /// Hover/click a row in the current onboarding list.
    OnboardRow(usize),
    /// The visualizer area on the record screen.
    Viz,
    /// An entry in the open right-click dropdown.
    DropdownItem(usize),
    /// A row in the history list.
    HistoryRow(usize),
}

/// A randomly-chosen exit animation in flight.
pub struct ExitAnim {
    pub started: Instant,
    pub fx: ui::viz::ExitFx,
    pub seed: u32,
}

/// The "copied" animation in flight. The seed drives everything the effect
/// varies (symmetry, spin, colors), so it is rolled fresh for every play.
pub struct FinishAnim {
    pub started: Instant,
    pub fx: ui::viz::FinishFx,
    pub seed: u32,
}

/// Right-click dropdown over a settings value: pick from all choices at once
/// instead of cycling with Enter.
pub struct Dropdown {
    /// Which options-panel row this edits (0 language, 3 viz, 4 theme).
    pub option: usize,
    pub items: Vec<String>,
    pub anchor: (u16, u16),
    pub hover: usize,
}

/// A model download running on a worker thread; UI polls the atomics.
pub struct Download {
    pub engine: String,
    pub model_id: String,
    pub received: AtomicU64,
    pub total: AtomicU64,
    pub done: Mutex<Option<Result<(), String>>>,
}

impl Download {
    pub fn progress(&self) -> Option<f64> {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return None;
        }
        Some(self.received.load(Ordering::Relaxed) as f64 / total as f64)
    }
}

pub struct EngineRow {
    pub id: String,
    pub label: String,
    pub available: Result<(), String>,
}

pub struct SettingsState {
    pub panel: usize, // 0 engine · 1 model · 2 microphone · 3 options
    pub engine_idx: usize,
    pub model_idx: usize,
    pub device_idx: usize,
    pub option_idx: usize,
    pub engines: Vec<EngineRow>,
    pub models: Vec<engine::ModelInfo>,
    pub devices: Vec<String>,
    pub status: String,
}

// source, language, quit-after-copy, keep, viz, theme, surprise, done-anim,
// hotkey, hotkey (system audio), hotkey (mic+system), push-to-talk
pub const OPTION_COUNT: usize = 12;

impl SettingsState {
    fn empty() -> Self {
        SettingsState {
            panel: 0,
            engine_idx: 0,
            model_idx: 0,
            device_idx: 0,
            option_idx: 0,
            engines: Vec::new(),
            models: Vec::new(),
            devices: Vec::new(),
            status: String::new(),
        }
    }

    fn refresh(&mut self, cfg: &Config) {
        self.engines = engine::ENGINES
            .iter()
            .map(|id| EngineRow {
                id: id.to_string(),
                label: engine::label(id).to_string(),
                available: engine::available(id, cfg.api_key_for(id).as_deref()),
            })
            .collect();
        self.engine_idx = engine::ENGINES
            .iter()
            .position(|id| *id == cfg.engine)
            .unwrap_or(0);

        self.models = engine::models(&cfg.engine);
        let current = cfg.model_for(&cfg.engine);
        self.model_idx = self
            .models
            .iter()
            .position(|m| m.id == current)
            .unwrap_or(0);

        self.devices = audio::list_devices().unwrap_or_default();
        self.device_idx = match &cfg.device {
            Some(name) => self.devices.iter().position(|d| d == name).unwrap_or(0),
            None => 0,
        };
        self.option_idx = self.option_idx.min(OPTION_COUNT - 1);
    }
}

pub struct App {
    pub cfg: Config,
    pub capture: Option<Capture>,
    pub capture_error: Option<String>,
    pub spectro: Spectro,
    pub scope_buf: Vec<f32>,
    /// Smoothed log-frequency bands + falling peak caps (bars/ridge food).
    pub bands: Vec<f32>,
    pub band_peaks: Vec<f32>,
    /// Recent band snapshots, oldest first (ridge visualizer).
    pub ridge: VecDeque<Vec<f32>>,
    /// Older waveform snapshots for the rings ghost trails.
    pub ring_ghosts: VecDeque<Vec<f32>>,
    /// Clickable regions from the last draw.
    pub hits: Vec<(Rect, Hit)>,
    /// Settings: which cloud provider a key is being typed for, plus buffer.
    pub key_input_engine: Option<String>,
    pub key_input: String,
    /// Settings: next modifier combo pressed becomes the global hotkey.
    pub hotkey_capture: bool,
    /// Which hotkey is being (re)bound: 0 main, 1 system audio, 2 mic+system.
    pub hotkey_slot: usize,
    /// Settings: typing a combo as text instead (needed for modifier-only
    /// combos like ctrl+shift, which terminals can't deliver as key events).
    pub hotkey_typing: bool,
    pub screen: Screen,
    pub return_to: Screen,
    pub viz_mode: VizMode,
    pub level: f32,
    pub peak_hold: f32,
    pub rec_seconds: f32,
    pub transcript: Option<String>,
    pub error: Option<String>,
    pub transcribe_started: Option<Instant>,
    pub transcribe_took: Option<Duration>,
    pub engine_missing: Option<String>,
    pub settings: SettingsState,
    pub download: Option<Arc<Download>>,
    pub onboard: Option<Onboard>,
    pub copied_at: Option<Instant>,
    job_rx: Option<Receiver<Result<String, String>>>,
    wav_path: Option<PathBuf>,
    /// Where the kept recording is archived (m4a), when keep_recordings is on.
    archive_path: Option<PathBuf>,
    exit_at: Option<Instant>,
    /// When the result screen should give way to the finish animation.
    finish_at: Option<Instant>,
    /// Playing the "done" animation before settling into the idle badge.
    pub finishing: Option<FinishAnim>,
    should_quit: bool,
    ridge_tick: u32,
    /// Launched by the global hotkey: watch for toggle presses, sparkle out.
    hotkey_mode: bool,
    /// When set, an exit animation is playing; quit when it finishes.
    pub exiting: Option<ExitAnim>,
    /// This launch's randomized logo gradient.
    pub logo: ui::logo::LogoColors,
    /// Open right-click dropdown in settings, if any.
    pub dropdown: Option<Dropdown>,
    /// Dropped/CLI media files waiting to be transcribed.
    pub file_queue: VecDeque<PathBuf>,
    /// File currently being transcribed (shown in the UI), 1-based position.
    pub current_file: Option<(String, usize, usize)>,
    /// Transcripts collected from a multi-file batch.
    batch: Vec<String>,
    /// Last time the selection moved anywhere, drives the flash animation.
    pulse: Option<Instant>,
    /// Screen-space smoothed duo traces (256 columns each), kills flicker.
    pub duo_a: Vec<f32>,
    pub duo_b: Vec<f32>,
    /// Unsmoothed bands from the latest FFT column (ridge front line).
    pub bands_raw: Vec<f32>,
    /// Matrix-rain columns: (head position 0..1+, speed).
    pub rain: Vec<(f32, f32)>,
    /// Particle swarm: (x, y, vx, vy, hue) in 0..1 space.
    pub swarm: Vec<(f32, f32, f32, f32, f32)>,
    /// The launch script could not place the window on the secondary display
    /// (Terminal lacks the Accessibility grant), show how to fix it.
    pub accessibility_hint: bool,
    /// Loaded transcription history (newest first) + cursor for the screen.
    pub history: Vec<history::Entry>,
    pub history_sel: usize,
    /// Which screen History returns to on Esc.
    pub history_return: Screen,
    /// `--quick`: quit once the transcript is copied. Kept out of the config
    /// on purpose; it used to be written into it, so one `wrat -q` turned
    /// "quit after copy" on for good.
    quick: bool,
    /// Recording source pinned by the hotkey that started this take, which
    /// overrides the `source` setting until a plain hotkey tap clears it.
    source_override: Option<String>,
}

impl App {
    pub fn new(mut cfg: Config, quick: bool, setup: bool) -> App {
        // Surprise mode: a fresh look every launch (in-memory only, the
        // next launch rolls again).
        if cfg.randomize {
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(1);
            cfg.viz = VizMode::ALL[seed as usize % VizMode::ALL.len()]
                .name()
                .to_string();
            cfg.theme = ui::theme::PALETTES[(seed >> 8) as usize % ui::theme::PALETTES.len()]
                .name
                .to_string();
        }
        if cfg.engine.is_empty() || !engine::ENGINES.contains(&cfg.engine.as_str()) {
            cfg.engine = pick_default_engine(&cfg);
        }

        // A source-pinning hotkey leaves its choice here before launching us,
        // and it has to be read before the mic opens.
        let source_override = crate::daemon::take_pending_source()
            .filter(|s| crate::config::SOURCES.contains(&s.as_str()));

        // Claim the instance pidfile for *any* window, however it was started.
        // Only the --hotkey path used to, so a window opened from Wrat.app or
        // from a shell was invisible to the daemon: tapping the hotkey opened a
        // second one instead of talking to this one.
        crate::daemon::mark_instance();

        // During onboarding the mic starts on the mic-check step, not at
        // launch, no permission prompt before the user expects one.
        let (capture, capture_error) = if setup {
            (None, None)
        } else {
            let source = source_override.as_deref().unwrap_or_else(|| cfg.source());
            match Capture::start_with(
                cfg.device.as_deref(),
                &new_recording_path(),
                audio::Source::from_name(source),
                cfg.desktop_device.as_deref(),
            ) {
                Ok(c) => {
                    let warning = c.warning.clone();
                    (Some(c), warning)
                }
                Err(e) => (None, Some(e)),
            }
        };
        let sample_rate = capture.as_ref().map(|c| c.sample_rate).unwrap_or(16_000);

        let mut settings = SettingsState::empty();
        settings.refresh(&cfg);
        let engine_missing = engine::available(&cfg.engine, cfg.api_key_for(&cfg.engine).as_deref()).err();

        let viz_mode = VizMode::from_name(&cfg.viz);
        let accessibility_hint = needs_accessibility();
        App {
            cfg,
            capture,
            capture_error,
            spectro: Spectro::new(sample_rate),
            scope_buf: Vec::new(),
            bands: vec![0.0; 64],
            band_peaks: vec![0.0; 64],
            ridge: VecDeque::new(),
            ring_ghosts: VecDeque::new(),
            hits: Vec::new(),
            key_input_engine: None,
            key_input: String::new(),
            hotkey_capture: false,
            hotkey_slot: 0,
            hotkey_typing: false,
            screen: if setup { Screen::Onboard } else { Screen::Record },
            return_to: Screen::Record,
            viz_mode,
            level: 0.0,
            peak_hold: 0.0,
            rec_seconds: 0.0,
            transcript: None,
            error: None,
            transcribe_started: None,
            transcribe_took: None,
            engine_missing,
            settings,
            download: None,
            onboard: if setup { Some(Onboard::new()) } else { None },
            copied_at: None,
            job_rx: None,
            wav_path: None,
            archive_path: None,
            exit_at: None,
            finish_at: None,
            finishing: None,
            should_quit: false,
            ridge_tick: 0,
            hotkey_mode: false,
            exiting: None,
            logo: ui::logo::LogoColors::random(),
            dropdown: None,
            file_queue: VecDeque::new(),
            current_file: None,
            batch: Vec::new(),
            pulse: None,
            duo_a: vec![0.0; 256],
            duo_b: vec![0.0; 256],
            bands_raw: vec![0.0; 64],
            rain: Vec::new(),
            swarm: Vec::new(),
            accessibility_hint,
            history: Vec::new(),
            history_sel: 0,
            history_return: Screen::Record,
            source_override,
            quick,
        }
    }

    /// What this take records: the hotkey's pin if there was one, else the
    /// configured source.
    fn source_name(&self) -> &str {
        self.source_override
            .as_deref()
            .unwrap_or_else(|| self.cfg.source())
    }

    /// Label for the header while recording, so a system-audio take is never
    /// mistaken for a mic one.
    pub fn source_label(&self) -> &'static str {
        match self.source_name() {
            "desktop" => "system",
            "both" => "mic+sys",
            _ => "mic",
        }
    }

    /// 1.0 right after a selection move, decaying to 0.0 over 350 ms.
    pub fn pulse_level(&self) -> f32 {
        self.pulse
            .map(|t| (1.0 - t.elapsed().as_secs_f32() / 0.35).clamp(0.0, 1.0))
            .unwrap_or(0.0)
    }

    fn poke(&mut self) {
        self.pulse = Some(Instant::now());
    }

    /// Hotkey-launched instances tuck themselves away instead of quitting
    /// after a copy. The pidfile is registered for every window (see
    /// `App::new`), not just this one.
    pub fn enable_hotkey_mode(&mut self) {
        self.hotkey_mode = true;
    }

    /// Quit with a randomly-picked exit animation (hotkey/auto flows).
    /// Direct `q` presses stay instant.
    fn begin_exit(&mut self) {
        if self.exiting.is_none() {
            let seed = fresh_seed(7);
            self.exiting = Some(ExitAnim {
                started: Instant::now(),
                fx: ui::viz::ExitFx::random(seed),
                seed,
            });
        }
    }

    /// The transcript is in the clipboard. Show "copied" for a beat, then
    /// either leave (quit after copy, `--quick`) or play the finish animation
    /// and settle into the idle badge.
    fn after_copy(&mut self) {
        let beat = Instant::now() + Duration::from_millis(900);
        if self.quick || self.cfg.quit_after_copy {
            self.exit_at = Some(beat);
        } else {
            self.finish_at = Some(beat);
        }
    }

    /// The recording kept for this take, if keep-recordings is on and one was
    /// actually written: the m4a, or the wav when there was no encoder.
    fn kept_recording(&self) -> Option<PathBuf> {
        let m4a = self.archive_path.as_ref()?;
        [m4a.clone(), m4a.with_extension("wav")]
            .into_iter()
            .find(|p| p.exists())
    }

    /// Start the "copied" animation. `finish_anim` in the config names one
    /// effect, or (the default, and anything unknown) rolls a random one.
    fn begin_finish(&mut self) {
        let seed = fresh_seed(3);
        let fx = ui::viz::FinishFx::from_name(&self.cfg.finish_anim)
            .unwrap_or_else(|| ui::viz::FinishFx::random(seed));
        self.finishing = Some(FinishAnim {
            started: Instant::now(),
            fx,
            seed,
        });
    }

    /// Queue media files (CLI args or drag-and-drop) and start the batch.
    /// The mic capture is released, file mode and mic mode don't mix.
    pub fn queue_files(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.file_queue.extend(paths);
        if self.job_rx.is_none() {
            self.capture = None;
            self.batch.clear();
            self.start_next_file();
        }
    }

    fn start_next_file(&mut self) {
        let Some(path) = self.file_queue.pop_front() else {
            return;
        };
        let total = self.batch.len() + self.file_queue.len() + 1;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        self.current_file = Some((name, self.batch.len() + 1, total));

        let engine_id = self.cfg.engine.clone();
        let model = self.cfg.model_for(&engine_id);
        let language = self.cfg.language.clone();
        let api_key = self.cfg.api_key_for(&engine_id);
        let (tx, rx): (Sender<Result<String, String>>, _) = mpsc::channel();
        std::thread::spawn(move || {
            let result = (|| {
                let prepared = crate::media::prepare(&path, &engine_id)?;
                let out = engine::transcribe(
                    &engine_id,
                    &Job {
                        wav: prepared.clone(),
                        model,
                        language,
                        api_key,
                    },
                );
                if crate::media::is_temp_conversion(&path, &prepared) {
                    let _ = std::fs::remove_file(&prepared);
                }
                out
            })();
            let _ = tx.send(result);
        });
        self.job_rx = Some(rx);
        self.transcribe_started = Some(Instant::now());
        self.screen = Screen::Transcribing;
    }

    pub fn run(&mut self, terminal: &mut DefaultTerminal) -> std::io::Result<Option<String>> {
        let mut last_tick = Instant::now();
        loop {
            terminal.draw(|f| ui::draw(f, self))?;

            self.poll_background();

            let timeout = TICK.saturating_sub(last_tick.elapsed());
            if event::poll(timeout)? {
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => self.on_key(key),
                    Event::Mouse(m) => self.on_mouse(m),
                    Event::Paste(text) => {
                        // Drag-and-drop onto the terminal pastes file paths.
                        let paths = crate::media::parse_dropped_paths(&text);
                        if !paths.is_empty() && self.job_rx.is_none() {
                            self.queue_files(paths);
                        }
                    }
                    _ => {}
                }
            }
            if last_tick.elapsed() >= TICK {
                self.tick();
                last_tick = Instant::now();
            }
            // Hotkeys reach us as signals from the daemon. Drained whatever
            // launched this instance: a window opened from Wrat.app or by hand
            // used to ignore them, which left the queue uneaten and let the
            // daemon start a *second* window on the next tap.
            for signal in crate::daemon::take_signals() {
                match signal {
                    crate::daemon::Signal::Toggle(source) => {
                        // A source-pinning hotkey wins over the setting for as
                        // long as you keep using it; a plain tap clears it.
                        self.source_override =
                            source.filter(|s| crate::config::SOURCES.contains(&s.as_str()));
                        // Every tap also pulls the window back to the front, it
                        // may have been buried while you worked in another app.
                        #[cfg(target_os = "macos")]
                        self.raise_window();
                        // The hotkey only ever starts and finishes a recording,
                        // it never quits wrat. Quitting is `q` or the terminal.
                        match self.screen {
                            Screen::Record if self.capture.is_some() => self.stop_and_transcribe(),
                            Screen::Transcribing => {} // let it finish
                            // Already showed a result: a tap starts a fresh take.
                            _ => self.restart_recording(),
                        }
                    }
                    // Push-to-talk released: only ever ends a take, never
                    // starts one, so a stray release can't open the mic.
                    crate::daemon::Signal::Stop => {
                        if self.screen == Screen::Record && self.capture.is_some() {
                            self.stop_and_transcribe();
                        }
                    }
                }
            }
            // Both timers belong to the result screen. Opening settings or
            // history during the "copied" beat used to get yanked away into
            // the badge, with the animation painted over whatever you opened.
            if let Some(deadline) = self.finish_at {
                if Instant::now() >= deadline {
                    self.finish_at = None;
                    if self.screen == Screen::Result {
                        self.begin_finish();
                    }
                }
            }
            if let Some(anim) = &self.finishing {
                if self.screen != Screen::Result {
                    self.finishing = None;
                } else if anim.started.elapsed() >= Duration::from_millis(ui::viz::FINISH_MS) {
                    self.finishing = None;
                    // Fold into the compact badge and stay resident: the
                    // transcript is still one `h` away, and the next hotkey
                    // tap starts a fresh recording. The terminal window itself
                    // is left exactly where and how the user put it.
                    self.screen = Screen::Tucked;
                }
            }
            if let Some(deadline) = self.exit_at {
                if Instant::now() >= deadline {
                    self.begin_exit();
                    self.exit_at = None;
                }
            }
            if let Some(anim) = &self.exiting {
                if anim.started.elapsed() >= Duration::from_millis(500) {
                    self.should_quit = true;
                }
            }
            if self.should_quit {
                self.cleanup();
                return Ok(self.transcript.clone());
            }
        }
    }

    /// Palette resolved from config, the single source for all viz colors.
    pub fn palette(&self) -> &'static ui::theme::Palette {
        &ui::theme::PALETTES[ui::theme::palette_index(&self.cfg.theme)]
    }

    fn tick(&mut self) {
        if let Some(cap) = &self.capture {
            if let Some(e) = cap.error() {
                self.capture_error = Some(e);
            }
            // Pure digital silence from the system side for a few seconds:
            // say so, because the alternative is a transcript of nothing and
            // no idea why. Cleared as soon as a single real sample arrives.
            let silent = cap.desktop_silent() && cap.seconds() > 4.0;
            if silent && self.capture_error.is_none() {
                self.capture_error = Some(SILENT_SYSTEM_AUDIO.into());
            } else if !silent && self.capture_error.as_deref() == Some(SILENT_SYSTEM_AUDIO) {
                self.capture_error = None;
            }
            self.rec_seconds = cap.seconds();
            let raw = cap.level();
            self.level = raw.max(self.level * 0.82);
            self.peak_hold = raw.max(self.peak_hold * 0.985);
            if let Ok(viz) = cap.shared.viz.lock() {
                self.spectro.push(&viz);
                self.scope_buf.clear();
                self.scope_buf.extend(viz.iter().copied());
            }

            // Band smoothing: fast attack, slow decay; peak caps fall with
            // "gravity", this is what makes bars/ridge feel alive.
            if let Some(col) = self.spectro.cols.back() {
                let fresh = crate::dsp::bands(col, self.bands.len(), self.spectro.sample_rate);
                for (i, v) in fresh.iter().enumerate() {
                    let cur = self.bands[i];
                    self.bands[i] = if *v > cur {
                        cur + (v - cur) * 0.55
                    } else {
                        cur * 0.86
                    };
                    self.band_peaks[i] = (self.band_peaks[i] - 0.015).max(self.bands[i]);
                }
                self.bands_raw = fresh;
            }
            // Ridge history: a fresh (unsmoothed) line every tick, snappy.
            self.ridge_tick = self.ridge_tick.wrapping_add(1);
            self.ridge.push_back(self.bands_raw.clone());
            while self.ridge.len() > 26 {
                self.ridge.pop_front();
            }
            // Ring ghosts: snapshot every ~5 ticks, keep 4 for the spin trail.
            if self.ridge_tick.is_multiple_of(5) && !self.scope_buf.is_empty() {
                // Only keep what paint_ring actually draws (it takes the last
                // 1024 samples): cloning the whole 8192-sample viz buffer here
                // was ~200 KB/s of pointless allocation churn.
                let take = 1024.min(self.scope_buf.len());
                self.ring_ghosts
                    .push_back(self.scope_buf[self.scope_buf.len() - take..].to_vec());
                while self.ring_ghosts.len() > 4 {
                    self.ring_ghosts.pop_front();
                }
            }

            // Duo traces: resample the triggered window into fixed screen
            // columns and exponentially smooth, solid lines, no flicker.
            if !self.scope_buf.is_empty() {
                let take = 2400.min(self.scope_buf.len());
                let region = &self.scope_buf[self.scope_buf.len() - take..];
                let offset = crate::dsp::trigger_offset(region);
                let slice = &region[offset..];
                let n = slice.len().max(1);
                let quarter = n / 4;
                let cols = self.duo_a.len();
                for c in 0..cols {
                    let i = c * n / cols;
                    let a = slice[i.min(n - 1)];
                    let b = -slice[(i + quarter) % n] * 0.9;
                    self.duo_a[c] = self.duo_a[c] * 0.55 + a * 0.45;
                    self.duo_b[c] = self.duo_b[c] * 0.55 + b * 0.45;
                }
            }

            // Matrix rain: 128 virtual columns; band energy feeds drop speed,
            // loudness spawns new drops.
            if self.rain.is_empty() {
                self.rain = (0..128)
                    .map(|i| {
                        (
                            crate::ui::viz_noise(i as u16, 71, 1) * 1.5,
                            0.004 + crate::ui::viz_noise(i as u16, 73, 1) * 0.02,
                        )
                    })
                    .collect();
            }
            let nb = self.bands.len();
            for (i, (pos, speed)) in self.rain.iter_mut().enumerate() {
                let band = self.bands[i * nb / 128];
                *pos += *speed + band * 0.06 + raw * 0.01;
                if *pos > 1.3 {
                    *pos = -0.1 - crate::ui::viz_noise(i as u16, 79, self.ridge_tick) * 0.3;
                    *speed = 0.004 + crate::ui::viz_noise(i as u16, 83, self.ridge_tick) * 0.02;
                }
            }

            // Particle swarm. The first version pulled everything toward the
            // centre, so it always settled into one tight ring and stayed
            // there. Now each particle keeps its own orbit radius and angular
            // speed, drifts through a slow curl-noise field, and gets thrown
            // outward by your voice, it never reaches equilibrium.
            if self.swarm.is_empty() {
                self.swarm = (0..200)
                    .map(|i| {
                        let a = crate::ui::viz_noise(i as u16, 91, 1) * std::f32::consts::TAU;
                        let r = 0.04 + crate::ui::viz_noise(i as u16, 93, 1) * 0.10;
                        (
                            0.5 + a.cos() * r * 0.5,
                            0.5 + a.sin() * r,
                            0.0,
                            0.0,
                            crate::ui::viz_noise(i as u16, 97, 1),
                        )
                    })
                    .collect();
            }
            let t = self.ridge_tick as f32 * 0.033;
            // Everything the cloud does is scaled by how loud you are: in
            // silence it holds a small calm knot near the middle, and voice is
            // what throws it open. `raw` is the instantaneous level (the kick),
            // `self.level` the smoothed one (the sustained swell).
            let burst = raw * raw * 0.012;
            let breathe = 1.0 + (t * 0.37).sin() * 0.05 + self.level * 1.2;
            for (i, p) in self.swarm.iter_mut().enumerate() {
                let seed = i as u16;
                // Per-particle orbit: its own home radius and spin direction,
                // so the cloud has depth instead of collapsing to one circle.
                // Radii stay small, the swarm sits in the middle of the panel
                // instead of sprawling into the corners.
                let home = 0.045 + crate::ui::viz_noise(seed, 111, 1) * 0.105;
                let spin = if crate::ui::viz_noise(seed, 113, 1) > 0.5 { 1.0 } else { -1.0 };
                let speed = 0.6 + crate::ui::viz_noise(seed, 117, 1) * 1.8;

                let (dx, dy) = (p.0 - 0.5, p.1 - 0.5);
                let dist = (dx * dx + dy * dy).sqrt().max(0.001);
                // Radial spring toward this particle's own orbit (not a point),
                // so particles hover at different distances. The pull stiffens
                // as they stray, which is what keeps the cloud centered.
                let want = home * breathe;
                let radial = (want - dist) * (0.014 + (dist - want).max(0.0) * 0.09);
                // Tangential motion keeps them circling instead of falling in.
                // This term is undamped in aggregate, so it dominates how fast
                // the cloud looks, which is why it is almost all level: barely
                // a drift in silence, a real swirl when you speak.
                let tangential = (0.0001 + self.level * 0.0014) * speed * spin;
                // Slow swirling noise field: the "playful" wander, also mostly
                // voice-driven so silence stays still.
                let wander = 0.00006 + self.level * 0.0020;
                let n1 = crate::ui::viz_noise(seed, 121, (t * 1.7) as u32) - 0.5;
                let n2 = crate::ui::viz_noise(seed, 127, (t * 1.9) as u32 + 7) - 0.5;

                p.2 += dx / dist * (radial + burst) - dy / dist * tangential + n1 * wander;
                p.3 += dy / dist * (radial + burst) + dx / dist * tangential + n2 * wander;
                // Light damping, enough to stay smooth, not enough to settle.
                p.2 *= 0.972;
                p.3 *= 0.972;
                p.0 += p.2;
                p.1 += p.3;
                // Soft walls: bounce instead of respawning, so the cloud keeps
                // its history and never blinks out all at once.
                if p.0 < 0.08 || p.0 > 0.92 {
                    p.0 = p.0.clamp(0.08, 0.92);
                    p.2 = -p.2 * 0.7;
                }
                if p.1 < 0.06 || p.1 > 0.94 {
                    p.1 = p.1.clamp(0.06, 0.94);
                    p.3 = -p.3 * 0.7;
                }
                // Hue drifts with speed so fast particles read hotter.
                p.4 = (p.4 * 0.96 + (p.2 * p.2 + p.3 * p.3).sqrt() * 6.0).min(1.0);
            }

            if let Some(ob) = &mut self.onboard {
                if ob.step == Step::Mic && raw > 0.15 {
                    ob.mic_ok = true;
                }
            }
        }
        #[cfg(target_os = "macos")]
        self.keep_visible();
    }

    fn poll_background(&mut self) {
        // Finished transcription?
        if let Some(rx) = &self.job_rx {
            match rx.try_recv() {
                Ok(result) if self.current_file.is_some() => {
                    // File-batch flow: collect, keep the queue rolling.
                    self.job_rx = None;
                    self.transcribe_took = self.transcribe_started.map(|t| t.elapsed());
                    let (name, ..) = self.current_file.clone().unwrap();
                    match result {
                        Ok(text) if !text.trim().is_empty() => self.batch.push(text),
                        Ok(_) => self.batch.push(format!("[{name}: no speech detected]")),
                        Err(e) => self.batch.push(format!("[{name}: {e}]")),
                    }
                    if !self.file_queue.is_empty() {
                        self.start_next_file();
                        return;
                    }
                    // Batch done: join, copy, show.
                    let text = self.batch.join("\n\n");
                    let all_failed = self
                        .batch
                        .iter()
                        .all(|t| t.starts_with('[') && t.ends_with(']'));
                    self.batch.clear();
                    if all_failed {
                        self.error = Some(text.clone());
                        self.transcript = None;
                    } else {
                        self.error = None;
                        match clipboard::copy(&text) {
                            Ok(()) => self.copied_at = Some(Instant::now()),
                            Err(e) => self.error = Some(e),
                        }
                        self.record_history(&text, None);
                        self.transcript = Some(text);
                        if self.error.is_none() {
                            self.after_copy();
                        }
                    }
                    self.screen = Screen::Result;
                }
                Ok(result) => {
                    self.job_rx = None;
                    self.transcribe_took = self.transcribe_started.map(|t| t.elapsed());
                    match result {
                        Ok(text) if text.trim().is_empty() => {
                            self.transcript = None;
                            // A silent desktop recording is nearly always the
                            // macOS system-audio permission rather than actual
                            // silence: Apple's tap yields zeroes when it isn't
                            // granted, with no error anywhere.
                            self.error = Some(if self.cfg.source() != "mic"
                                && cfg!(target_os = "macos")
                            {
                                "nothing was captured. Enable System Settings > Privacy & \
                                 Security > Screen & System Audio Recording for your terminal, \
                                 then record again"
                                    .to_string()
                            } else {
                                "no speech detected".to_string()
                            });
                        }
                        Ok(text) => {
                            self.error = None;
                            match clipboard::copy(&text) {
                                Ok(()) => self.copied_at = Some(Instant::now()),
                                Err(e) => self.error = Some(e),
                            }
                            // Log to history; keep the audio path only when the
                            // recording is being kept (otherwise it's deleted).
                            let audio = self
                                .kept_recording()
                                .map(|p| p.to_string_lossy().to_string());
                            self.record_history(&text, audio);
                            self.transcript = Some(text);
                            // The working wav is never the kept copy (that is the
                            // m4a, or the wav moved next to where it would have
                            // gone), so whatever is left of it is temp litter.
                            if let Some(p) = self.wav_path.take() {
                                let _ = std::fs::remove_file(p);
                            }
                            if self.error.is_none() {
                                self.after_copy();
                            }
                        }
                        Err(e) => {
                            self.transcript = None;
                            self.error = Some(e);
                        }
                    }
                    self.screen = Screen::Result;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job_rx = None;
                    self.error = Some("transcription thread died unexpectedly".into());
                    self.screen = Screen::Result;
                }
            }
        }

        // Finished download?
        let finished = self
            .download
            .as_ref()
            .and_then(|d| d.done.lock().ok().and_then(|g| g.clone()));
        if let Some(result) = finished {
            let dl = self.download.take().unwrap();
            let status = match result {
                Ok(()) => format!("downloaded {}, press enter to use it", dl.model_id),
                Err(e) => format!("download failed: {e}"),
            };
            self.settings.status = status.clone();
            if let Some(ob) = &mut self.onboard {
                ob.status = status;
            }
            self.settings.refresh(&self.cfg);
        }

        // Finished install / warm-up job (onboarding)?
        let job_result = self
            .onboard
            .as_ref()
            .and_then(|ob| ob.install.as_ref())
            .and_then(|job| job.finished());
        if let Some(result) = job_result {
            self.settings.refresh(&self.cfg);
            self.engine_missing =
                engine::available(&self.cfg.engine, self.cfg.api_key_for(&self.cfg.engine).as_deref()).err();
            if let Some(ob) = &mut self.onboard {
                let label = ob.install.take().map(|j| j.label).unwrap_or_default();
                ob.status = match result {
                    Ok(()) => format!("✓ {label} done, press enter to continue"),
                    Err(e) => format!("✗ {label} failed: {e}, pick another option or skip (s)"),
                };
            }
        }
    }

    fn on_key(&mut self, key: crossterm::event::KeyEvent) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }
        if self.exiting.is_some() {
            return; // exit animation is playing, ignore input
        }
        if matches!(
            key.code,
            KeyCode::Up
                | KeyCode::Down
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Tab
                | KeyCode::BackTab
                | KeyCode::Enter
                | KeyCode::Char('j')
                | KeyCode::Char('k')
        ) {
            self.poke();
        }
        match self.screen {
            Screen::Record => self.key_record(key.code),
            Screen::Transcribing => self.key_transcribing(key.code),
            Screen::Result => self.key_result(key.code),
            Screen::Settings => self.key_settings(key),
            Screen::Tucked => self.key_tucked(key.code),
            Screen::History => self.key_history(key.code),
            Screen::Onboard => self.key_onboard(key),
        }
    }

    fn on_mouse(&mut self, m: crossterm::event::MouseEvent) {
        let pos = (m.column, m.row);
        let hit = self
            .hits
            .iter()
            // Last registered wins: overlays (the right-click dropdown) are
            // drawn after the rows they cover, and must take the click.
            .rev()
            .find(|(rect, _)| {
                pos.0 >= rect.x
                    && pos.0 < rect.x + rect.width
                    && pos.1 >= rect.y
                    && pos.1 < rect.y + rect.height
            })
            .map(|(_, h)| h.clone());

        match m.kind {
            MouseEventKind::Down(crossterm::event::MouseButton::Right) => {
                // Right-click a cyclable option: open a dropdown of choices.
                if let Some(Hit::SettingsRow { panel: 3, row }) = hit {
                    let items: Vec<String> = match row {
                        0 => crate::config::SOURCES.iter().map(|s| s.to_string()).collect(),
                        1 => crate::config::LANGS.iter().map(|s| s.to_string()).collect(),
                        4 => VizMode::ALL.iter().map(|m| m.name().to_string()).collect(),
                        5 => ui::theme::PALETTES.iter().map(|p| p.name.to_string()).collect(),
                        7 => ui::viz::finish_choices(),
                        _ => Vec::new(),
                    };
                    if !items.is_empty() {
                        self.dropdown = Some(Dropdown {
                            option: row,
                            items,
                            anchor: (m.column, m.row),
                            hover: 0,
                        });
                        return;
                    }
                }
                self.dropdown = None;
            }
            MouseEventKind::Moved => {
                if self.dropdown.is_some() {
                    if let Some(Hit::DropdownItem(i)) = hit {
                        if let Some(dd) = &mut self.dropdown {
                            dd.hover = i;
                        }
                    }
                    return;
                }
                // Hover moves focus/selection, click then confirms.
                match hit {
                    Some(Hit::SettingsRow { panel, row }) => {
                        let cur = match panel {
                            0 => self.settings.engine_idx,
                            1 => self.settings.model_idx,
                            2 => self.settings.device_idx,
                            _ => self.settings.option_idx,
                        };
                        if self.settings.panel != panel || cur != row {
                            self.poke();
                        }
                        self.settings.panel = panel;
                        match panel {
                            0 => self.settings.engine_idx = row,
                            1 => self.settings.model_idx = row,
                            2 => self.settings.device_idx = row,
                            _ => self.settings.option_idx = row,
                        }
                    }
                    Some(Hit::OnboardRow(row)) => {
                        if let Some(ob) = &mut self.onboard {
                            if ob.sel != row {
                                self.poke();
                            }
                            let ob = self.onboard.as_mut().unwrap();
                            ob.sel = row;
                        }
                    }
                    Some(Hit::HistoryRow(row)) => {
                        if self.history_sel != row {
                            self.poke();
                        }
                        self.history_sel = row;
                    }
                    _ => {}
                }
            }
            MouseEventKind::Down(crossterm::event::MouseButton::Left) => match hit {
                Some(Hit::DropdownItem(i)) => {
                    if let Some(dd) = self.dropdown.take() {
                        self.apply_dropdown(dd.option, &dd.items[i]);
                    }
                }
                _ if self.dropdown.is_some() => {
                    self.dropdown = None; // click-away closes
                }
                Some(Hit::Key(code)) => self.on_key(crossterm::event::KeyEvent::new(
                    code,
                    KeyModifiers::empty(),
                )),
                Some(Hit::SettingsRow { panel, row }) => {
                    self.settings.panel = panel;
                    match panel {
                        0 => self.settings.engine_idx = row,
                        1 => self.settings.model_idx = row,
                        2 => self.settings.device_idx = row,
                        _ => self.settings.option_idx = row,
                    }
                    self.settings_apply();
                }
                Some(Hit::OnboardRow(row)) => {
                    if let Some(ob) = &mut self.onboard {
                        ob.sel = row;
                    }
                    self.on_key(crossterm::event::KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::empty(),
                    ));
                }
                Some(Hit::HistoryRow(row)) => {
                    self.history_sel = row;
                    self.key_history(KeyCode::Enter);
                }
                Some(Hit::Viz) => self.key_record(KeyCode::Char('v')),
                None => {}
            },
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let down = m.kind == MouseEventKind::ScrollDown;
                match self.screen {
                    Screen::Record => {
                        // Wheel over the record screen surfs the palettes.
                        let n = ui::theme::PALETTES.len();
                        let i = ui::theme::palette_index(&self.cfg.theme);
                        let next = if down { (i + 1) % n } else { (i + n - 1) % n };
                        self.cfg.theme = ui::theme::PALETTES[next].name.to_string();
                        self.cfg.save();
                    }
                    Screen::Settings => {
                        let code = if down { KeyCode::Down } else { KeyCode::Up };
                        self.key_settings(crossterm::event::KeyEvent::new(
                            code,
                            KeyModifiers::empty(),
                        ));
                    }
                    Screen::Onboard => {
                        let code = if down { KeyCode::Down } else { KeyCode::Up };
                        self.on_key(crossterm::event::KeyEvent::new(code, KeyModifiers::empty()));
                    }
                    Screen::History => {
                        self.key_history(if down { KeyCode::Down } else { KeyCode::Up });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn key_record(&mut self, code: KeyCode) {
        match code {
            KeyCode::Enter | KeyCode::Char(' ') => self.stop_and_transcribe(),
            KeyCode::Esc | KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('v') => {
                self.viz_mode = self.viz_mode.next();
                self.cfg.viz = self.viz_mode.name().to_string();
                self.cfg.save();
            }
            KeyCode::Char('t') => {
                let n = ui::theme::PALETTES.len();
                let i = ui::theme::palette_index(&self.cfg.theme);
                self.cfg.theme = ui::theme::PALETTES[(i + 1) % n].name.to_string();
                self.cfg.save();
            }
            KeyCode::Char('s') => self.open_settings(Screen::Record),
            KeyCode::Char('h') => self.open_history(Screen::Record),
            KeyCode::Char('r') if self.capture.is_none() => self.restart_recording(),
            _ => {}
        }
    }

    fn key_transcribing(&mut self, code: KeyCode) {
        if matches!(code, KeyCode::Esc | KeyCode::Char('q')) {
            // Abandon: the worker thread is detached and dies with the process.
            self.transcript = None;
            self.should_quit = true;
        }
    }

    fn key_result(&mut self, code: KeyCode) {
        match code {
            KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('r') => self.restart_recording(),
            KeyCode::Char('s') => self.open_settings(Screen::Result),
            KeyCode::Char('h') => self.open_history(Screen::Result),
            KeyCode::Char('c') => {
                if let Some(text) = &self.transcript {
                    if clipboard::copy(text).is_ok() {
                        self.copied_at = Some(Instant::now());
                    }
                }
            }
            _ => {}
        }
    }

    /// Persist a transcript to the on-disk history and prepend it in memory.
    fn record_history(&mut self, text: &str, audio: Option<String>) {
        let entry = history::Entry {
            text: text.to_string(),
            timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            engine: self.cfg.engine.clone(),
            model: self.cfg.model_for(&self.cfg.engine),
            audio,
        };
        history::append(&entry);
        self.history.insert(0, entry);
    }

    fn open_history(&mut self, from: Screen) {
        self.finish_at = None;
        self.finishing = None;
        self.history = history::load();
        self.history_sel = 0;
        self.history_return = from;
        self.screen = Screen::History;
    }

    fn key_history(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Char('q') => {
                self.screen = self.history_return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.history_sel = self.history_sel.saturating_sub(1);
                self.poke();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.history.is_empty() {
                    self.history_sel = (self.history_sel + 1).min(self.history.len() - 1);
                }
                self.poke();
            }
            KeyCode::Enter | KeyCode::Char('c') => {
                if let Some(entry) = self.history.get(self.history_sel) {
                    if clipboard::copy(&entry.text).is_ok() {
                        self.copied_at = Some(Instant::now());
                        self.settings.status = "copied to clipboard".into();
                    }
                }
            }
            KeyCode::Char('o') => {
                // Reveal this entry's kept audio, or the recordings folder.
                let target = self
                    .history
                    .get(self.history_sel)
                    .and_then(|e| e.audio.clone())
                    .filter(|p| std::path::Path::new(p).exists())
                    .map(PathBuf::from)
                    .unwrap_or_else(history::recordings_dir);
                let _ = std::fs::create_dir_all(history::recordings_dir());
                history::reveal(&target);
            }
            KeyCode::Char('d') if self.history_sel < self.history.len() => {
                self.history.remove(self.history_sel);
                history::save_all(&self.history);
                if self.history_sel >= self.history.len() {
                    self.history_sel = self.history.len().saturating_sub(1);
                }
            }
            _ => {}
        }
    }

    /// Bring this window to the front. Two steps, because either alone is
    /// not enough: `open -a Terminal` makes Terminal the active app (works
    /// from anywhere, no permission), and AXRaise lifts *this* window above
    /// Terminal's other windows.
    #[cfg(target_os = "macos")]
    fn raise_window(&self) {
        let terminal = crate::onboard::terminal_app();
        let _ = std::process::Command::new("open")
            .args(["-a", terminal])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        // AXRaise of "window 1" is only right for Terminal, where wrat owns
        // its window; elsewhere it would raise some other window of that app.
        if terminal != "Terminal" {
            return;
        }
        let _ = std::process::Command::new("osascript")
            .arg("-e")
            .arg(
                "tell application \"System Events\" to tell process \"Terminal\" \
                 to perform action \"AXRaise\" of window 1",
            )
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    /// While recording, nudge the window back to the front of its own app's
    /// stack roughly twice a second's worth of ticks. macOS gives a plain
    /// Terminal window no way to sit above *other* apps (that needs a native
    /// always-on-top window, which wrat deliberately isn't), but this keeps it
    /// from getting buried behind sibling terminal windows and keeps it
    /// on-screen where you left it.
    #[cfg(target_os = "macos")]
    fn keep_visible(&mut self) {
        // Cheap: only every ~2s, and never while a modal/settings screen is up.
        if self.screen != Screen::Record || self.capture.is_none() {
            return;
        }
        if !self.ridge_tick.is_multiple_of(60) {
            return;
        }
        let _ = std::process::Command::new("osascript")
            .arg("-e")
            .arg(
                "tell application \"System Events\" to tell process \"Terminal\" \
                 to perform action \"AXRaise\" of window 1",
            )
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    fn key_tucked(&mut self, code: KeyCode) {
        match code {
            // Any of these wake it back up into the full view.
            KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Char('r') => {
                self.restart_recording();
            }
            KeyCode::Char('h') => {
                self.open_history(Screen::Tucked);
            }
            KeyCode::Char('s') => {
                self.open_settings(Screen::Tucked);
            }
            KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
            _ => {}
        }
    }

    /// A live recording picks up a new source/device immediately instead of
    /// carrying on with the old one while the status line claims otherwise.
    fn restart_capture_in_place(&mut self) {
        if self.capture.is_some() {
            let here = self.screen;
            self.restart_recording();
            self.screen = here;
        }
    }

    fn open_settings(&mut self, from: Screen) {
        self.finish_at = None;
        self.finishing = None;
        self.return_to = from;
        self.settings.refresh(&self.cfg);
        self.settings.status.clear();
        self.screen = Screen::Settings;
    }

    fn key_settings(&mut self, key: crossterm::event::KeyEvent) {
        let code = key.code;

        if self.dropdown.is_some() {
            self.dropdown = None; // any key closes the dropdown
            if code == KeyCode::Esc {
                return;
            }
        }

        // API-key entry mode swallows everything.
        if let Some(engine_id) = self.key_input_engine.clone() {
            match code {
                KeyCode::Esc => {
                    self.key_input.clear();
                    self.key_input_engine = None;
                }
                KeyCode::Backspace => {
                    self.key_input.pop();
                }
                KeyCode::Enter => {
                    let text = self.key_input.trim().to_string();
                    self.key_input.clear();
                    self.key_input_engine = None;
                    if !text.is_empty() {
                        self.cfg.api_keys.insert(engine_id.clone(), text);
                        self.cfg.engine = engine_id;
                        self.cfg.save();
                        self.settings.refresh(&self.cfg);
                        self.engine_missing = None;
                        self.settings.status = "✓ key saved".into();
                    }
                }
                KeyCode::Char(c) => self.key_input.push(c),
                _ => {}
            }
            return;
        }

        // Typed-combo mode (reached from capture mode with 't').
        if self.hotkey_typing {
            match code {
                KeyCode::Esc => {
                    self.key_input.clear();
                    self.hotkey_typing = false;
                    self.settings.status.clear();
                }
                KeyCode::Backspace => {
                    self.key_input.pop();
                }
                KeyCode::Enter => {
                    let text = self.key_input.trim().to_string();
                    self.key_input.clear();
                    self.hotkey_typing = false;
                    match Combo::parse(&text) {
                        Some(combo) => self.set_hotkey(combo),
                        None => {
                            self.settings.status =
                                "could not parse, try ctrl+shift or cmd+shift+d".into()
                        }
                    }
                }
                KeyCode::Char(c) => self.key_input.push(c),
                _ => {}
            }
            return;
        }

        // Hotkey capture mode: next modifier combo becomes the global hotkey.
        if self.hotkey_capture {
            let mods = key.modifiers;
            let has_mod = mods.contains(KeyModifiers::CONTROL)
                || mods.contains(KeyModifiers::ALT)
                || mods.contains(KeyModifiers::SUPER);
            if code == KeyCode::Esc {
                self.hotkey_capture = false;
                self.settings.status.clear();
                return;
            }
            if code == KeyCode::Char('t') && !has_mod {
                // type it instead (only way to enter ctrl+shift or ⌘ combos)
                self.hotkey_capture = false;
                self.hotkey_typing = true;
                self.key_input.clear();
                return;
            }
            if code == KeyCode::Char('x') && !has_mod {
                self.hotkey_capture = false;
                self.clear_hotkey();
                return;
            }
            if has_mod {
                let key_name = match code {
                    KeyCode::Char(' ') => Some("space".to_string()),
                    KeyCode::Char(c) => Some(c.to_lowercase().to_string()),
                    KeyCode::F(n) => Some(format!("f{n}")),
                    _ => None,
                };
                if let Some(k) = key_name {
                    let combo = Combo {
                        cmd: mods.contains(KeyModifiers::SUPER),
                        ctrl: mods.contains(KeyModifiers::CONTROL),
                        alt: mods.contains(KeyModifiers::ALT),
                        shift: mods.contains(KeyModifiers::SHIFT),
                        key: k,
                    };
                    self.hotkey_capture = false;
                    self.set_hotkey(combo);
                }
            } else {
                self.settings.status =
                    "combo needs ctrl/alt, or press t to type one (ctrl+shift, cmd+…)".into();
            }
            return;
        }

        let s = &mut self.settings;
        match code {
            KeyCode::Esc | KeyCode::Char('s') | KeyCode::Char('q') => {
                self.cfg.save();
                self.screen = self.return_to;
            }
            KeyCode::Tab | KeyCode::Right => s.panel = (s.panel + 1) % 4,
            KeyCode::BackTab | KeyCode::Left => s.panel = (s.panel + 3) % 4,
            KeyCode::Up | KeyCode::Char('k') => match s.panel {
                0 => s.engine_idx = s.engine_idx.saturating_sub(1),
                1 => s.model_idx = s.model_idx.saturating_sub(1),
                2 => s.device_idx = s.device_idx.saturating_sub(1),
                _ => s.option_idx = s.option_idx.saturating_sub(1),
            },
            KeyCode::Down | KeyCode::Char('j') => match s.panel {
                0 => s.engine_idx = (s.engine_idx + 1).min(s.engines.len().saturating_sub(1)),
                1 => s.model_idx = (s.model_idx + 1).min(s.models.len().saturating_sub(1)),
                2 => s.device_idx = (s.device_idx + 1).min(s.devices.len().saturating_sub(1)),
                _ => s.option_idx = (s.option_idx + 1).min(OPTION_COUNT - 1),
            },
            KeyCode::Enter => self.settings_apply(),
            KeyCode::Char('c')
                // Copy the install hint for the highlighted engine.
                if s.panel == 0 => {
                    if let Some(row) = s.engines.get(s.engine_idx) {
                        if let Err(hint) = &row.available {
                            let cmd = hint
                                .split_once(": ")
                                .map(|(_, c)| c.to_string())
                                .unwrap_or_else(|| hint.clone());
                            if clipboard::copy(&cmd).is_ok() {
                                s.status = format!("copied: {cmd}");
                            }
                        }
                    }
                }
            _ => {}
        }
    }

    /// Name of the hotkey slot being edited, for status lines.
    fn hotkey_slot_label(&self) -> &'static str {
        match self.hotkey_slot {
            1 => "system-audio hotkey",
            2 => "mic+system hotkey",
            _ => "hotkey",
        }
    }

    /// Save a new global hotkey into the selected slot and bounce the daemon so
    /// it takes effect.
    fn set_hotkey(&mut self, combo: Combo) {
        let text = combo.canonical();
        // The same combo in two slots would make the daemon's registration
        // fail (or, for a modifier tap, fire whichever matched first), so a
        // rebind takes the combo away from any slot that already had it.
        for slot in [
            &mut self.cfg.hotkey,
            &mut self.cfg.hotkey_desktop,
            &mut self.cfg.hotkey_both,
        ] {
            if slot.as_deref() == Some(text.as_str()) {
                *slot = None;
            }
        }
        match self.hotkey_slot {
            1 => self.cfg.hotkey_desktop = Some(text),
            2 => self.cfg.hotkey_both = Some(text),
            _ => self.cfg.hotkey = Some(text),
        }
        let what = self.hotkey_slot_label();
        self.cfg.save();
        self.settings.status = if service::is_installed() {
            match service::restart() {
                Ok(msg) => format!("{what} → {} · {msg}", combo.human()),
                Err(e) => format!("{what} → {} · {e}", combo.human()),
            }
        } else {
            format!(
                "{what} → {} · daemon not installed yet (wrat setup does it)",
                combo.human()
            )
        };
    }

    /// Unbind the selected hotkey slot. The main one is left alone: with no
    /// hotkey at all the daemon has nothing to listen for and exits.
    fn clear_hotkey(&mut self) {
        let what = self.hotkey_slot_label();
        match self.hotkey_slot {
            1 => self.cfg.hotkey_desktop = None,
            2 => self.cfg.hotkey_both = None,
            _ => {
                self.settings.status =
                    "the main hotkey can be changed but not removed".into();
                return;
            }
        }
        self.cfg.save();
        self.settings.status = match service::is_installed() {
            true => match service::restart() {
                Ok(msg) => format!("{what} removed · {msg}"),
                Err(e) => format!("{what} removed · {e}"),
            },
            false => format!("{what} removed"),
        };
    }

    /// Apply a value picked from a right-click dropdown.
    fn apply_dropdown(&mut self, option: usize, value: &str) {
        match option {
            0 => {
                self.cfg.source = value.to_string();
                self.source_override = None;
                self.restart_capture_in_place();
            }
            1 => {
                self.cfg.language = if value == "auto" {
                    None
                } else {
                    Some(value.to_string())
                };
            }
            4 => {
                self.viz_mode = VizMode::from_name(value);
                self.cfg.viz = value.to_string();
            }
            5 => self.cfg.theme = value.to_string(),
            7 => self.cfg.finish_anim = value.to_string(),
            _ => return,
        }
        self.cfg.save();
        self.settings.status = format!("→ {value}");
    }

    fn settings_apply(&mut self) {
        match self.settings.panel {
            0 => {
                let Some(row) = self.settings.engines.get(self.settings.engine_idx) else {
                    return;
                };
                let id = row.id.clone();
                let label = row.label.clone();
                // Cloud engine without a key: Enter opens the key input.
                if row.available.is_err() && engine::is_cloud(&id) {
                    self.key_input_engine = Some(id);
                    self.key_input.clear();
                    return;
                }
                self.cfg.engine = id;
                self.settings.status = format!("engine: {label}");
                self.settings.refresh(&self.cfg);
                self.engine_missing = engine::available(
                    &self.cfg.engine,
                    self.cfg.api_key_for(&self.cfg.engine).as_deref(),
                )
                .err();
                self.cfg.save();
            }
            1 => {
                let Some(model) = self.settings.models.get(self.settings.model_idx) else {
                    return;
                };
                match &model.status {
                    ModelStatus::NeedsDownload { url, dest } => {
                        if self.download.is_some() {
                            self.settings.status = "a download is already running".into();
                        } else {
                            self.start_download(model.id.clone(), url.clone(), dest.clone());
                        }
                    }
                    _ => {
                        self.cfg
                            .models
                            .insert(self.cfg.engine.clone(), model.id.clone());
                        self.settings.status = format!("model: {}", model.label);
                        self.cfg.save();
                    }
                }
            }
            2 => {
                if let Some(device) = self.settings.devices.get(self.settings.device_idx) {
                    self.cfg.device = Some(device.clone());
                    self.settings.status = format!("microphone: {device}");
                    self.cfg.save();
                    if self.capture.is_some() {
                        self.restart_recording();
                        self.screen = Screen::Settings; // stay here; recording restarted behind
                    }
                }
            }
            _ => {
                match self.settings.option_idx {
                    0 => {
                        self.cfg.cycle_source();
                        self.source_override = None;
                        // The desktop device is resolved fresh every take and
                        // never written back. Pinning whatever loopback was
                        // installed into the config is what made desktop takes
                        // record a silent BlackHole forever.
                        self.settings.status = match self.cfg.source() {
                            "mic" => "recording your microphone".into(),
                            s => match audio::desktop_source_label(self.cfg.desktop_device.as_deref()) {
                                (label, Some(audio::DesktopVia::Tap)) if cfg!(target_os = "macos") => {
                                    format!("{s}: {label}, macOS asks once for system audio recording")
                                }
                                (label, Some(audio::DesktopVia::Loopback)) => {
                                    format!("{s}: {label}, hears only what you route into it")
                                }
                                (label, Some(_)) => format!("{s}: {label}"),
                                (why, None) => format!("{s}: {why}"),
                            },
                        };
                        self.restart_capture_in_place();
                    }
                    1 => self.cfg.cycle_language(),
                    2 => self.cfg.quit_after_copy = !self.cfg.quit_after_copy,
                    3 => self.cfg.keep_recordings = !self.cfg.keep_recordings,
                    4 => {
                        self.viz_mode = self.viz_mode.next();
                        self.cfg.viz = self.viz_mode.name().to_string();
                    }
                    5 => {
                        let n = ui::theme::PALETTES.len();
                        let i = ui::theme::palette_index(&self.cfg.theme);
                        self.cfg.theme = ui::theme::PALETTES[(i + 1) % n].name.to_string();
                    }
                    6 => self.cfg.randomize = !self.cfg.randomize,
                    7 => {
                        let choices = ui::viz::finish_choices();
                        let i = choices
                            .iter()
                            .position(|c| c == self.cfg.finish_label())
                            .unwrap_or(0);
                        self.cfg.finish_anim = choices[(i + 1) % choices.len()].clone();
                        self.settings.status = format!("done animation: {}", self.cfg.finish_anim);
                    }
                    11 => self.cfg.push_to_talk = Some(!self.cfg.push_to_talk()),
                    // 8 main, 9 system audio, 10 mic+system
                    slot => {
                        self.hotkey_slot = slot.saturating_sub(8);
                        self.hotkey_capture = true;
                        self.settings.status = format!(
                            "press the new {} now (needs ctrl/alt) · t types one · x removes it · esc cancels",
                            self.hotkey_slot_label()
                        );
                        return; // don't save yet, capture handler does
                    }
                }
                self.cfg.save();
            }
        }
    }

    // ── onboarding ──────────────────────────────────────────────────────────

    fn key_onboard(&mut self, key: crossterm::event::KeyEvent) {
        let Some(ob) = &mut self.onboard else { return };

        // Text input (Groq key / typed combo) swallows everything first.
        if let Some(kind) = ob.input_kind {
            match key.code {
                KeyCode::Esc => {
                    ob.input.clear();
                    ob.input_kind = None;
                    if ob.hotkey_phase == HotkeyPhase::Type {
                        ob.hotkey_phase = HotkeyPhase::Capture;
                    }
                }
                KeyCode::Backspace => {
                    ob.input.pop();
                }
                KeyCode::Enter => {
                    let text = ob.input.trim().to_string();
                    ob.input.clear();
                    ob.input_kind = None;
                    match kind {
                        InputKind::ApiKey => {
                            if text.is_empty() {
                                ob.status = "no key entered".into();
                            } else {
                                let engine_id = ob.key_engine.clone();
                                self.cfg.api_keys.insert(engine_id.clone(), text);
                                self.cfg.engine = engine_id;
                                self.cfg.save();
                                self.settings.refresh(&self.cfg);
                                self.engine_missing = None;
                                // Key accepted → straight on to model choice.
                                let ob = self.onboard.as_mut().unwrap();
                                ob.step = Step::Model;
                                ob.sel = self.settings.model_idx;
                                ob.status = "✓ key saved".into();
                            }
                        }
                        InputKind::Combo => match onboard::Combo::parse(&text) {
                            Some(combo) => {
                                ob.targets = onboard::detect_targets(&combo);
                                ob.combo = Some(combo);
                                ob.sel = 0;
                                ob.hotkey_phase = HotkeyPhase::Target;
                            }
                            None => {
                                ob.status =
                                    "could not parse, try like: ctrl+alt+space or cmd+shift+d"
                                        .into()
                            }
                        },
                    }
                }
                KeyCode::Char(c) => ob.input.push(c),
                _ => {}
            }
            return;
        }

        match ob.step {
            Step::Welcome => match key.code {
                KeyCode::Enter => {
                    ob.step = Step::Engine;
                    ob.sel = self.settings.engine_idx;
                    ob.status.clear();
                }
                KeyCode::Char('s') => self.finish_onboard(),
                KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
                _ => {}
            },
            Step::Engine => match key.code {
                KeyCode::Up | KeyCode::Char('k') => ob.sel = ob.sel.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    ob.sel = (ob.sel + 1).min(self.settings.engines.len().saturating_sub(1))
                }
                KeyCode::Char('s') => {
                    ob.step = Step::Model;
                    ob.sel = self.settings.model_idx;
                    ob.status.clear();
                }
                KeyCode::Char('q') => self.should_quit = true,
                KeyCode::Enter => {
                    if ob.install.is_some() {
                        ob.status = "still working, hold on".into();
                        return;
                    }
                    let Some(row) = self.settings.engines.get(ob.sel) else {
                        return;
                    };
                    let id = row.id.clone();
                    match &row.available {
                        Ok(()) => {
                            self.cfg.engine = id;
                            self.cfg.save();
                            self.settings.refresh(&self.cfg);
                            self.engine_missing = None;
                            ob.step = Step::Model;
                            ob.sel = self.settings.model_idx;
                            ob.status.clear();
                        }
                        Err(hint) => {
                            if engine::is_cloud(&id) {
                                ob.key_engine = id;
                                ob.input_kind = Some(InputKind::ApiKey);
                                ob.status.clear();
                            } else if let Some((bin, args)) = onboard::install_command(&id) {
                                let label = format!("{bin} {}", args.join(" "));
                                ob.status.clear();
                                ob.install =
                                    Some(onboard::spawn_install(label, bin, args));
                            } else {
                                let cmd = hint
                                    .split_once(": ")
                                    .map(|(_, c)| c.to_string())
                                    .unwrap_or_else(|| hint.clone());
                                let _ = clipboard::copy(&cmd);
                                ob.status = format!(
                                    "can't run this one for you, copied `{cmd}`; run it in another terminal, then press enter again"
                                );
                                self.settings.refresh(&self.cfg);
                            }
                        }
                    }
                }
                _ => {}
            },
            Step::Model => match key.code {
                KeyCode::Up | KeyCode::Char('k') => ob.sel = ob.sel.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    ob.sel = (ob.sel + 1).min(self.settings.models.len().saturating_sub(1))
                }
                KeyCode::Char('s') => self.onboard_start_mic(),
                KeyCode::Char('q') => self.should_quit = true,
                KeyCode::Enter => {
                    if ob.install.is_some() || self.download.is_some() {
                        ob.status = "still working, hold on".into();
                        return;
                    }
                    let Some(model) = self.settings.models.get(ob.sel).cloned() else {
                        return;
                    };
                    self.cfg
                        .models
                        .insert(self.cfg.engine.clone(), model.id.clone());
                    self.cfg.save();
                    match model.status {
                        ModelStatus::Installed | ModelStatus::Cloud => self.onboard_start_mic(),
                        ModelStatus::NeedsDownload { url, dest } => {
                            self.start_download(model.id, url, dest);
                        }
                        ModelStatus::AutoDownload => {
                            let ob = self.onboard.as_mut().unwrap();
                            ob.status.clear();
                            ob.install = Some(onboard::spawn_warm(
                                self.cfg.engine.clone(),
                                model.id,
                            ));
                        }
                    }
                }
                _ => {}
            },
            Step::Mic => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    ob.sel = ob.sel.saturating_sub(1);
                    self.onboard_switch_device();
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    ob.sel = (ob.sel + 1).min(self.settings.devices.len().saturating_sub(1));
                    self.onboard_switch_device();
                }
                KeyCode::Char('q') => self.should_quit = true,
                KeyCode::Enter => {
                    ob.step = Step::Hotkey;
                    ob.hotkey_phase = HotkeyPhase::Capture;
                    ob.sel = 0;
                    ob.status.clear();
                }
                _ => {}
            },
            Step::Hotkey => self.key_onboard_hotkey(key),
            Step::Done => {
                if key.code == KeyCode::Enter {
                    self.finish_onboard();
                }
            }
        }
    }

    fn key_onboard_hotkey(&mut self, key: crossterm::event::KeyEvent) {
        let Some(ob) = &mut self.onboard else { return };
        match ob.hotkey_phase {
            HotkeyPhase::Capture => {
                let mods = key.modifiers;
                let has_mod = mods.contains(KeyModifiers::CONTROL)
                    || mods.contains(KeyModifiers::ALT)
                    || mods.contains(KeyModifiers::SUPER);
                if has_mod {
                    let key_name = match key.code {
                        KeyCode::Char(' ') => Some("space".to_string()),
                        KeyCode::Char(c) => Some(c.to_lowercase().to_string()),
                        KeyCode::F(n) => Some(format!("f{n}")),
                        _ => None,
                    };
                    if let Some(k) = key_name {
                        let combo = onboard::Combo {
                            cmd: mods.contains(KeyModifiers::SUPER),
                            ctrl: mods.contains(KeyModifiers::CONTROL),
                            alt: mods.contains(KeyModifiers::ALT),
                            shift: mods.contains(KeyModifiers::SHIFT),
                            key: k,
                        };
                        ob.status = format!("captured {}", combo.human());
                        ob.targets = onboard::detect_targets(&combo);
                        ob.combo = Some(combo);
                        ob.sel = 0;
                        ob.hotkey_phase = HotkeyPhase::Target;
                    }
                    return;
                }
                match key.code {
                    KeyCode::Char('p') => {
                        ob.hotkey_phase = HotkeyPhase::Preset;
                        ob.sel = 0;
                        ob.status.clear();
                    }
                    KeyCode::Char('t') => {
                        ob.input_kind = Some(InputKind::Combo);
                        ob.hotkey_phase = HotkeyPhase::Type;
                        ob.status.clear();
                    }
                    KeyCode::Char('s') => {
                        ob.hotkey_done = None;
                        ob.step = Step::Done;
                        ob.status.clear();
                    }
                    KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
                    _ => {
                        ob.status =
                            "that had no ctrl/alt in it, plain keys make bad global hotkeys"
                                .into();
                    }
                }
            }
            HotkeyPhase::Preset => {
                let presets = onboard::presets();
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => ob.sel = ob.sel.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => {
                        ob.sel = (ob.sel + 1).min(presets.len().saturating_sub(1))
                    }
                    KeyCode::Esc => ob.hotkey_phase = HotkeyPhase::Capture,
                    KeyCode::Enter => {
                        if let Some(combo) = presets.get(ob.sel).cloned() {
                            ob.targets = onboard::detect_targets(&combo);
                            ob.combo = Some(combo);
                            ob.sel = 0;
                            ob.hotkey_phase = HotkeyPhase::Target;
                        }
                    }
                    _ => {}
                }
            }
            HotkeyPhase::Type => {
                // Reached once the input box was closed: by a parse error (the
                // status says why, reopen it) or by esc (go back to capture).
                // Reopening unconditionally made esc a no-op, which left skip
                // and quit unreachable from this step.
                if key.code == KeyCode::Esc {
                    ob.hotkey_phase = HotkeyPhase::Capture;
                } else {
                    ob.input_kind = Some(InputKind::Combo);
                }
            }
            HotkeyPhase::Target => match key.code {
                KeyCode::Up | KeyCode::Char('k') => ob.sel = ob.sel.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    ob.sel = (ob.sel + 1).min(ob.targets.len().saturating_sub(1))
                }
                KeyCode::Char('b') | KeyCode::Esc => {
                    ob.hotkey_phase = HotkeyPhase::Capture;
                    ob.status.clear();
                }
                KeyCode::Enter => {
                    let Some(target) = ob.targets.get(ob.sel) else {
                        return;
                    };
                    if target.builtin {
                        // Save the combo, install the login service, done.
                        if let Some(combo) = &ob.combo {
                            self.cfg.hotkey = Some(combo.canonical());
                            self.cfg.save();
                        }
                        let outcome = service::install();
                        let ob = self.onboard.as_mut().unwrap();
                        match outcome {
                            Ok(msg) => {
                                ob.hotkey_done = Some(msg);
                                ob.step = Step::Done;
                                ob.status.clear();
                            }
                            Err(e) => {
                                ob.status = format!(
                                    "✗ {e}, pick another option below, the key is saved either way"
                                );
                            }
                        }
                    } else if target.write_path.is_some() {
                        match onboard::write_target(target) {
                            Ok(msg) => {
                                ob.hotkey_done = Some(msg);
                                ob.step = Step::Done;
                                ob.status.clear();
                            }
                            Err(e) => {
                                // Failsafe: whatever went wrong, the snippet
                                // still lands in the clipboard.
                                let _ = clipboard::copy(&target.snippet);
                                ob.hotkey_done = Some(format!("snippet copied ({e})"));
                                ob.step = Step::Done;
                            }
                        }
                    } else {
                        let _ = clipboard::copy(&target.snippet);
                        ob.hotkey_done =
                            Some(format!("snippet copied, {}", target.reload_hint));
                        ob.step = Step::Done;
                    }
                }
                _ => {}
            },
        }
    }

    fn onboard_start_mic(&mut self) {
        match Capture::start_with(
            self.cfg.device.as_deref(),
            &new_recording_path(),
            audio::Source::from_name(self.source_name()),
            self.cfg.desktop_device.as_deref(),
        ) {
            Ok(cap) => {
                self.spectro.reset(cap.sample_rate);
                self.capture = Some(cap);
                self.capture_error = self.capture.as_ref().and_then(|c| c.warning.clone());
            }
            Err(e) => self.capture_error = Some(e),
        }
        self.settings.refresh(&self.cfg);
        if let Some(ob) = &mut self.onboard {
            ob.step = Step::Mic;
            ob.sel = self.settings.device_idx;
            ob.mic_ok = false;
            ob.status = match &self.capture_error {
                Some(e) => format!("✗ {e}"),
                None => String::new(),
            };
        }
    }

    fn onboard_switch_device(&mut self) {
        let Some(ob) = &self.onboard else { return };
        if let Some(device) = self.settings.devices.get(ob.sel) {
            self.cfg.device = Some(device.clone());
            self.cfg.save();
        }
        let sel = ob.sel;
        self.onboard_start_mic();
        if let Some(ob) = &mut self.onboard {
            ob.sel = sel;
        }
    }

    fn finish_onboard(&mut self) {
        self.cfg.save(); // creates the config file → onboarding won't re-run
        self.onboard = None;
        self.engine_missing =
            engine::available(&self.cfg.engine, self.cfg.api_key_for(&self.cfg.engine).as_deref()).err();
        self.restart_recording();
    }

    fn start_download(&mut self, model_id: String, url: String, dest: PathBuf) {
        let dl = Arc::new(Download {
            engine: self.cfg.engine.clone(),
            model_id,
            received: AtomicU64::new(0),
            total: AtomicU64::new(0),
            done: Mutex::new(None),
        });
        self.download = Some(dl.clone());
        self.settings.status = format!("downloading {}…", dl.model_id);
        std::thread::spawn(move || {
            let result = download_file(&url, &dest, &dl);
            if let Ok(mut done) = dl.done.lock() {
                *done = Some(result);
            }
        });
    }

    fn restart_recording(&mut self) {
        #[cfg(target_os = "macos")]
        self.raise_window();
        self.finish_at = None;
        self.finishing = None;
        self.capture = None;
        self.transcript = None;
        self.error = None;
        self.current_file = None;
        self.archive_path = None;
        self.file_queue.clear();
        self.batch.clear();
        self.copied_at = None;
        self.transcribe_took = None;
        match Capture::start_with(
            self.cfg.device.as_deref(),
            &new_recording_path(),
            audio::Source::from_name(self.source_name()),
            self.cfg.desktop_device.as_deref(),
        ) {
            Ok(cap) => {
                self.spectro.reset(cap.sample_rate);
                self.scope_buf.clear();
                self.capture = Some(cap);
                self.capture_error = self.capture.as_ref().and_then(|c| c.warning.clone());
            }
            Err(e) => self.capture_error = Some(e),
        }
        self.screen = Screen::Record;
    }

    fn stop_and_transcribe(&mut self) {
        let Some(capture) = self.capture.take() else {
            return;
        };
        // The recording already exists on disk, the capture streamed it there
        // as it arrived, so there is nothing to encode here and no length cap.
        let (wav, seconds) = match capture.finish() {
            Ok(pair) => pair,
            Err(e) => {
                self.error = Some(e);
                self.screen = Screen::Result;
                return;
            }
        };
        if seconds < MIN_RECORDING_SECS {
            let _ = std::fs::remove_file(&wav);
            self.error = Some("recording too short, nothing to transcribe".into());
            self.screen = Screen::Result;
            return;
        }
        self.rec_seconds = seconds;

        // Kept recordings are archived as m4a, roughly a fifth the size of
        // the WAV for speech, and a format every cloud engine accepts as-is.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let archive = self.cfg.keep_recordings.then(|| {
            let dir = crate::history::recordings_dir();
            let _ = std::fs::create_dir_all(&dir);
            dir.join(format!("wrat-{stamp}.m4a"))
        });
        self.wav_path = Some(wav.clone());
        self.archive_path = archive.clone();

        let model = self.cfg.model_for(&self.cfg.engine);
        let language = self.cfg.language.clone();
        let api_key = self.cfg.api_key_for(&self.cfg.engine);
        let engine_id = self.cfg.engine.clone();
        let (tx, rx): (Sender<Result<String, String>>, _) = mpsc::channel();
        std::thread::spawn(move || {
            // Archive first: transcoding to m4a shrinks speech ~5x, and the
            // result is also what gets uploaded, so long recordings can't trip
            // the 25 MB cloud cap the way raw WAV did (Groq answered 413).
            let source = match &archive {
                Some(m4a) if crate::media::transcode_m4a(&wav, m4a).is_ok() => {
                    let _ = std::fs::remove_file(&wav);
                    m4a.clone()
                }
                // No encoder (Linux without ffmpeg): keep the wav itself rather
                // than silently keeping nothing while the temp file piles up.
                Some(m4a) => {
                    let kept = m4a.with_extension("wav");
                    if std::fs::rename(&wav, &kept).is_ok() {
                        kept
                    } else {
                        wav.clone()
                    }
                }
                None => wav.clone(),
            };
            // `prepare` is a no-op when the engine already accepts this file,
            // and converts (e.g. m4a -> wav for whisper-cli) when it doesn't.
            let result = match crate::media::prepare(&source, &engine_id) {
                Ok(prepared) => {
                    let job = Job {
                        wav: prepared.clone(),
                        model,
                        language,
                        api_key,
                    };
                    let out = engine::transcribe(&engine_id, &job);
                    if crate::media::is_temp_conversion(&source, &prepared) {
                        let _ = std::fs::remove_file(&prepared);
                    }
                    out
                }
                Err(e) => Err(e),
            };
            let _ = tx.send(result);
        });
        self.job_rx = Some(rx);
        self.transcribe_started = Some(Instant::now());
        self.screen = Screen::Transcribing;
    }

    fn cleanup(&mut self) {
        crate::daemon::clear_instance();
        self.capture = None;
        // Working wavs are temp files; the archive (if any) lives elsewhere.
        if let Some(p) = self.wav_path.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}


/// Should the "grant Accessibility" banner show?
///
/// The launch script drops a `window-bounds.needs-accessibility` marker when
/// System Events refuses to place the window, and only clears it the next time
/// that same placement succeeds. If the window then lives on the main display
/// (positive coordinates, a path that never touches System Events), the marker
/// is never revisited and the banner nags forever, including long after the
/// user has granted the permission. Two ways out, both self-healing:
///
///   * ask macOS whether the grant exists now (TCC attributes a CLI's
///     Accessibility use to the terminal responsible for it, which is exactly
///     the "enable Terminal" the banner asks for), and
///   * ignore a marker nothing has refreshed in the last hour. A launch that
///     still can't place the window re-touches it every time, so a genuinely
///     broken setup keeps the banner and everything else ages out.
fn needs_accessibility() -> bool {
    let Some(marker) = dirs::data_dir()
        .map(|d| d.join("wrat").join("window-bounds.needs-accessibility"))
        .filter(|p| p.exists())
    else {
        return false;
    };
    let fresh = std::fs::metadata(&marker)
        .and_then(|m| m.modified())
        .map(|t| t.elapsed().map(|age| age < Duration::from_secs(3600)).unwrap_or(true))
        .unwrap_or(false);
    if !fresh || accessibility_granted() {
        let _ = std::fs::remove_file(&marker);
        return false;
    }
    true
}

#[cfg(target_os = "macos")]
fn accessibility_granted() -> bool {
    // AXIsProcessTrusted only reads the current TCC state, it never prompts.
    // Declared as the C `Boolean` (a byte) rather than Rust's `bool`, whose
    // only legal bit patterns are 0 and 1.
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
    }
    unsafe { AXIsProcessTrusted() != 0 }
}

#[cfg(not(target_os = "macos"))]
fn accessibility_granted() -> bool {
    true // no such permission elsewhere; the marker is macOS-only anyway
}

/// Clock-derived seed for the one-shot animations. Nanoseconds are plenty of
/// entropy for "look different every time" and cost no dependency.
fn fresh_seed(fallback: u32) -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(fallback)
}

/// Fresh working file for a new recording. Audio streams here live; on stop
/// it is transcoded to m4a for archiving (small) or deleted (if the user
/// isn't keeping recordings).
fn new_recording_path() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("wrat-rec-{stamp}.wav"))
}

fn pick_default_engine(cfg: &Config) -> String {
    for id in engine::ENGINES {
        if engine::available(id, cfg.api_key_for(id).as_deref()).is_ok() {
            return id.to_string();
        }
    }
    // Nothing installed: default to whisper.cpp (best install story everywhere)
    //, the UI will show the install hint.
    "whispercpp".to_string()
}

fn download_file(url: &str, dest: &std::path::Path, dl: &Download) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("could not create {parent:?}: {e}"))?;
    }
    let response = ureq::get(url)
        .timeout(std::time::Duration::from_secs(3600))
        .call()
        .map_err(|e| format!("request failed: {e}"))?;
    if let Some(len) = response
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok())
    {
        dl.total.store(len, Ordering::Relaxed);
    }

    let tmp = dest.with_extension("part");
    let mut file =
        std::fs::File::create(&tmp).map_err(|e| format!("could not create file: {e}"))?;
    let mut reader = response.into_reader();
    let mut buf = [0u8; 65536];
    loop {
        let n = std::io::Read::read(&mut reader, &mut buf).map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut file, &buf[..n]).map_err(|e| format!("write: {e}"))?;
        dl.received.fetch_add(n as u64, Ordering::Relaxed);
    }
    drop(file);
    std::fs::rename(&tmp, dest).map_err(|e| format!("could not move file into place: {e}"))?;
    Ok(())
}
