//! The meeting screen: one recording for as long as it takes, then its file.

use super::*;
use wrat_core::meeting::{self, LiveLine, Meeting, MeetingDone};

/// More columns than a terminal has.
const PAST: usize = 400;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Phase {
    #[default]
    Off,
    Recording,
    Writing,
    Done,
    Failed,
}

/// What the screen shows, brought up to date every tick.
#[derive(Default)]
pub struct MeetingUi {
    pub phase: Phase,
    pub elapsed: Duration,
    pub paused: bool,
    /// Yours and everyone else's.
    pub levels: (f32, f32),
    /// The levels up to now, newest last, for the graphs drawn without words.
    pub past: std::collections::VecDeque<(f32, f32)>,
    /// The words come in while it runs.
    pub live: bool,
    pub lines: Vec<LiveLine>,
    revision: u64,
    pub problem: Option<String>,
    /// Where the audio and the text go, see `meeting::destination`.
    pub goes: String,
    pub percent: u8,
    /// The transcript is done, the summary is being made.
    pub summing: bool,
    pub done: Option<MeetingDone>,
    pub error: Option<String>,
    /// Earlier ones whose audio still waits.
    pub waiting: usize,
    running: Option<Meeting>,
    writing: Option<Writing>,
}

struct Writing {
    percent: Arc<std::sync::atomic::AtomicU8>,
    stage: Arc<std::sync::atomic::AtomicU8>,
    done: Receiver<Result<MeetingDone, String>>,
}

impl App {
    pub(super) fn start_meeting(&mut self) {
        self.screen = Screen::Meeting;
        self.capture = None;
        self.live = None;
        self.meeting = MeetingUi {
            waiting: meeting::unfinished().len(),
            goes: meeting::destination(&self.cfg),
            ..Default::default()
        };
        match Meeting::start(&self.cfg) {
            Ok(running) => {
                self.meeting.running = Some(running);
                self.meeting.phase = Phase::Recording;
            }
            Err(e) => {
                self.meeting.phase = Phase::Failed;
                self.meeting.error = Some(e);
            }
        }
    }

    fn finish_meeting(&mut self) {
        let Some(running) = self.meeting.running.take() else {
            return;
        };
        let stage = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let (tx, done) = mpsc::channel();
        self.meeting.writing = Some(Writing {
            percent: running.percent.clone(),
            stage: stage.clone(),
            done,
        });
        self.meeting.phase = Phase::Writing;
        std::thread::spawn(move || {
            let _ = tx.send(running.finish(&stage));
        });
    }

    /// The meeting's hotkey, or `None` for that of a take. False: it is not
    /// about a meeting.
    pub(super) fn meeting_signal(&mut self, source: Option<&str>) -> bool {
        let own = source == Some(hotkeys::MEETING);
        match self.meeting.phase {
            Phase::Recording if own => self.finish_meeting(),
            // A take would want the same window. The meeting goes on.
            Phase::Recording | Phase::Writing => {}
            _ if !own => return false,
            _ if self.recording() || self.screen == Screen::Transcribing => {
                self.capture_error = Some("finish this take before starting a meeting".into());
            }
            _ => self.start_meeting(),
        }
        true
    }

    pub(super) fn key_meeting(&mut self, code: KeyCode) {
        match (self.meeting.phase, code) {
            (Phase::Recording, KeyCode::Enter) => self.finish_meeting(),
            (Phase::Recording, KeyCode::Char('p' | ' ')) => {
                if let Some(m) = &mut self.meeting.running {
                    if m.paused() {
                        m.resume();
                    } else {
                        m.pause();
                    }
                }
            }
            (Phase::Done, KeyCode::Char('o') | KeyCode::Enter) => {
                if let Some(done) = &self.meeting.done {
                    crate::paste::open_file(&done.path);
                }
            }
            (Phase::Done | Phase::Failed, KeyCode::Char('m')) => self.start_meeting(),
            (Phase::Done | Phase::Failed, KeyCode::Char('r')) => self.restart_recording(),
            (_, KeyCode::Char('q') | KeyCode::Esc) => self.should_quit = true,
            _ => {}
        }
    }

    pub(super) fn tick_meeting(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        let ui = &mut self.meeting;
        if let Some(m) = &ui.running {
            ui.elapsed = m.elapsed();
            ui.paused = m.paused();
            ui.levels = m.levels();
            ui.problem = m.problem();
            if !ui.paused {
                ui.past.push_back(ui.levels);
                if ui.past.len() > PAST {
                    ui.past.pop_front();
                }
            }
            ui.live = m.has_lines();
            let revision = m.lines_revision();
            if revision != ui.revision {
                ui.revision = revision;
                ui.lines = m.lines();
            }
        }
        if let Some(w) = &ui.writing {
            ui.percent = w.percent.load(Relaxed);
            ui.summing = w.stage.load(Relaxed) == STAGE_POLISHING;
            let result = match w.done.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err("it stopped unexpectedly".to_string()),
            };
            ui.writing = None;
            match result {
                Ok(done) => {
                    ui.phase = Phase::Done;
                    ui.done = Some(done);
                }
                Err(e) => {
                    ui.phase = Phase::Failed;
                    ui.error = Some(e);
                }
            }
        }
    }

    /// What to say on the way out: audio that is not a file yet.
    pub fn meeting_left(&self) -> Option<&'static str> {
        let left = matches!(self.meeting.phase, Phase::Recording | Phase::Writing);
        left.then_some("the meeting is kept, write it up with: wrat meeting --finish")
    }
}
