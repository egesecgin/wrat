// Spelled out so the same paths hold when the screenshot example compiles
// this file as a module of its own (examples/shots).
#[path = "app/demo.rs"]
pub(crate) mod demo;
#[path = "app/look.rs"]
mod look;
#[path = "app/meeting.rs"]
pub mod meeting;
#[path = "app/polish_ui.rs"]
mod polish_ui;
#[path = "app/rewrite.rs"]
pub mod rewrite;
pub use polish_ui::{polish_trial_text, rule_language, rule_style, InputFor, ListKind, PolishUi};

use crate::audio::{self, Capture};
use crate::config::{Config, Summary};
use crate::engine::{self, library, ModelStatus};
use crate::onboard::{self, Combo, HotkeyPhase, InputKind, Onboard, Step};
use crate::scene::Scene;
use crate::{clipboard, history, hotkeys, service, ui};

use wrat_core::live::{Live, LiveText};
use wrat_core::search::{Filter, Index, Query};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::DefaultTerminal;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(33);
const SYSTEM_WAITING: &str = if cfg!(target_os = "macos") {
    "waiting for system audio: if macOS is asking, click Allow for Wrat Audio"
} else {
    "waiting for system audio"
};
const SYSTEM_SILENT: &str = if cfg!(target_os = "macos") {
    "system audio is pure silence: nothing playing, or Wrat Audio isn't allowed yet (press g for the setting)"
} else {
    "system audio is pure silence: is anything playing?"
};

/// The characters in a run of key presses.
fn typed_text(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Key(k) if k.kind == KeyEventKind::Press => match k.code {
                KeyCode::Char(c) => Some(c),
                KeyCode::Enter => Some('\n'),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn is_system_notice(e: &Option<String>) -> bool {
    matches!(e.as_deref(), Some(SYSTEM_WAITING) | Some(SYSTEM_SILENT))
}

/// Roll a new look for surprise mode, never the view or colours already showing.
fn surprise(cfg: &mut Config) {
    let seed = ui::viz::fresh_seed();
    let views = VizMode::ALL.len();
    let pos = |name: &str| {
        VizMode::ALL
            .iter()
            .position(|m| m.name() == name)
            .unwrap_or(0)
    };
    let pick =
        |salt: u32, last: usize| ui::viz::pick_new(ui::viz::fresh_seed() ^ salt, views, last);
    cfg.viz = VizMode::ALL[pick(seed, pos(&cfg.viz))].name().to_string();
    cfg.viz2 = VizMode::ALL[pick(seed.rotate_left(11), pos(&cfg.viz2))]
        .name()
        .to_string();
    // The fixed themes only: "custom" and "follow the app" are the app's
    // colours, not a roll of the dice. Written to the terminal's own theme,
    // never to the palette the app reads.
    let themes = &ui::theme::THEMES;
    let now = themes
        .iter()
        .position(|t| t.name == ui::theme::chosen(cfg))
        .unwrap_or(0);
    let t = ui::viz::pick_new(seed >> 7, themes.len(), now);
    cfg.look.theme = themes[t].name.to_string();
}

/// Mic and system summed into `out`, one graph's worth. The two may run at
/// different rates: they are lined up by their place in the window, which is
/// all a graph needs.
fn mix_tracks(x: &VecDeque<f32>, y: &VecDeque<f32>, out: &mut VecDeque<f32>) {
    let (n, m) = (x.len(), y.len());
    out.clear();
    if n == 0 {
        out.extend(y.iter().copied());
        return;
    }
    out.extend(x.iter().enumerate().map(|(i, v)| {
        let other = if m == 0 {
            0.0
        } else {
            y[(i * m / n).min(m - 1)]
        };
        (v + other).clamp(-1.0, 1.0)
    }));
}

/// A little synthetic signal for previews: voiced syllables for the first
/// graph, something busier and steadier (music-ish) for the second.
fn demo_voice(buf: &mut VecDeque<f32>, tick: u32, pane: usize) -> f32 {
    let t0 = tick as f32 * TICK.as_secs_f32();
    const N: usize = 533; // one tick at 16 kHz
    let mut peak = 0.0f32;
    for i in 0..N {
        let t = t0 + i as f32 / 16_000.0;
        let s = if pane == 0 {
            let syllable = ((t * 5.1).sin() * 0.5 + 0.5).powi(2);
            let phrase = if (t % 5.0) < 3.6 { 1.0 } else { 0.03 };
            let pitch = 140.0 + 30.0 * (t * 0.7).sin();
            let voice: f32 = (1..7)
                .map(|h| (std::f32::consts::TAU * pitch * h as f32 * t).sin() / h as f32)
                .sum();
            voice * syllable * phrase * 0.42
        } else {
            let beat = (1.0 - (t * 2.0).fract()).powi(3);
            let bass = (std::f32::consts::TAU * 70.0 * t).sin() * beat;
            let pad = (std::f32::consts::TAU * 330.0 * t).sin() * 0.18
                + (std::f32::consts::TAU * 880.0 * t).sin() * 0.1 * (t * 0.9).sin().abs();
            (bass + pad) * 0.55
        };
        peak = peak.max(s.abs());
        if buf.len() >= audio::VIZ_SAMPLES {
            buf.pop_front();
        }
        buf.push_back(s);
    }
    peak.min(1.0)
}
use wrat_core::take::MIN_RECORDING_SECS;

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
    /// Pick how the record screen looks, with a live preview.
    Look,
    /// Transcript clean-up: AI backend, style, instructions, dictionary.
    Polish,
    Meeting,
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

    /// View for the second graph: bars unless one was chosen, so a fresh
    /// mic + system take shows two different things side by side.
    pub fn from_second(name: &str) -> VizMode {
        Self::ALL
            .into_iter()
            .find(|m| m.name() == name)
            .unwrap_or(VizMode::Bars)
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
    /// A graph on the record screen.
    Viz(usize),
    /// A row on the look screen.
    LookRow(usize),
    /// A row on the clean-up screen.
    PolishRow(usize),
    /// An entry of the list beside the clean-up rows.
    ListRow(usize),
    /// An entry in the open right-click dropdown.
    DropdownItem(usize),
    /// A row in the history list.
    HistoryRow(usize),
    /// A tab of the top bar: record, history, settings, look.
    Tab(usize),
}

/// A take that is shown as live without a device behind it: screenshots and
/// layout tests draw the recording screen from this.
pub struct Staged {
    pub device: String,
    pub labels: Vec<&'static str>,
}

/// How many loudness readings the level history keeps (about eight seconds).
pub const LEVEL_TRACE: usize = 240;

/// What a transcription job learned besides its result.
#[derive(Default)]
struct JobNote {
    raw: Option<String>,
    warning: Option<String>,
    /// The take ended in "send it": press Return once it is pasted.
    press_enter: bool,
}

/// Progress of the job in flight, for the transcribing screen.
pub use wrat_core::take::STAGE_POLISHING;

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

pub use wrat_core::engine::Download;

/// A setting whose value is typed, in a popup over the settings.
#[derive(Clone, Copy, PartialEq)]
pub enum TextFor {
    NotesFile,
    MeetingsFolder,
}

impl TextFor {
    pub fn title(self) -> &'static str {
        match self {
            TextFor::NotesFile => "notes file, %Y %m %d are the date",
            TextFor::MeetingsFolder => "meetings folder, %Y %m %d are the date",
        }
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
    /// The engine's model library, row for row with `models` (empty for a
    /// cloud engine): size, what it is good at, whether it is here.
    pub library: Vec<library::Model>,
    /// The model the library suggests for this machine.
    pub recommended: String,
    /// What wrat's model folder takes on disk.
    pub disk: u64,
    /// A model `x` was pressed on once; a second `x` deletes it.
    pub confirm_delete: Option<String>,
    pub devices: Vec<String>,
    pub status: String,
}

// source, language, quit-after-copy, keep, viz, theme, surprise, done-anim,
// hotkey, hotkey (system audio), hotkey (mic+system), push-to-talk,
// hands-free lock, hotkey (voice command), auto-paste, look, clean-up,
// mic + desktop graphs, live words, spoken commands, spoken send,
// hotkey (note), notes file, hotkey (paste last), hotkey (meeting),
// meetings folder, meeting summary
pub const OPTION_COUNT: usize = 27;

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
            library: Vec::new(),
            recommended: String::new(),
            disk: 0,
            confirm_delete: None,
            devices: Vec::new(),
            status: String::new(),
        }
    }

    /// The engine's models and the library's view of them, read again (after
    /// a download, a delete, or a change of engine). Touches no devices.
    pub(crate) fn refresh_models(&mut self, cfg: &Config) {
        self.models = engine::models(&cfg.engine);
        self.library = library::list(&cfg.engine);
        if self.library.len() != self.models.len() {
            self.library.clear();
        }
        self.recommended = if self.library.is_empty() {
            String::new()
        } else {
            library::recommended(&cfg.engine).to_string()
        };
        self.disk = library::disk_use();
        self.confirm_delete = None;
        let current = cfg.model_for(&cfg.engine);
        self.model_idx = self
            .models
            .iter()
            .position(|m| m.id == current)
            .unwrap_or(0);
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

        self.refresh_models(cfg);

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
    /// One set of graphs per track: mic and system get their own.
    pub scenes: [Scene; 2],
    /// Which graph `v` and clicks act on when two are showing.
    pub pane: usize,
    /// Clickable regions from the last draw.
    pub hits: Vec<(Rect, Hit)>,
    /// Settings: which cloud provider a key is being typed for, plus buffer.
    pub key_input_engine: Option<String>,
    pub key_input: String,
    /// Settings: next modifier combo pressed becomes the global hotkey.
    pub hotkey_capture: bool,
    /// A path being typed in `key_input`.
    pub text_input: Option<TextFor>,
    /// Which hotkey is being (re)bound, see `hotkey_field`.
    pub hotkey_slot: usize,
    /// Settings: typing a combo as text instead (needed for modifier-only
    /// combos like ctrl+shift, which terminals can't deliver as key events).
    pub hotkey_typing: bool,
    pub screen: Screen,
    /// Where settings goes back to.
    pub return_to: Screen,
    /// Where the look screen goes back to. Its own field: it used to borrow
    /// `return_to`, so opening look *from* settings made settings return to
    /// itself, and nothing but ctrl+c got you out of it again.
    pub look_return: Screen,
    pub viz_modes: [VizMode; 2],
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
    ticks: u32,
    take_started_tick: u32,
    /// Launched by the global hotkey: watch for toggle presses, sparkle out.
    hotkey_mode: bool,
    /// When set, an exit animation is playing; quit when it finishes.
    pub exiting: Option<ExitAnim>,
    /// The key overlay (`?`).
    pub help: bool,
    /// Loudness of each graph over the last seconds, oldest first.
    pub levels: [VecDeque<f32>; 2],
    /// The words so far of the take being recorded, when they are on, and
    /// what they were last time they changed.
    live: Option<Live>,
    live_seen: u64,
    pub live_text: LiveText,
    /// Drawn as recording without a capture (screenshots, tests).
    pub staged: Option<Staged>,
    /// Open right-click dropdown in settings, if any.
    pub dropdown: Option<Dropdown>,
    /// Dropped/CLI media files waiting to be transcribed.
    pub file_queue: VecDeque<PathBuf>,
    /// File currently being transcribed (shown in the UI), 1-based position.
    pub current_file: Option<(String, usize, usize)>,
    /// Transcripts collected from a multi-file batch.
    batch: Vec<String>,
    /// Fake voices for previews when there's no live signal to show.
    demo: [VecDeque<f32>; 2],
    /// Mic and system summed into one signal, for the single combined graph.
    mix: VecDeque<f32>,
    /// Look screen: selected row, and the preview's "two sources" toggle.
    pub look_sel: usize,
    pub look_both: bool,
    /// Look screen: a done animation playing inside the preview.
    pub look_finish: Option<FinishAnim>,
    /// The finish effect that played last, so "random" never repeats it.
    last_finish: Option<ui::viz::FinishFx>,
    /// Clean-up screen state.
    pub polish_ui: PolishUi,
    /// Raw transcript and progress of the job in flight.
    job_note: Arc<Mutex<JobNote>>,
    pub job_stage: Arc<std::sync::atomic::AtomicU8>,
    /// Raw (uncleaned) version of the current transcript, `u` brings it back.
    pub raw_transcript: Option<String>,
    /// A problem with clean-up or pasting that didn't cost the transcript.
    pub soft_warning: Option<String>,
    /// This take asked for Return after its paste.
    press_enter: bool,
    /// The clean key was pressed during this take: with the clean mode "on a
    /// key", it is the one take that is cleaned up.
    pub clean_marked: bool,
    /// Modifier keys seen while capturing a hotkey.
    capture_mods: u64,
    /// The launch script could not place the window on the secondary display
    /// (Terminal lacks the Accessibility grant), show how to fix it.
    pub accessibility_hint: bool,
    /// Loaded transcription history (newest first) + cursor for the screen.
    pub history: Vec<history::Entry>,
    /// Position in `history_view`, the entries the search lets through.
    pub history_sel: usize,
    /// What is typed into the history search, and whether typing goes there.
    pub history_query: String,
    pub history_searching: bool,
    /// Indexes into `history`, best match first.
    pub history_view: Vec<usize>,
    history_index: Index,
    /// Which screen History returns to on Esc.
    pub history_return: Screen,
    /// `--quick`: quit once the transcript is copied. Kept out of the config
    /// on purpose; it used to be written into it, so one `wrat -q` turned
    /// "quit after copy" on for good.
    quick: bool,
    /// Recording source pinned by the hotkey that started this take, which
    /// overrides the `source` setting until a plain hotkey tap clears it.
    source_override: Option<String>,
    /// This take is a spoken instruction for the selected text, not dictation.
    command_take: bool,
    pub meeting: meeting::MeetingUi,
    pub rewrite: rewrite::RewriteUi,
    /// The message line of the history screen.
    pub history_note: Option<String>,
    /// This take goes to the notes file, not to the clipboard and an app.
    note_take: bool,
    /// The file the last take was added to, when it was a note.
    pub noted: Option<PathBuf>,
    /// The app this take should be pasted back into, noted when the take
    /// *starts*. It used to be read when the take stopped, by which point the
    /// stopping tap had already overwritten it with wrat's own terminal; and a
    /// take started by hand picked up whatever app some earlier hotkey press
    /// had left on file, and pasted there.
    take_front: Option<String>,
    /// Hands-free lock: a held hotkey let go and tapped again at once keeps
    /// the take recording (with `double_tap_lock` on).
    latch: wrat_core::hotkeys::Latch,
    /// Edit selection: the text selected in the app in front, copied as the
    /// take started.
    selection: Option<String>,
    /// The clipboard from before the selection was copied, put back once the
    /// edited text has been pasted.
    clipboard_before: Option<String>,
    /// Follow the config file while running, so a change made in the app or
    /// another window shows up here. Off when command-line flags overrode
    /// settings for this run: re-reading the file would silently undo them.
    follow_config: bool,
}

impl App {
    pub fn new(mut cfg: Config, quick: bool, setup: bool, meeting: bool) -> App {
        if cfg.randomize {
            surprise(&mut cfg);
            // Saved so the next launch can avoid repeating this one.
            cfg.save();
        }
        cfg.engine = engine::resolve(&cfg);

        // A source-pinning hotkey leaves its choice here before launching us,
        // and it has to be read before the mic opens.
        let pending = crate::daemon::take_pending_source();
        let command_take = pending.as_deref() == Some("command");
        let note_take = pending.as_deref() == Some(hotkeys::NOTE);
        let meeting = meeting || pending.as_deref() == Some(hotkeys::MEETING);
        let source_override = pending.filter(|s| crate::config::SOURCES.contains(&s.as_str()));

        // Claim the instance pidfile for *any* window, however it was started.
        // Only the --hotkey path used to, so a window opened from Wrat.app or
        // from a shell was invisible to the daemon: tapping the hotkey opened a
        // second one instead of talking to this one.
        crate::daemon::mark_instance();

        // During onboarding the mic starts on the mic-check step, not at
        // launch, no permission prompt before the user expects one.
        let (capture, capture_error) = if setup || meeting {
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
        let mut settings = SettingsState::empty();
        settings.refresh(&cfg);
        let accessibility_hint = needs_accessibility();
        let mut app = App::assemble(
            cfg,
            capture,
            capture_error,
            settings,
            source_override,
            command_take,
            accessibility_hint,
            quick,
            setup,
        );
        app.note_take = note_take;
        if meeting {
            app.start_meeting();
        } else {
            app.start_live();
        }
        app
    }

    /// `wrat note`: the take that has just started is a note.
    pub fn take_note(&mut self) {
        self.note_take = true;
    }

    /// The take being recorded is a note.
    pub fn noting(&self) -> bool {
        self.note_take && self.recording()
    }

    /// Show the words of the take that has just started, if that is on.
    fn start_live(&mut self) {
        self.live_text = LiveText::default();
        self.live_seen = 0;
        self.live = self
            .capture
            .as_ref()
            .and_then(|c| Live::start(&self.cfg, c));
    }

    /// Room for the words is kept from the start, so the graph above does not
    /// change size with the first one.
    pub fn shows_live(&self) -> bool {
        self.live.is_some() || !self.live_text.is_empty()
    }

    /// The window's state from parts already in hand: no devices, files or
    /// permissions touched, which is what lets a test build one.
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        cfg: Config,
        capture: Option<Capture>,
        capture_error: Option<String>,
        settings: SettingsState,
        source_override: Option<String>,
        command_take: bool,
        accessibility_hint: bool,
        quick: bool,
        setup: bool,
    ) -> App {
        let rates = capture.as_ref().map(|c| c.rates).unwrap_or([16_000; 2]);
        let engine_missing =
            engine::available(&cfg.engine, cfg.api_key_for(&cfg.engine).as_deref()).err();

        let viz_modes = [
            VizMode::from_name(&cfg.viz),
            VizMode::from_second(&cfg.viz2),
        ];
        App {
            cfg,
            capture,
            capture_error,
            scenes: [Scene::new(rates[0]), Scene::new(rates[1])],
            pane: 0,
            hits: Vec::new(),
            key_input_engine: None,
            key_input: String::new(),
            hotkey_capture: false,
            text_input: None,
            hotkey_slot: 0,
            hotkey_typing: false,
            screen: if setup {
                Screen::Onboard
            } else {
                Screen::Record
            },
            return_to: Screen::Record,
            look_return: Screen::Record,
            viz_modes,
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
            ticks: 0,
            take_started_tick: 0,
            hotkey_mode: false,
            exiting: None,
            help: false,
            levels: [VecDeque::new(), VecDeque::new()],
            live: None,
            live_seen: 0,
            live_text: LiveText::default(),
            staged: None,
            dropdown: None,
            file_queue: VecDeque::new(),
            current_file: None,
            batch: Vec::new(),
            demo: [VecDeque::new(), VecDeque::new()],
            mix: VecDeque::new(),
            look_sel: 0,
            look_both: false,
            look_finish: None,
            last_finish: None,
            polish_ui: PolishUi::default(),
            job_note: Arc::new(Mutex::new(JobNote::default())),
            job_stage: Arc::new(std::sync::atomic::AtomicU8::new(0)),
            raw_transcript: None,
            soft_warning: None,
            press_enter: false,
            clean_marked: false,
            capture_mods: 0,
            accessibility_hint,
            history: Vec::new(),
            history_sel: 0,
            history_query: String::new(),
            history_searching: false,
            history_view: Vec::new(),
            history_index: Index::new(),
            history_return: Screen::Record,
            source_override,
            command_take,
            meeting: Default::default(),
            rewrite: Default::default(),
            history_note: None,
            note_take: false,
            noted: None,
            take_front: None,
            latch: Default::default(),
            selection: None,
            clipboard_before: None,
            quick,
            follow_config: true,
        }
    }

    /// Command-line flags changed settings for this run only.
    pub fn pin_config(&mut self) {
        self.follow_config = false;
    }

    /// Another wrat changed the settings file: adopt it, and re-derive what
    /// this window keeps outside the config.
    fn follow_config_file(&mut self) {
        // Never mid-edit: the settings, look and clean-up screens write as you
        // go, and a text field half typed must not be pulled out from under you.
        if !self.follow_config
            || !self.ticks.is_multiple_of(30)
            || self.key_input_engine.is_some()
            || self.text_input.is_some()
            || self.hotkey_capture
            || self.hotkey_typing
            || self.polish_ui.typing.is_some()
            || self.polish_ui.input.is_some()
        {
            return;
        }
        if self.cfg.refresh() {
            self.viz_modes = [
                VizMode::from_name(&self.cfg.viz),
                VizMode::from_second(&self.cfg.viz2),
            ];
            self.engine_missing = engine::available(
                &self.cfg.engine,
                self.cfg.api_key_for(&self.cfg.engine).as_deref(),
            )
            .err();
            if self.screen == Screen::Settings {
                self.settings.refresh(&self.cfg);
            }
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

    /// The take is locked on hands-free: let-goes mean nothing, the next
    /// press of the hotkey stops it.
    pub fn locked(&self) -> bool {
        self.latch.locked() && self.recording()
    }

    /// The clean key means something: the clean mode is "on a key" and there
    /// is an AI rewrite to clean with.
    pub fn clean_key(&self) -> bool {
        wrat_core::polish::clean_on_key(&self.cfg)
    }

    /// This take will be cleaned up because c marked it.
    pub fn marked(&self) -> bool {
        self.clean_marked && self.clean_key() && self.recording()
    }

    /// Hotkey-launched instances tuck themselves away instead of quitting
    /// after a copy. The pidfile is registered for every window (see
    /// `App::new`), not just this one.
    pub fn enable_hotkey_mode(&mut self) {
        self.hotkey_mode = true;
        // The daemon noted where you were just before it opened this window.
        self.take_front = crate::paste::front_app();
    }

    /// Quit with a randomly-picked exit animation (hotkey/auto flows).
    /// Direct `q` presses stay instant.
    fn begin_exit(&mut self) {
        if self.exiting.is_none() {
            let seed = ui::viz::fresh_seed();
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

    /// Hand the text to the app the take started from, off the UI thread (it
    /// waits for the focus switch). After an edit of the selection, the
    /// clipboard gets back what it held before, once the paste has landed; a
    /// paste that failed leaves the text there to paste by hand.
    fn paste_back(&mut self) {
        let before = self.clipboard_before.take();
        let Some(app) = self.take_front.clone() else {
            return;
        };
        let note = self.job_note.clone();
        let press_enter = std::mem::take(&mut self.press_enter);
        let paste = move || {
            crate::paste::paste_into(&app)?;
            if press_enter {
                crate::paste::press_return()?;
            }
            Ok::<(), String>(())
        };
        std::thread::spawn(move || match paste() {
            Ok(()) => crate::paste::restore_clipboard(before, Duration::from_millis(400)),
            Err(e) => {
                if let Ok(mut n) = note.lock() {
                    n.warning = Some(e);
                }
            }
        });
    }

    /// Edit selection, as the app does it: copy what is selected in the app
    /// in front right now, while it still has the focus, and keep the
    /// clipboard it replaced. When that can't be done (no Accessibility,
    /// nothing selected, not a Mac) the take copies it afterwards instead.
    fn begin_selection_grab(&mut self) {
        self.put_clipboard_back();
        self.selection = None;
        #[cfg(target_os = "macos")]
        if let Ok((selection, before)) = crate::paste::grab_selection() {
            self.selection = Some(selection);
            self.clipboard_before = before;
        }
    }

    /// A take that copied the selection ended without pasting anything: the
    /// clipboard goes back to what it held.
    fn put_clipboard_back(&mut self) {
        if let Some(before) = self.clipboard_before.take() {
            crate::paste::restore_clipboard(Some(before), Duration::ZERO);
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
        self.finishing = Some(self.roll_finish());
    }

    fn roll_finish(&mut self) -> FinishAnim {
        let seed = ui::viz::fresh_seed();
        let fx = ui::viz::FinishFx::from_name(&self.cfg.finish_anim)
            .unwrap_or_else(|| ui::viz::FinishFx::random(seed, self.last_finish));
        self.last_finish = Some(fx);
        FinishAnim {
            started: Instant::now(),
            fx,
            seed,
        }
    }

    /// True when two graphs are on screen: mic and system recorded together
    /// and `desk.split` asks for one graph each. Otherwise they share one.
    pub fn two_panes(&self) -> bool {
        self.cfg.desk.split
            && (self.track_labels().len() == 2 || (self.look_both && self.previewing()))
    }

    /// A take is running (or staged as one).
    pub fn recording(&self) -> bool {
        self.capture.is_some() || self.staged.is_some()
    }

    /// The live tracks' labels.
    pub fn track_labels(&self) -> &[&'static str] {
        match (&self.capture, &self.staged) {
            (Some(c), _) => &c.labels,
            (None, Some(s)) => &s.labels,
            _ => &[],
        }
    }

    /// Name of the input being recorded.
    pub fn input_name(&self) -> Option<&str> {
        match (&self.capture, &self.staged) {
            (Some(c), _) => Some(&c.device_name),
            (None, Some(s)) => Some(&s.device),
            _ => None,
        }
    }

    /// Display label of a graph.
    pub fn pane_label(&self, pane: usize) -> &'static str {
        self.track_labels()
            .get(pane)
            .copied()
            .unwrap_or(if pane == 0 { "mic" } else { "system" })
    }

    /// The look screen (in settings or the intro) is showing.
    pub fn previewing(&self) -> bool {
        self.screen == Screen::Look
            || self
                .onboard
                .as_ref()
                .map(|o| o.step == Step::Look)
                .unwrap_or(false)
    }

    /// Show a new view on one graph.
    fn set_view(&mut self, pane: usize, mode: VizMode) {
        self.viz_modes[pane] = mode;
        if pane == 0 {
            self.cfg.viz = mode.name().to_string();
        } else {
            self.cfg.viz2 = mode.name().to_string();
        }
    }

    /// Surprise mode: every new take gets a new view and colours. wrat stays
    /// resident behind the hotkey, so "every launch" alone would almost never
    /// change anything.
    fn reroll_surprise(&mut self) {
        if self.cfg.randomize {
            surprise(&mut self.cfg);
            self.viz_modes = [
                VizMode::from_name(&self.cfg.viz),
                VizMode::from_second(&self.cfg.viz2),
            ];
            self.cfg.save();
        }
    }

    /// Queue media files (CLI args or drag-and-drop) and start the batch.
    /// The mic capture is released, file mode and mic mode don't mix.
    pub fn queue_files(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.file_queue.extend(paths);
        if self.job_rx.is_none() {
            self.live = None;
            self.live_text = LiveText::default();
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

        // The app's own way with files: long ones are cut up for cloud
        // engines, the dictionary counts, the rewrite runs when it is on.
        let job = wrat_core::take::FileJob::from_cfg(&self.cfg, path);
        let stage = self.job_stage.clone();
        let (tx, rx): (Sender<Result<String, String>>, _) = mpsc::channel();
        std::thread::spawn(move || {
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let result = job.run(&stage, &cancel).map(|done| done.text);
            let _ = tx.send(result);
        });
        self.job_rx = Some(rx);
        self.transcribe_started = Some(Instant::now());
        self.screen = Screen::Transcribing;
    }

    fn on_event(&mut self, event: Event) {
        match event {
            // Windows reports the key going up as well.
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

    /// The Windows console has no paste event: a dropped file's path arrives
    /// as if typed, and `q` or `s` in it would quit or open the settings. So
    /// what comes in at once is looked at as a whole first.
    fn on_console_input(&mut self, first: Event) -> std::io::Result<()> {
        let mut burst = vec![first];
        while burst.len() < 8192 {
            // Once it looks like a paste, allow for a gap in the middle.
            let pasting = burst.len() >= 8 && burst.iter().all(|e| matches!(e, Event::Key(_)));
            let gap = if pasting { 5 } else { 0 };
            if !event::poll(Duration::from_millis(gap))? {
                break;
            }
            burst.push(event::read()?);
        }
        let typed = typed_text(&burst);
        if typed.chars().count() >= 8 && !crate::media::parse_dropped_paths(&typed).is_empty() {
            self.on_event(Event::Paste(typed));
        } else {
            burst.into_iter().for_each(|e| self.on_event(e));
        }
        Ok(())
    }

    pub fn run(&mut self, terminal: &mut DefaultTerminal) -> std::io::Result<Option<String>> {
        let mut last_tick = Instant::now();
        let mut last_draw: Option<Instant> = None;
        let mut dirty = true;
        loop {
            // Drawing is what costs: every changed cell is terminal output the
            // GPU has to render. Physics stay at 30 Hz, drawing follows the
            // chosen rate (full speed during one-shot animations), and input
            // always redraws so it never feels laggy.
            let animating =
                self.finishing.is_some() || self.exiting.is_some() || self.look_finish.is_some();
            let budget = if animating {
                TICK
            } else {
                Duration::from_millis(1000 / self.cfg.look.fps.clamp(10, 60) as u64)
            };
            if dirty || last_draw.map(|t| t.elapsed() >= budget).unwrap_or(true) {
                terminal.draw(|f| ui::draw(f, self))?;
                last_draw = Some(Instant::now());
                dirty = false;
            }

            self.poll_background();

            let timeout = TICK.saturating_sub(last_tick.elapsed());
            if event::poll(timeout)? {
                dirty = true;
                let first = event::read()?;
                if cfg!(windows) {
                    self.on_console_input(first)?;
                } else {
                    self.on_event(first);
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
                self.on_signal(signal);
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
    pub fn palette(&self) -> ui::theme::Palette {
        self.theme().graph
    }

    /// The interface colours.
    pub fn theme(&self) -> ui::theme::Theme {
        ui::theme::resolve(&self.cfg)
    }

    /// Next (or previous) colour theme. The terminal's own setting: the
    /// palette the app draws with is left as it is.
    fn step_theme(&mut self, dir: i32) {
        let choices = &ui::theme::CHOICES;
        let n = choices.len() as i32;
        let i = choices
            .iter()
            .position(|c| *c == ui::theme::chosen(&self.cfg))
            .unwrap_or(0) as i32;
        self.cfg.look.theme = choices[(i + dir).rem_euclid(n) as usize].to_string();
    }

    /// Note each graph's loudness for the level history.
    pub(crate) fn trace_levels(&mut self) {
        for (trace, scene) in self.levels.iter_mut().zip(self.scenes.iter()) {
            if trace.len() >= LEVEL_TRACE {
                trace.pop_front();
            }
            trace.push_back(scene.level);
        }
    }

    fn tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        self.follow_config_file();
        self.poll_hotkey_capture();
        self.tick_meeting();
        self.tick_rewrite();
        let mut live = 0;
        if let Some(cap) = &self.capture {
            live = cap.labels.len();
            if let Some(e) = cap.error() {
                self.capture_error = Some(e);
            }
            let seconds = cap.seconds();
            if self.ticks.is_multiple_of(150) {
                cap.checkpoint();
            }
            // The system side has its own failure modes, none of which raise
            // an error. Say what is going on; each clears itself.
            let notice = match cap.system_state() {
                audio::SystemState::Waiting if self.ticks_since_take() > 45 => Some(SYSTEM_WAITING),
                audio::SystemState::Silent if self.ticks_since_take() > 120 => Some(SYSTEM_SILENT),
                _ => None,
            };
            match notice {
                Some(n)
                    if self.capture_error.is_none() || is_system_notice(&self.capture_error) =>
                {
                    self.capture_error = Some(n.into());
                }
                None if is_system_notice(&self.capture_error) => self.capture_error = None,
                _ => {}
            }
            self.rec_seconds = seconds;
            if let Some(live) = &self.live {
                if live.revision() != self.live_seen {
                    self.live_seen = live.revision();
                    self.live_text = live.text();
                }
            }
            let raw = cap.level();
            if live == 2 && !self.cfg.desk.split {
                // Mic and system audio as one graph: what is heard, together.
                let (a, b) = (&cap.shared.tracks[0], &cap.shared.tracks[1]);
                if let (Ok(x), Ok(y)) = (a.viz.lock(), b.viz.lock()) {
                    mix_tracks(&x, &y, &mut self.mix);
                    self.scenes[0].feed(&self.mix, a.level().max(b.level()));
                }
            } else {
                for (i, scene) in self.scenes.iter_mut().enumerate().take(live) {
                    let track = &cap.shared.tracks[i];
                    if let Ok(viz) = track.viz.lock() {
                        scene.feed(&viz, track.level());
                    }
                }
            }
            if let Some(ob) = &mut self.onboard {
                if ob.step == Step::Mic && raw > 0.15 {
                    ob.mic_ok = true;
                }
            }
        }
        // Previews always move, even with no mic and nothing to hear.
        if self.previewing() {
            let wanted = if self.look_both && self.cfg.desk.split {
                2
            } else {
                1
            };
            for pane in live..wanted {
                let level = demo_voice(&mut self.demo[pane], self.ticks, pane);
                self.scenes[pane].feed(&self.demo[pane], level);
            }
        }
        if live > 0 || self.previewing() {
            self.trace_levels();
        }
        // Let go of a held hotkey and no tap followed: that was the stop.
        if self.latch.due(Instant::now()) && self.screen == Screen::Record && self.recording() {
            self.stop_and_transcribe();
        }
        self.polish_default_model();
        // A paste that failed after the fact reports back through the job note.
        if let Ok(mut n) = self.job_note.lock() {
            if self.job_rx.is_none() && n.warning.is_some() {
                self.soft_warning = n.warning.take();
            }
        }
        if let Some(anim) = &self.look_finish {
            if anim.started.elapsed() >= Duration::from_millis(ui::viz::FINISH_MS) {
                self.look_finish = None;
            }
        }
        #[cfg(target_os = "macos")]
        self.keep_visible();
    }

    /// A hotkey reached us through the daemon: a press (toggle) or a held
    /// one let go (stop).
    fn on_signal(&mut self, signal: crate::daemon::Signal) {
        match signal {
            crate::daemon::Signal::Toggle(source) => {
                if self.meeting_signal(source.as_deref()) {
                    #[cfg(target_os = "macos")]
                    self.raise_window();
                    return;
                }
                let recording = self.screen == Screen::Record && self.recording();
                // The tap right after letting go of a held hotkey locks
                // the take on: it keeps recording, nothing else changes.
                if recording && self.latch.press(Instant::now()) {
                    return;
                }
                let command = source.as_deref() == Some("command");
                // Edit selection copies the selection while the app it
                // is in still has the focus: before this window is
                // raised over it.
                if command && !recording && self.screen != Screen::Transcribing {
                    self.begin_selection_grab();
                }
                // A source-pinning hotkey wins over the setting for as
                // long as you keep using it; a plain tap clears it.
                self.command_take = command;
                if !recording && self.screen != Screen::Transcribing {
                    self.note_take = source.as_deref() == Some(hotkeys::NOTE);
                }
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
                    _ => {
                        self.restart_recording();
                        self.take_front = crate::paste::front_app();
                    }
                }
            }
            // Push-to-talk released: only ever ends a take, never
            // starts one, so a stray release can't open the mic.
            // With the hands-free lock on, the stop waits a moment for
            // the tap that locks the take (see `tick`).
            crate::daemon::Signal::Stop => {
                if self.screen == Screen::Record
                    && self.recording()
                    && self.latch.release(self.cfg.double_tap_lock, Instant::now())
                {
                    self.stop_and_transcribe();
                }
            }
        }
    }

    fn ticks_since_take(&self) -> u32 {
        self.ticks.wrapping_sub(self.take_started_tick)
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
                        self.raw_transcript = None; // that of a take before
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
                            self.put_clipboard_back();
                            self.transcript = None;
                            // A silent desktop recording is nearly always the
                            // macOS system-audio permission rather than actual
                            // silence: Apple's tap yields zeroes when it isn't
                            // granted, with no error anywhere.
                            let said = self.job_note.lock().ok().and_then(|mut n| n.raw.take());
                            self.error = Some(if let Some(said) = said {
                                self.keep_scratched(&said);
                                format!("nothing left of: {said}")
                            } else if self.source_name() != "mic" && cfg!(target_os = "macos") {
                                "nothing was captured. Allow Wrat Audio under System Settings > \
                                 Privacy & Security > System Audio Recording, then record again"
                                    .to_string()
                            } else {
                                "no speech detected".to_string()
                            });
                        }
                        Ok(text) => {
                            self.error = None;
                            if let Ok(mut n) = self.job_note.lock() {
                                self.raw_transcript = n.raw.take();
                                self.soft_warning = n.warning.take();
                                self.press_enter = n.press_enter;
                            }
                            let note = std::mem::take(&mut self.note_take);
                            match note.then(|| wrat_core::notes::append(&self.cfg, &text)) {
                                Some(Ok(path)) => self.noted = Some(path),
                                // The words still have to end up somewhere.
                                Some(Err(e)) => {
                                    self.error = Some(match clipboard::copy(&text) {
                                        Ok(()) => format!("{e}. The note is on the clipboard."),
                                        Err(_) => format!("{e}. The note is in the history."),
                                    });
                                }
                                None => {}
                            }
                            match if note { Ok(()) } else { clipboard::copy(&text) } {
                                Ok(()) if note => {}
                                Ok(()) => {
                                    self.copied_at = Some(Instant::now());
                                    if self.cfg.auto_paste || self.command_take {
                                        self.paste_back();
                                    }
                                }
                                Err(e) => self.error = Some(e),
                            }
                            self.command_take = false;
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
                            self.put_clipboard_back();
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
                Ok(()) => {
                    // You asked for it, so it is the one in use now. It used to
                    // sit there downloaded until a second Enter picked it.
                    self.cfg
                        .models
                        .insert(dl.engine.clone(), dl.model_id.clone());
                    self.cfg.save();
                    format!("✓ {} downloaded and selected", short_id(&dl.model_id))
                }
                Err(e) if e == library::CANCELLED => format!(
                    "download of {} cancelled, nothing was kept",
                    short_id(&dl.model_id)
                ),
                Err(e) => format!("✗ download failed: {e}"),
            };
            self.settings.status = status.clone();
            if let Some(ob) = &mut self.onboard {
                ob.status = status;
            }
            self.settings.refresh_models(&self.cfg);
        }

        // Finished install / warm-up job (onboarding)?
        let job_result = self
            .onboard
            .as_ref()
            .and_then(|ob| ob.install.as_ref())
            .and_then(|job| job.finished());
        if let Some(result) = job_result {
            self.settings.refresh(&self.cfg);
            self.engine_missing = engine::available(
                &self.cfg.engine,
                self.cfg.api_key_for(&self.cfg.engine).as_deref(),
            )
            .err();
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
        // The key overlay: `?` opens it wherever no text is being typed, any
        // key closes it.
        if self.help {
            self.help = false;
            return;
        }
        if key.code == KeyCode::Char('?') && !self.typing() {
            self.help = true;
            return;
        }
        match self.screen {
            Screen::Record => self.key_record(key.code),
            Screen::Transcribing => self.key_transcribing(key.code),
            Screen::Result => self.key_result(key.code),
            Screen::Settings => self.key_settings(key),
            Screen::Tucked => self.key_tucked(key.code),
            Screen::History => self.key_history(key.code),
            Screen::Onboard => self.key_onboard(key),
            Screen::Look => {
                if !self.key_look(key.code) {
                    self.look_finish = None;
                    self.look_both = false;
                    self.screen = self.look_return;
                }
            }
            Screen::Polish => self.key_polish(key.code),
            Screen::Meeting => self.key_meeting(key.code),
        }
    }

    /// Some field is taking text, so plain keys are characters, not commands.
    pub fn typing(&self) -> bool {
        self.key_input_engine.is_some()
            || self.text_input.is_some()
            || self.hotkey_capture
            || self.hotkey_typing
            || self.polish_ui.typing.is_some()
            || self.polish_ui.input.is_some()
            || self.rewrite.typing.is_some()
            || (self.screen == Screen::History && self.history_searching)
            || self.screen == Screen::Onboard
    }

    /// The tab a screen belongs to: record, history, settings, look.
    pub fn tab(&self) -> usize {
        match self.screen {
            Screen::History => 1,
            Screen::Settings | Screen::Polish => 2,
            Screen::Look => 3,
            _ => 0,
        }
    }

    /// A click on a tab of the top bar.
    fn goto_tab(&mut self, tab: usize) {
        if tab == self.tab()
            || matches!(
                self.screen,
                Screen::Onboard | Screen::Transcribing | Screen::Meeting
            )
        {
            return;
        }
        // Where a tab goes back to: the screen of the take, never another tab.
        let home = match self.screen {
            Screen::History => self.history_return,
            Screen::Settings | Screen::Polish => self.return_to,
            Screen::Look => self.look_return,
            here => here,
        };
        if self.screen == Screen::Settings
            || self.screen == Screen::Polish
            || self.screen == Screen::Look
        {
            self.cfg.save();
        }
        self.look_both = false;
        self.look_finish = None;
        self.history_searching = false;
        match tab {
            1 => self.open_history(home),
            2 => self.open_settings(home),
            3 => self.open_look(home),
            _ => self.screen = home,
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
                        0 => crate::config::SOURCES
                            .iter()
                            .map(|s| s.to_string())
                            .collect(),
                        1 => crate::config::LANGS.iter().map(|s| s.to_string()).collect(),
                        4 => VizMode::ALL.iter().map(|m| m.name().to_string()).collect(),
                        5 => ui::theme::CHOICES
                            .iter()
                            .map(|t| ui::theme::label(t).to_string())
                            .collect(),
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
                            ob.sel = row;
                        }
                    }
                    Some(Hit::HistoryRow(row)) => self.history_sel = row,
                    Some(Hit::ListRow(row)) if self.polish_ui.list_focus => {
                        if let Some(kind) = self.polish_list() {
                            self.polish_ui.list_sel[kind.index()] = row;
                        }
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
                Some(Hit::Key(code)) => {
                    self.on_key(crossterm::event::KeyEvent::new(code, KeyModifiers::empty()))
                }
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
                Some(Hit::Tab(tab)) => self.goto_tab(tab),
                Some(Hit::Viz(pane)) => {
                    self.pane = pane;
                    self.key_record(KeyCode::Char('v'));
                }
                Some(Hit::LookRow(row)) => {
                    self.look_sel = row;
                    self.look_adjust(1);
                }
                Some(Hit::PolishRow(row)) => {
                    self.polish_ui.sel = row;
                    self.polish_ui.list_focus = false;
                    self.polish_apply();
                }
                Some(Hit::ListRow(row)) => {
                    if let Some(kind) = self.polish_list() {
                        self.polish_ui.list_sel[kind.index()] = row;
                        self.polish_ui.list_focus = true;
                    }
                }
                None => {}
            },
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let down = m.kind == MouseEventKind::ScrollDown;
                match self.screen {
                    Screen::Record => {
                        // Wheel over the record screen surfs the themes.
                        self.step_theme(if down { 1 } else { -1 });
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
                let pane = if self.two_panes() { self.pane } else { 0 };
                self.set_view(pane, self.viz_modes[pane].next());
                self.cfg.save();
            }
            // Two graphs: tab picks which one `v` changes.
            KeyCode::Tab if self.two_panes() => self.pane = 1 - self.pane,
            KeyCode::Char('l') => self.open_look(Screen::Record),
            KeyCode::Char('g') => crate::paste::open_audio_permission(),
            KeyCode::Char('t') => {
                self.step_theme(1);
                self.cfg.save();
            }
            KeyCode::Char('s') => self.open_settings(Screen::Record),
            KeyCode::Char('h') => self.open_history(Screen::Record),
            KeyCode::Char('r') if self.capture.is_none() => self.restart_recording(),
            // With the clean mode "on a key", c marks this take to be cleaned
            // up and pressed again unmarks it; an unmarked take is pasted as
            // it was said.
            KeyCode::Char('c') if self.recording() && self.clean_key() => {
                self.clean_marked = !self.clean_marked
            }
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
            // Swap between the cleaned-up text and exactly what was said.
            KeyCode::Char('u') => {
                if let Some(raw) = self.raw_transcript.take() {
                    self.raw_transcript = self.transcript.take();
                    if clipboard::copy(&raw).is_ok() {
                        self.copied_at = Some(Instant::now());
                    }
                    self.transcript = Some(raw);
                    self.finish_at = None;
                }
            }
            _ => {}
        }
    }

    /// A take that took all of itself back still goes to the history, as it
    /// was said and with its recording: "scratch that" can be misheard.
    fn keep_scratched(&mut self, said: &str) {
        self.raw_transcript = None; // that of a take before
        let audio = self.kept_recording();
        self.record_history(said, audio.map(|p| p.to_string_lossy().to_string()));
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
            raw: self.raw_transcript.clone().filter(|raw| raw != text),
            before: None,
        };
        history::append(&entry);
        self.history.insert(0, entry);
    }

    fn open_history(&mut self, from: Screen) {
        self.finish_at = None;
        self.finishing = None;
        self.set_history(history::load());
        self.history_return = from;
        self.screen = Screen::History;
    }

    /// Take a new history (newest first) and search it again.
    pub(crate) fn set_history(&mut self, entries: Vec<history::Entry>) {
        self.history = entries;
        self.history_index = Index::build(self.history.iter().rev().cloned().collect());
        self.history_sel = 0;
        self.run_history_search();
    }

    /// Filter the history by what is typed, best match first.
    pub(crate) fn run_history_search(&mut self) {
        let n = self.history.len();
        let hits = self
            .history_index
            .search(&Query::parse(&self.history_query), &Filter::default());
        self.history_view = hits
            .ids
            .iter()
            .filter_map(|&id| n.checked_sub(id as usize + 1))
            .collect();
        self.history_sel = self
            .history_sel
            .min(self.history_view.len().saturating_sub(1));
    }

    /// The history entry under the cursor.
    pub fn history_selected(&self) -> Option<(usize, &history::Entry)> {
        let i = *self.history_view.get(self.history_sel)?;
        Some((i, self.history.get(i)?))
    }

    fn key_history(&mut self, code: KeyCode) {
        if self.key_rewrite(code) {
            return;
        }
        self.history_note = None;
        // Typing into the search: every character narrows the list as you go.
        if self.history_searching {
            match code {
                KeyCode::Esc => {
                    self.history_searching = false;
                    self.history_query.clear();
                    self.run_history_search();
                }
                KeyCode::Enter | KeyCode::Down | KeyCode::Tab => self.history_searching = false,
                KeyCode::Backspace => {
                    self.history_query.pop();
                    self.history_sel = 0;
                    self.run_history_search();
                }
                KeyCode::Char(c) => {
                    self.history_query.push(c);
                    self.history_sel = 0;
                    self.run_history_search();
                }
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Char('/') => self.history_searching = true,
            KeyCode::Char('r') => self.open_rewrite(),
            KeyCode::Char('u') => self.undo_rewrite(),
            KeyCode::Esc if !self.history_query.is_empty() => {
                self.history_query.clear();
                self.run_history_search();
            }
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Char('q') => {
                self.screen = self.history_return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.history_sel = self.history_sel.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.history_view.is_empty() {
                    self.history_sel = (self.history_sel + 1).min(self.history_view.len() - 1);
                }
            }
            KeyCode::Enter | KeyCode::Char('c') => {
                if let Some((_, entry)) = self.history_selected() {
                    if clipboard::copy(&entry.text).is_ok() {
                        self.copied_at = Some(Instant::now());
                        self.settings.status = "copied to clipboard".into();
                    }
                }
            }
            KeyCode::Char('o') => {
                // Reveal this entry's kept audio, or the recordings folder.
                let target = self
                    .history_selected()
                    .and_then(|(_, e)| e.audio.clone())
                    .filter(|p| std::path::Path::new(p).exists())
                    .map(PathBuf::from)
                    .unwrap_or_else(history::recordings_dir);
                let _ = std::fs::create_dir_all(history::recordings_dir());
                history::reveal(&target);
            }
            KeyCode::Char('d') => {
                if let Some(log) = history::file_path() {
                    self.delete_history_entry(&log);
                }
            }
            _ => {}
        }
    }

    /// Take the selected entry out of the log, which may have more in it by
    /// now than this window has read.
    fn delete_history_entry(&mut self, log: &std::path::Path) {
        let Some((_, entry)) = self.history_selected() else {
            return;
        };
        let sel = self.history_sel;
        history::remove_from(log, entry);
        self.set_history(history::load_from(log));
        self.history_sel = sel.min(self.history_view.len().saturating_sub(1));
    }

    /// Bring this window to the front. Two steps, because either alone is
    /// not enough: `open -a Terminal` makes Terminal the active app (works
    /// from anywhere, no permission), and AXRaise lifts *this* window above
    /// Terminal's other windows.
    #[cfg(target_os = "macos")]
    fn raise_window(&self) {
        // Only a window the hotkey opened is ours to move around. Run by hand
        // in some other terminal, tmux or an editor pane, there is no "our
        // window" to raise, and the old code raised Terminal's front window
        // (whatever it was) from wherever wrat happened to be running.
        if !self.hotkey_mode {
            return;
        }
        let terminal = crate::onboard::terminal_app();
        let _ = wrat_core::child::spawn_detached(
            std::process::Command::new("open")
                .args(["-a", terminal])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        );
        // AXRaise of "window 1" is only right for Terminal, where wrat owns
        // its window; elsewhere it would raise some other window of that app.
        if terminal != "Terminal" {
            return;
        }
        let _ = wrat_core::child::spawn_detached(
            std::process::Command::new("osascript")
                .arg("-e")
                .arg(
                    "tell application \"System Events\" to tell process \"Terminal\" \
                     to perform action \"AXRaise\" of window 1",
                )
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        );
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
        // AXRaise of Terminal's "window 1" only means anything when wrat is in
        // a Terminal.app window the hotkey opened. Everywhere else this spawned
        // an osascript every two seconds for the whole recording to poke a
        // window that wasn't ours.
        if !self.hotkey_mode || std::env::var("TERM_PROGRAM").as_deref() != Ok("Apple_Terminal") {
            return;
        }
        if !self.ticks.is_multiple_of(60) {
            return;
        }
        let _ = wrat_core::child::spawn_detached(
            std::process::Command::new("osascript")
                .arg("-e")
                .arg(
                    "tell application \"System Events\" to tell process \"Terminal\" \
                     to perform action \"AXRaise\" of window 1",
                )
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        );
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

        // A path being typed.
        if let Some(what) = self.text_input {
            match code {
                KeyCode::Esc => {
                    self.key_input.clear();
                    self.text_input = None;
                }
                KeyCode::Backspace => {
                    self.key_input.pop();
                }
                KeyCode::Enter => {
                    let text = std::mem::take(&mut self.key_input).trim().to_string();
                    self.text_input = None;
                    match what {
                        // Emptied: back to where it was from the start.
                        TextFor::NotesFile if text.is_empty() => {
                            self.cfg.notes = Default::default()
                        }
                        TextFor::NotesFile => self.cfg.notes.path = text,
                        TextFor::MeetingsFolder if text.is_empty() => {
                            self.cfg.meetings.dir = wrat_core::config::Meetings::default().dir
                        }
                        TextFor::MeetingsFolder => self.cfg.meetings.dir = text,
                    }
                    self.cfg.save();
                    self.settings.status = match what {
                        TextFor::NotesFile => format!(
                            "notes go to {}",
                            wrat_core::notes::path(&self.cfg).display()
                        ),
                        TextFor::MeetingsFolder => {
                            format!("meetings go to {}", self.cfg.meetings.dir)
                        }
                    };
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

        // A delete waits for a second `x`; any other key calls it off.
        if code != KeyCode::Char('x') && self.settings.confirm_delete.take().is_some() {
            self.settings.status.clear();
            if code == KeyCode::Esc {
                return;
            }
        }
        if self.settings.panel == 1 {
            let sel = self.settings.model_idx;
            match code {
                KeyCode::Char('d') => return self.download_selected(sel),
                KeyCode::Char('x') => return self.delete_selected(sel),
                KeyCode::Char('c') => return self.cancel_download(),
                _ => {}
            }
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

    /// While capturing a hotkey, also watch the keyboard directly. Terminals
    /// can't report modifier-only combos like ctrl+shift (or anything with cmd),
    /// the OS can: press them together, let go, and that's the hotkey.
    fn poll_hotkey_capture(&mut self) {
        const DIRTY: u64 = 1 << 63;
        let intro = self
            .onboard
            .as_ref()
            .is_some_and(|ob| ob.step == Step::Hotkey && ob.hotkey_phase == HotkeyPhase::Capture);
        if !self.hotkey_capture && !intro {
            self.capture_mods = 0;
            return;
        }
        let Some(now) = crate::daemon::held_modifiers() else {
            return;
        };
        if now != 0 {
            self.capture_mods |= now;
            // A real key in the mix means a normal shortcut: the terminal may
            // have swallowed it (cmd+k), but it isn't a modifier-only combo.
            if crate::daemon::other_key_held() {
                self.capture_mods |= DIRTY;
            }
            return;
        }
        let seen = std::mem::take(&mut self.capture_mods);
        if seen & DIRTY != 0 || seen.count_ones() < 2 {
            return;
        }
        let combo = crate::daemon::combo_from_mask(seen);
        if intro {
            if let Some(ob) = &mut self.onboard {
                ob.status = format!("captured {}", combo.human());
                ob.targets = onboard::detect_targets(&combo);
                ob.combo = Some(combo);
                ob.sel = 0;
                ob.hotkey_phase = HotkeyPhase::Target;
            }
        } else {
            self.hotkey_capture = false;
            self.set_hotkey(combo);
        }
    }

    /// Name of the hotkey slot being edited, for status lines.
    fn hotkey_slot_label(&self) -> &'static str {
        match self.hotkey_slot {
            1 => "system-audio hotkey",
            2 => "mic+system hotkey",
            3 => "voice-command hotkey",
            4 => "note hotkey",
            5 => "paste-last hotkey",
            6 => "meeting hotkey",
            _ => "hotkey",
        }
    }

    /// The setting the selected slot edits.
    fn hotkey_field(&mut self) -> &mut Option<String> {
        match self.hotkey_slot {
            1 => &mut self.cfg.hotkey_desktop,
            2 => &mut self.cfg.hotkey_both,
            3 => &mut self.cfg.hotkey_command,
            4 => &mut self.cfg.hotkey_note,
            5 => &mut self.cfg.hotkey_paste_last,
            6 => &mut self.cfg.hotkey_meeting,
            _ => &mut self.cfg.hotkey,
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
            &mut self.cfg.hotkey_command,
            &mut self.cfg.hotkey_note,
            &mut self.cfg.hotkey_paste_last,
            &mut self.cfg.hotkey_meeting,
            // The app's own shortcuts, set over there.
            &mut self.cfg.hotkey_search,
            &mut self.cfg.hotkey_sheet,
        ] {
            if slot.as_deref() == Some(text.as_str()) {
                *slot = None;
            }
        }
        *self.hotkey_field() = Some(text);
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
        if self.hotkey_slot == 0 {
            self.settings.status = "the main hotkey can be changed but not removed".into();
            return;
        }
        *self.hotkey_field() = None;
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
                self.set_view(0, VizMode::from_name(value));
            }
            5 => {
                let name = ui::theme::CHOICES
                    .iter()
                    .find(|c| ui::theme::label(c) == value)
                    .unwrap_or(&"terminal");
                self.cfg.look.theme = name.to_string();
            }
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
                    ModelStatus::NeedsDownload { .. } => self.start_download(model.id.clone()),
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
                            s => match audio::system_label(self.cfg.desktop_device.as_deref()) {
                                Ok(label) => format!("{s}: {label}"),
                                Err(why) => format!("{s}: {why}"),
                            },
                        };
                        self.restart_capture_in_place();
                    }
                    1 => self.cfg.cycle_language(),
                    2 => self.cfg.quit_after_copy = !self.cfg.quit_after_copy,
                    3 => self.cfg.keep_recordings = !self.cfg.keep_recordings,
                    4 => {
                        self.set_view(0, self.viz_modes[0].next());
                    }
                    5 => self.step_theme(1),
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
                    12 => {
                        self.cfg.double_tap_lock = !self.cfg.double_tap_lock;
                        self.settings.status = match (self.cfg.double_tap_lock, self.cfg.push_to_talk()) {
                            (true, true) => "hands-free lock: holding the hotkey, let go and tap it again at once to keep recording".into(),
                            (true, false) => "hands-free lock is on, and works once push to talk is on".into(),
                            (false, _) => "hands-free lock off: letting go of the hotkey stops".into(),
                        };
                    }
                    14 => {
                        self.cfg.auto_paste = !self.cfg.auto_paste;
                        self.settings.status = if self.cfg.auto_paste {
                            crate::paste::setup_hint().to_string()
                        } else {
                            "transcripts wait in the clipboard".to_string()
                        };
                    }
                    15 => {
                        self.open_look(Screen::Settings);
                        return;
                    }
                    16 => {
                        self.open_polish();
                        return;
                    }
                    17 => {
                        self.cfg.desk.split = !self.cfg.desk.split;
                        self.pane = 0;
                        self.settings.status = if self.cfg.desk.split {
                            "mic + desktop: two graphs, one per source".into()
                        } else {
                            "mic + desktop: one graph of both".into()
                        };
                    }
                    18 => {
                        self.cfg.live_words = !self.cfg.live_words;
                        self.start_live();
                        self.settings.status = match wrat_core::live::available(&self.cfg) {
                            _ if !self.cfg.live_words => "live words off".into(),
                            Ok(()) => "live words: shown under the graph while you talk".into(),
                            Err(why) => why,
                        };
                    }
                    19 => {
                        self.cfg.commands.on = !self.cfg.commands.on;
                        self.settings.status = if self.cfg.commands.on {
                            "\"new line\", \"new paragraph\" and \"scratch that\" do what they say"
                        } else {
                            "commands are written out like any other words"
                        }
                        .into();
                    }
                    20 => {
                        self.cfg.commands.send = !self.cfg.commands.send;
                        self.settings.status = match self.cfg.commands {
                            c if !c.send => "\"send it\" is written out like any other words",
                            c if !c.on => "works once voice edits are on",
                            _ if !self.cfg.auto_paste => "works once auto paste is on",
                            _ => "ending with \"send it\" or \"press enter\" presses Return after the paste",
                        }
                        .into();
                    }
                    22 => {
                        self.key_input = self.cfg.notes.path.clone();
                        self.text_input = Some(TextFor::NotesFile);
                        return; // saved when it is entered
                    }
                    25 => {
                        self.key_input = self.cfg.meetings.dir.clone();
                        self.text_input = Some(TextFor::MeetingsFolder);
                        return;
                    }
                    26 => {
                        let to = wrat_core::polish::sends_to(
                            &self.cfg.polish.backend,
                            &self.cfg.polish.base_url,
                        );
                        let next = match self.cfg.meetings.summary {
                            Summary::Local => Summary::Always,
                            Summary::Always => Summary::Off,
                            Summary::Off => Summary::Local,
                        };
                        self.cfg.meetings.summary = next;
                        self.settings.status = match (next, to) {
                            (Summary::Off, _) => "meetings are only transcribed".into(),
                            _ if self.cfg.polish.backend.is_empty() => {
                                "needs an AI backend, pick one in clean-up".into()
                            }
                            (Summary::Local, Some(to)) => {
                                format!("not with {to}, only with a backend on this computer")
                            }
                            (Summary::Always, Some(to)) => {
                                format!("the transcript of every meeting goes to {to}")
                            }
                            (_, None) => "what was decided, who does what, what is open".into(),
                        };
                    }
                    // 8 main, 9 system audio, 10 mic+system, 13 voice command,
                    // 21 note, 23 paste last, 24 meeting
                    slot => {
                        self.hotkey_slot = match slot {
                            13 => 3,
                            21 => 4,
                            23 => 5,
                            24 => 6,
                            slot => slot.saturating_sub(8),
                        };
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
                                ob.install = Some(onboard::spawn_install(label, bin, args));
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
                KeyCode::Char('c') => {
                    self.cancel_download();
                    let status = self.settings.status.clone();
                    if let Some(ob) = &mut self.onboard {
                        ob.status = status;
                    }
                }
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
                        ModelStatus::NeedsDownload { .. } => self.start_download(model.id),
                        ModelStatus::AutoDownload => {
                            let ob = self.onboard.as_mut().unwrap();
                            ob.status.clear();
                            ob.install =
                                Some(onboard::spawn_warm(self.cfg.engine.clone(), model.id));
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
                    ob.step = Step::Look;
                    ob.sel = 0;
                    ob.status.clear();
                    self.look_sel = 0;
                }
                _ => {}
            },
            Step::Look => {
                if !self.key_look(key.code) {
                    self.look_both = false;
                    self.look_finish = None;
                    let ob = self.onboard.as_mut().unwrap();
                    if key.code == KeyCode::Esc {
                        ob.step = Step::Mic;
                    } else {
                        ob.step = Step::Hotkey;
                        ob.hotkey_phase = HotkeyPhase::Capture;
                    }
                    ob.sel = 0;
                }
            }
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
                            "that had no ctrl/alt in it, plain keys make bad global hotkeys".into();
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
                        ob.hotkey_done = Some(format!("snippet copied, {}", target.reload_hint));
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
                self.scenes[0].reset(cap.rates[0]);
                self.scenes[1].reset(cap.rates[1]);
                self.capture = Some(cap);
                self.take_started_tick = self.ticks;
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
        self.engine_missing = engine::available(
            &self.cfg.engine,
            self.cfg.api_key_for(&self.cfg.engine).as_deref(),
        )
        .err();
        self.restart_recording();
    }

    /// Fetch a model of the current engine from the library: pinned,
    /// checksummed, with progress; `c` cancels it.
    fn start_download(&mut self, model_id: String) {
        if self.download.is_some() {
            self.settings.status = "a download is already running, c cancels it".into();
            return;
        }
        match library::download(&self.cfg.engine, &model_id) {
            Ok(dl) => {
                self.settings.status = format!("downloading {}", short_id(&model_id));
                self.download = Some(dl);
            }
            Err(e) => self.settings.status = format!("✗ {e}"),
        }
        if let Some(ob) = &mut self.onboard {
            ob.status.clear();
        }
    }

    /// Stop the download in flight; it finishes as cancelled and leaves
    /// nothing behind.
    pub(crate) fn cancel_download(&mut self) {
        match &self.download {
            Some(dl) => {
                dl.cancel();
                self.settings.status = format!("cancelling {}", short_id(&dl.model_id));
            }
            None => self.settings.status = "no download is running".into(),
        }
    }

    /// `d` in the model panel: fetch the selected model.
    pub(crate) fn download_selected(&mut self, sel: usize) {
        let Some(m) = self.settings.library.get(sel) else {
            self.settings.status = "cloud models need no download".into();
            return;
        };
        match m.state {
            library::State::Missing => self.start_download(m.id.clone()),
            library::State::Ready { .. } => {
                self.settings.status = format!("{} is already here", m.label)
            }
            library::State::ByTool => {
                self.settings.status = format!(
                    "{} is fetched by {} the first time it runs",
                    m.label,
                    engine::label(m.engine)
                )
            }
        }
    }

    /// `x` in the model panel: the first press asks, the second deletes.
    pub(crate) fn delete_selected(&mut self, sel: usize) {
        let Some(m) = self.settings.library.get(sel).cloned() else {
            return;
        };
        match m.state {
            library::State::Ready {
                removable: true,
                on_disk,
            } => {
                if self.settings.confirm_delete.as_deref() != Some(m.id.as_str()) {
                    self.settings.confirm_delete = Some(m.id.clone());
                    self.settings.status = format!(
                        "x again deletes {} ({}), any other key keeps it",
                        m.label,
                        library::size(on_disk)
                    );
                    return;
                }
                self.settings.status = match library::delete(m.engine, &m.id) {
                    Ok(()) if m.id == self.cfg.model_for(&self.cfg.engine) => {
                        format!(
                            "{} deleted; it was in use, pick or download another",
                            m.label
                        )
                    }
                    Ok(()) => format!("{} deleted, {} freed", m.label, library::size(on_disk)),
                    Err(e) => format!("✗ {e}"),
                };
                self.settings.refresh_models(&self.cfg);
                self.settings.model_idx = sel.min(self.settings.models.len().saturating_sub(1));
            }
            library::State::Ready {
                removable: false, ..
            } => {
                self.settings.status = format!(
                    "{} lives in the Hugging Face cache, wrat leaves it alone",
                    m.label
                )
            }
            _ => self.settings.status = format!("{} is not on disk", m.label),
        }
    }

    fn restart_recording(&mut self) {
        self.latch.reset();
        self.clean_marked = false;
        // Coming back from a finished take: a new one, a new surprise.
        if self.capture.is_none() {
            self.reroll_surprise();
        }
        #[cfg(target_os = "macos")]
        self.raise_window();
        // A take started here, by hand, has no app to go back to; the hotkey
        // path sets it again right after this.
        self.take_front = None;
        self.finish_at = None;
        self.finishing = None;
        self.capture = None;
        self.transcript = None;
        self.error = None;
        self.current_file = None;
        self.archive_path = None;
        self.noted = None;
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
                self.scenes[0].reset(cap.rates[0]);
                self.scenes[1].reset(cap.rates[1]);
                self.capture = Some(cap);
                self.take_started_tick = self.ticks;
                self.capture_error = self.capture.as_ref().and_then(|c| c.warning.clone());
            }
            Err(e) => self.capture_error = Some(e),
        }
        self.start_live();
        self.screen = Screen::Record;
    }

    /// The job for a take recorded to `wav`: cleaned up as the clean mode
    /// says, and with "on a key" only if c marked it.
    fn take_job(&mut self, wav: PathBuf) -> wrat_core::take::TakeJob {
        let front = self.take_front.clone();
        let mut job = wrat_core::take::TakeJob::from_cfg(&self.cfg, wav, front, self.command_take);
        if std::mem::take(&mut self.clean_marked) {
            job.clean = wrat_core::polish::cleans(&self.cfg, true);
        }
        if self.command_take {
            job.selection = self.selection.take();
        }
        job
    }

    fn stop_and_transcribe(&mut self) {
        self.latch.reset();
        self.live = None;
        let Some(capture) = self.capture.take() else {
            return;
        };
        // The recording already exists on disk, the capture streamed it there
        // as it arrived, so there is nothing to encode here and no length cap.
        let (wav, seconds) = match capture.finish() {
            Ok(pair) => pair,
            Err(e) => {
                self.put_clipboard_back();
                self.error = Some(e);
                self.screen = Screen::Result;
                return;
            }
        };
        if seconds < MIN_RECORDING_SECS {
            self.put_clipboard_back();
            let _ = std::fs::remove_file(&wav);
            self.error = Some("recording too short, nothing to transcribe".into());
            self.screen = Screen::Result;
            return;
        }
        self.rec_seconds = seconds;

        // The whole pipeline (archive, transcribe, clean up) lives in the core,
        // shared with the native app.
        let job = self.take_job(wav.clone());
        self.wav_path = Some(wav);
        self.archive_path = job.archive.clone();
        let note = self.job_note.clone();
        let stage = self.job_stage.clone();
        if let Ok(mut n) = note.lock() {
            *n = JobNote::default();
        }
        let (tx, rx): (Sender<Result<String, String>>, _) = mpsc::channel();
        std::thread::spawn(move || {
            let result = job.run(&stage).map(|done| {
                if let Ok(mut n) = note.lock() {
                    n.warning = done.warning;
                    n.raw = done.raw;
                    n.press_enter = done.press_enter;
                }
                done.text
            });
            let _ = tx.send(result);
        });
        self.job_rx = Some(rx);
        self.transcribe_started = Some(Instant::now());
        self.screen = Screen::Transcribing;
    }

    fn cleanup(&mut self) {
        crate::daemon::clear_instance();
        self.live = None;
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
    let Some(marker) = wrat_core::folders::data_dir()
        .map(|d| d.join("wrat").join("window-bounds.needs-accessibility"))
        .filter(|p| p.exists())
    else {
        return false;
    };
    let fresh = std::fs::metadata(&marker)
        .and_then(|m| m.modified())
        .map(|t| {
            t.elapsed()
                .map(|age| age < Duration::from_secs(3600))
                .unwrap_or(true)
        })
        .unwrap_or(false);
    if !fresh || accessibility_granted() {
        let _ = std::fs::remove_file(&marker);
        return false;
    }
    true
}

/// Reads the current state only, never prompts (true off macOS, where there
/// is no such permission).
fn accessibility_granted() -> bool {
    wrat_core::access::accessibility()
}

use wrat_core::take::new_recording_path;

/// "small" for "small", "whisper-large-v3-turbo" for "mlx-community/whisper-large-v3-turbo".
pub(crate) fn short_id(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn a_path_typed_by_a_windows_console_reads_as_text() {
        use crossterm::event::{KeyEvent, KeyEventState};
        let key = |code, kind| {
            Event::Key(KeyEvent {
                code,
                modifiers: KeyModifiers::NONE,
                kind,
                state: KeyEventState::NONE,
            })
        };
        // Each character comes as a press and a release.
        let events: Vec<Event> = r"C:\q s.mp3"
            .chars()
            .map(KeyCode::Char)
            .chain([KeyCode::Enter, KeyCode::Up])
            .flat_map(|c| [key(c, KeyEventKind::Press), key(c, KeyEventKind::Release)])
            .collect();
        assert_eq!(typed_text(&events), "C:\\q s.mp3\n");
    }

    /// The look screen's preview with mic + system: what a take of both draws.
    fn preview_both(split: bool) -> String {
        let mut cfg = Config::default();
        cfg.desk.split = split;
        cfg.look.split = "side".into();
        let mut app = App::assemble(
            cfg,
            None,
            None,
            SettingsState::empty(),
            None,
            false,
            false,
            false,
            false,
        );
        app.screen = Screen::Look;
        app.look_both = true;
        let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
        term.draw(|f| ui::draw_record_in(f, f.area(), &app, None))
            .unwrap();
        term.backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    #[test]
    fn both_sources_draw_one_graph_unless_split() {
        let one = preview_both(false);
        assert!(!one.contains("system ·"), "split off drew two graphs");
        let two = preview_both(true);
        assert!(
            two.contains("mic ·") && two.contains("system ·"),
            "split on did not draw two graphs"
        );
    }

    fn render(app: &mut App, w: u16, h: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    /// Every screen at the smallest supported size and a big one: nothing
    /// panics, every panel title and the tabs are whole, the key bar is there.
    #[test]
    fn screens_fit_small_and_large_windows() {
        use demo::*;
        type Make = Box<dyn Fn() -> App>;
        let screens: Vec<(&str, Make, &[&str])> = vec![
            (
                "record",
                Box::new(|| recording("terminal", VizMode::Waterfall)),
                &[
                    "mic · waterfall",
                    " time ",
                    " level ",
                    " loudness ",
                    " take ",
                    "REC",
                    " words ",
                    "the themes",
                ],
            ),
            (
                "both",
                Box::new(|| recording_both("magma")),
                &["mic · waterfall", "system · bars", " level "],
            ),
            (
                "transcribing",
                Box::new(|| transcribing("ice")),
                &[" job ", "transcribing"],
            ),
            (
                "result",
                Box::new(|| result("paper")),
                &[" transcript ", "copied"],
            ),
            ("tucked", Box::new(|| tucked("terminal")), &[" last take "]),
            (
                "meeting",
                Box::new(|| meeting("terminal", super::meeting::Phase::Recording)),
                &["41:19", "you ", "others ", "finish", "sixty shelves in the"],
            ),
            (
                "meeting levels",
                Box::new(|| meeting_levels("terminal")),
                &["41:19", "you ", "others ", "▁", "--finish"],
            ),
            (
                "history rewrite",
                Box::new(|| history_rewrite("terminal")),
                &["rewrite as", "Email", "Type what to change"],
            ),
            (
                "meeting done",
                Box::new(|| meeting("ice", super::meeting::Phase::Done)),
                &["Meeting, 24 December 2026", "6210 words", "written"],
            ),
            (
                "locked",
                Box::new(|| recording_locked("spectrum")),
                &["locked", "REC", "next press of the hotkey stops"],
            ),
            (
                "marked",
                Box::new(|| recording_marked("spectrum")),
                &["locked", "clean", "c unmark"],
            ),
            (
                "history",
                Box::new(|| history("aurora", "")),
                &[" search ", " transcripts ", "when", "Reply to Jonas"],
            ),
            (
                "settings",
                Box::new(|| settings_screen("ember")),
                &[" engine ", " model ", " microphone ", " options ", "theme"],
            ),
            (
                "models",
                Box::new(|| settings_models("citrus")),
                &[
                    " model ",
                    "on disk ",
                    "small",
                    "42%",
                    "205 MB/488 MB",
                    "not here",
                ],
            ),
            (
                "setup models",
                Box::new(|| setup_models("terminal")),
                &[" model ", "recommended", "42%", "cancel download"],
            ),
            (
                "look",
                Box::new(|| look("synthwave")),
                &[" look ", "mic · waterfall"],
            ),
            (
                "clean-up",
                Box::new(|| polish("moss")),
                &[" clean-up ", " try it "],
            ),
            (
                "dictionary",
                Box::new(|| polish_dictionary("rose")),
                &[" dictionary ", "10 words", "Kubernetes", "add › Grafa"],
            ),
            (
                "replacements",
                Box::new(|| polish_replacements("paper")),
                &[
                    " replacements ",
                    "you say",
                    "it becomes",
                    "sign off",
                    "Thanks, ⏎ Mira",
                ],
            ),
            (
                "app styles",
                Box::new(|| polish_apps("graphite")),
                &[" styles per app ", "Slack", "casual", "as set", "app › Obs"],
            ),
            (
                "setup",
                Box::new(|| setup("terminal", Step::Engine)),
                &[" engine ", "step 2 of 7"],
            ),
            (
                "mic check",
                Box::new(|| setup("terminal", Step::Mic)),
                &[" microphone ", " level ", " spectrogram "],
            ),
            (
                "help",
                Box::new(|| help("terminal")),
                &[" keys ", "stop and transcribe"],
            ),
        ];
        let mut apps: Vec<App> = screens.iter().map(|(_, make, _)| make()).collect();
        for (w, h) in [(80, 24), (160, 50)] {
            for ((name, _, wanted), app) in screens.iter().zip(apps.iter_mut()) {
                let rows = render(app, w, h);
                let all = rows.join("\n");
                for want in *wanted {
                    assert!(
                        all.contains(want),
                        "{name} at {w}x{h} lacks {want:?}:\n{all}"
                    );
                }
                if !name.starts_with("setup") && *name != "mic check" {
                    for tab in ui::TABS {
                        assert!(
                            rows[0].contains(tab),
                            "{name} at {w}x{h}: tab {tab} clipped"
                        );
                    }
                }
                let last = &rows[h as usize - 1];
                match *name {
                    "help" => {}
                    // Setup has its keys, but no key list to point at.
                    "setup" | "mic check" | "setup models" => {
                        assert!(last.contains("quit"), "{name} at {w}x{h}: no key bar")
                    }
                    _ => assert!(last.contains("? keys"), "{name} at {w}x{h}: no key bar"),
                }
            }
        }
        // Tiny windows only have to survive.
        for (w, h) in [(20, 6), (1, 1), (50, 12)] {
            for app in apps.iter_mut() {
                render(app, w, h);
            }
        }
    }

    /// "Come at four. Scratch that." pastes nothing and is not lost.
    #[test]
    fn a_take_scratched_to_nothing_is_in_the_history() {
        let mut app = super::demo::app("terminal");
        let recording = std::env::temp_dir().join(format!("wrat-kept-{}.m4a", std::process::id()));
        std::fs::write(&recording, "audio").unwrap();
        app.archive_path = Some(recording.clone());
        app.raw_transcript = Some("of the take before".into());
        let said = "Come at four. Scratch that.";
        app.job_note.lock().unwrap().raw = Some(said.into());
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(String::new())).unwrap();
        app.job_rx = Some(rx);
        app.screen = Screen::Transcribing;
        app.poll_background();
        assert!(app.transcript.is_none());
        assert_eq!(
            app.error.as_deref(),
            Some(&*format!("nothing left of: {said}"))
        );
        let kept = history::load()
            .into_iter()
            .find(|e| e.text == said)
            .expect("it is in the log");
        assert_eq!(kept.audio.as_deref(), recording.to_str());
        assert_eq!(kept.raw, None);
        let _ = std::fs::remove_file(&recording);
    }

    /// `d` with a take in the log that this window has not read: the app
    /// added it meanwhile, and it stays.
    #[test]
    fn deleting_a_take_keeps_the_ones_added_meanwhile() {
        use super::demo::{app, history_entries};
        let mut app = app("terminal");
        let path = std::env::temp_dir().join(format!("wrat-tui-delete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let entries = history_entries();
        let log = path.join("history.jsonl");
        for e in entries[..3].iter().rev() {
            history::append_to(&log, e);
        }
        app.set_history(history::load_from(&log));
        history::append_to(&log, &entries[3]);
        app.screen = Screen::History;
        app.history_sel = 1;
        app.delete_history_entry(&log);
        let left: Vec<String> = app.history.iter().map(|e| e.text.clone()).collect();
        let want = [&entries[3], &entries[0], &entries[2]].map(|e| e.text.clone());
        assert_eq!(left, want);
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn history_search_narrows_as_you_type() {
        let mut app = demo::history("terminal", "");
        let all = app.history_view.len();
        assert_eq!(all, app.history.len());
        app.key_history(KeyCode::Char('/'));
        for c in "slide".chars() {
            app.key_history(KeyCode::Char(c));
        }
        assert!(app.history_view.len() < all && !app.history_view.is_empty());
        let (_, hit) = app.history_selected().unwrap();
        assert!(hit.text.to_lowercase().contains("slide"));
        // Typing went to the field, not to the screen's keys.
        assert!(app.screen == Screen::History);
        app.key_history(KeyCode::Esc);
        assert_eq!(app.history_view.len(), all);
        assert!(!app.history_searching);
    }

    #[test]
    fn question_mark_opens_the_key_list_and_any_key_closes_it() {
        let mut app = demo::app("terminal");
        app.screen = Screen::Settings;
        let key = |c| crossterm::event::KeyEvent::new(c, KeyModifiers::empty());
        app.on_key(key(KeyCode::Char('?')));
        assert!(app.help);
        app.on_key(key(KeyCode::Down));
        assert!(!app.help);
        assert_eq!(
            app.settings.option_idx, 0,
            "the closing key did something else too"
        );
    }

    fn key(c: KeyCode) -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent::new(c, KeyModifiers::empty())
    }

    /// A stand-in for Hugging Face: serves `body` to every request, slowly
    /// when asked, so a cancel lands midway.
    fn stand_in(body: Vec<u8>, slow: bool) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let body = body.clone();
                std::thread::spawn(move || {
                    let _ = s.read(&mut [0u8; 2048]);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(head.as_bytes());
                    for chunk in body.chunks(8192) {
                        if s.write_all(chunk).is_err() {
                            return;
                        }
                        if slow {
                            std::thread::sleep(Duration::from_millis(4));
                        }
                    }
                });
            }
        });
        format!("http://{addr}/ggml-test.bin")
    }

    /// One pinned file of a stand-in model, landing in a scratch folder.
    fn stand_in_file(name: &str, slow: bool) -> library::File {
        let body: Vec<u8> = (0..600_000u32).map(|i| (i * 31 % 251) as u8).collect();
        let dir = demo::sandbox().join("downloads").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let probe = dir.join("probe");
        std::fs::write(&probe, &body).unwrap();
        let sha = Box::leak(library::sha256_of(&probe).unwrap().into_boxed_str());
        std::fs::remove_file(probe).unwrap();
        library::File {
            url: stand_in(body.clone(), slow),
            sha256: sha,
            bytes: body.len() as u64,
            dest: dir.join("ggml-test.bin"),
            executable: false,
        }
    }

    fn settle(app: &mut App) {
        for _ in 0..4000 {
            if app
                .download
                .as_ref()
                .is_some_and(|d| d.finished().is_some())
            {
                app.poll_background();
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("the download never finished");
    }

    /// The model panel drives a real download from a stand-in server: the
    /// gauge moves, `c` cancels and nothing is left, a finished one is
    /// selected.
    #[test]
    fn a_model_downloads_with_a_gauge_and_cancels_clean() {
        let mut app = demo::settings_models("terminal");
        let file = stand_in_file("cancel", true);
        app.download = Some(Download::spawn("whispercpp", "test", vec![file.clone()]));
        while app.download.as_ref().unwrap().progress().unwrap_or(0.0) < 0.05 {
            std::thread::sleep(Duration::from_millis(2));
        }
        let all = render(&mut app, 80, 24).join("\n");
        assert!(
            all.contains("test ") && all.contains("/600 KB"),
            "no gauge:\n{all}"
        );
        app.on_key(key(KeyCode::Char('c')));
        settle(&mut app);
        assert!(app.download.is_none());
        assert!(
            app.settings.status.contains("cancelled"),
            "{}",
            app.settings.status
        );
        let left: Vec<_> = std::fs::read_dir(file.dest.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(left.is_empty(), "left behind: {left:?}");

        let file = stand_in_file("done", false);
        app.download = Some(Download::spawn("whispercpp", "test", vec![file.clone()]));
        settle(&mut app);
        assert!(file.dest.is_file());
        assert_eq!(
            app.cfg.models.get("whispercpp").map(String::as_str),
            Some("test")
        );
        assert!(
            app.settings.status.contains("downloaded and selected"),
            "{}",
            app.settings.status
        );
    }

    /// `x` asks first; a second `x` deletes, only inside wrat's own folder.
    #[test]
    fn a_model_is_deleted_on_the_second_x_only() {
        let home = demo::sandbox();
        let mut app = demo::settings_screen("terminal");
        app.cfg.engine = "whispercpp".into();
        let path = library::whisper_cpp_path("tiny.en-q5_1");
        assert!(
            path.starts_with(&home),
            "would touch real models: {}",
            path.display()
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"not really a model").unwrap();
        app.settings.refresh_models(&app.cfg);
        app.settings.panel = 1;
        app.settings.model_idx = app
            .settings
            .models
            .iter()
            .position(|m| m.id == "tiny.en-q5_1")
            .unwrap();
        assert!(app.settings.library[app.settings.model_idx].ready());
        app.on_key(key(KeyCode::Char('x')));
        assert!(path.exists() && app.settings.status.contains("x again"));
        // Anything else calls it off.
        app.on_key(key(KeyCode::Down));
        app.on_key(key(KeyCode::Up));
        app.on_key(key(KeyCode::Char('x')));
        assert!(path.exists());
        app.on_key(key(KeyCode::Char('x')));
        assert!(!path.exists(), "{}", app.settings.status);
        assert!(!app.settings.library[app.settings.model_idx].ready());
    }

    fn press(app: &mut App, keys: &[KeyCode]) {
        for k in keys {
            app.on_key(key(*k));
        }
    }

    fn type_in(app: &mut App, text: &str) {
        for c in text.chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
    }

    /// Clear the input line and type `text` into it.
    fn retype(app: &mut App, text: &str) {
        press(app, &[KeyCode::Backspace; 80]);
        type_in(app, text);
    }

    /// The dictionary, replacements and styles per app, each driven by keys
    /// alone: add, edit, remove, export and import back.
    #[test]
    fn the_clean_up_lists_are_edited_with_keys() {
        let home = demo::sandbox();
        let mut app = demo::polish("terminal");
        app.polish_ui.sel = 7;
        press(&mut app, &[KeyCode::Enter]);
        assert!(app.polish_ui.list_focus);
        press(&mut app, &[KeyCode::Char('a')]);
        assert!(app.typing(), "typing goes to the input line");
        type_in(&mut app, "Supabase");
        press(&mut app, &[KeyCode::Enter, KeyCode::Char('a')]);
        type_in(&mut app, "  supabase ");
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.cfg.polish.dictionary, ["Supabase"]);
        assert!(app
            .polish_ui
            .note
            .as_deref()
            .unwrap_or("")
            .contains("already"));
        press(&mut app, &[KeyCode::Char('a')]);
        type_in(&mut app, "ratatui");
        press(&mut app, &[KeyCode::Enter, KeyCode::Up, KeyCode::Char('e')]);
        retype(&mut app, "Postgres");
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(
            app.cfg.polish.dictionary,
            ["Postgres", "ratatui"],
            "edited in place"
        );
        let file = home.join("words.txt");
        press(&mut app, &[KeyCode::Char('x')]);
        retype(&mut app, file.to_str().unwrap());
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "Postgres\nratatui\n"
        );
        press(&mut app, &[KeyCode::Char('d'), KeyCode::Char('d')]);
        assert!(app.cfg.polish.dictionary.is_empty());
        press(&mut app, &[KeyCode::Char('i')]);
        retype(&mut app, file.to_str().unwrap());
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.cfg.polish.dictionary, ["Postgres", "ratatui"]);
        press(&mut app, &[KeyCode::Esc]);
        assert!(!app.polish_ui.list_focus);

        // Replacements: the phrase, then its text, \n for a new line.
        press(
            &mut app,
            &[KeyCode::Down, KeyCode::Enter, KeyCode::Char('a')],
        );
        type_in(&mut app, "sign off");
        press(&mut app, &[KeyCode::Enter]);
        type_in(&mut app, "Thanks,\\nMira");
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.cfg.polish.replacements.len(), 1);
        assert_eq!(app.cfg.polish.replacements[0].text, "Thanks,\nMira");
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(
            app.polish_ui.input.as_ref().map(|i| i.text.as_str()),
            Some("sign off")
        );
        retype(&mut app, "signature");
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(
            app.polish_ui.input.as_ref().map(|i| i.text.as_str()),
            Some("Thanks,\\nMira")
        );
        press(&mut app, &[KeyCode::Enter]);
        let said: Vec<_> = app
            .cfg
            .polish
            .replacements
            .iter()
            .map(|r| r.say.as_str())
            .collect();
        assert_eq!(said, ["signature"], "the renamed phrase left no old entry");
        press(&mut app, &[KeyCode::Esc]);

        // Styles per app: an open app by tab, its style, language and words.
        if let Ok(mut running) = app.polish_ui.running.lock() {
            *running = vec![("Slack".into(), "com.tinyspeck.slackmacgap".into())];
        }
        press(
            &mut app,
            &[KeyCode::Down, KeyCode::Enter, KeyCode::Char('a')],
        );
        type_in(&mut app, "sl");
        press(
            &mut app,
            &[
                KeyCode::Tab,
                KeyCode::Enter,
                KeyCode::Right,
                KeyCode::Right,
                KeyCode::Char('t'),
                KeyCode::Char('e'),
            ],
        );
        type_in(&mut app, "no greeting");
        press(&mut app, &[KeyCode::Enter]);
        let rule = &app.cfg.polish.apps[0];
        assert_eq!(
            (rule.app.as_str(), rule.name.as_str()),
            ("com.tinyspeck.slackmacgap", "Slack")
        );
        assert_eq!(rule.style, crate::polish::STYLES[1].0);
        assert_eq!(
            (rule.translate.as_str(), rule.instructions.as_str()),
            ("off", "no greeting")
        );
        // What a take into Slack is written as now.
        assert_eq!(
            crate::polish::style_for(&app.cfg, Some("com.tinyspeck.slackmacgap")),
            crate::polish::STYLES[1].0
        );
        let shown = render(&mut app, 80, 24).join("\n");
        assert!(
            shown.contains(" styles per app ")
                && shown.contains("Slack")
                && shown.contains("no greeting"),
            "{shown}"
        );
    }

    /// The hands-free lock through the daemon's signals: a let-go waits for
    /// a tap, the tap locks the take on and says so, a let-go then means
    /// nothing. With the lock off a let-go stops at once.
    #[test]
    fn a_tap_after_letting_go_locks_the_take() {
        use crate::daemon::Signal;
        let mut app = demo::recording("terminal", VizMode::Waterfall);
        app.cfg.double_tap_lock = true;
        app.on_signal(Signal::Stop);
        assert!(app.latch.waiting() && !app.locked() && app.screen == Screen::Record);
        app.on_signal(Signal::Toggle(None));
        assert!(app.locked() && app.screen == Screen::Record);
        app.on_signal(Signal::Stop);
        assert!(
            app.locked() && !app.latch.waiting(),
            "a let-go stopped a locked take"
        );
        let shown = render(&mut app, 80, 24);
        assert!(shown[0].contains("locked"), "{}", shown[0]);
        assert!(shown.join("\n").contains("next press of the hotkey stops"));

        let mut app = demo::recording("terminal", VizMode::Waterfall);
        app.on_signal(Signal::Stop);
        assert!(
            !app.latch.waiting() && !app.locked(),
            "with the lock off a let-go stops"
        );
        // A tap too late is an ordinary press, never a lock.
        app.cfg.double_tap_lock = true;
        app.latch
            .release(true, Instant::now() - Duration::from_secs(2));
        assert!(!app.latch.press(Instant::now()));
    }

    /// Clean mode on the clean-up screen and during a take: a three-way row
    /// after the AI rewrite; with "on a key", c marks the take (shown in the
    /// status line and the key bar) and again unmarks it, and only a marked
    /// take is cleaned; "always" and "off" leave c alone.
    #[test]
    fn the_clean_key_marks_a_take_with_the_clean_mode_on_a_key() {
        use wrat_core::config::CleanMode;
        let mut app = demo::recording("terminal", VizMode::Waterfall);
        app.cfg.polish.backend = "ollama".into();
        app.screen = Screen::Settings;
        app.open_polish();
        press(&mut app, &[KeyCode::Down, KeyCode::Down]);
        assert_eq!(
            app.polish_rows()[app.polish_ui.sel],
            ("clean", "every take".to_string())
        );
        assert_eq!(app.cfg.polish.clean, CleanMode::Always, "the default");
        let shown = render(&mut app, 100, 30).join("\n");
        assert!(shown.contains("every take is cleaned up"), "{shown}");
        press(&mut app, &[KeyCode::Right]);
        assert_eq!(app.cfg.polish.clean, CleanMode::Key);
        assert_eq!(Config::load().polish.clean, CleanMode::Key, "saved");
        let shown = render(&mut app, 100, 30).join("\n");
        assert!(
            shown.contains("on a key") && shown.contains("only takes you press c during"),
            "{shown}"
        );
        press(&mut app, &[KeyCode::Right]);
        assert_eq!(app.cfg.polish.clean, CleanMode::Off);
        press(&mut app, &[KeyCode::Right]);
        assert_eq!(app.cfg.polish.clean, CleanMode::Always, "round again");
        press(&mut app, &[KeyCode::Left]);
        assert_eq!(app.cfg.polish.clean, CleanMode::Off);
        // The rows below still do what they did.
        press(&mut app, &[KeyCode::Down, KeyCode::Down]);
        assert_eq!(app.polish_rows()[app.polish_ui.sel].0, "style");
        press(
            &mut app,
            &[KeyCode::Down, KeyCode::Down, KeyCode::Down, KeyCode::Enter],
        );
        assert_eq!(app.polish_list(), Some(ListKind::Words));
        assert!(app.polish_ui.list_focus);

        // On a key: c marks, again unmarks, and the screen says which.
        app.cfg.polish.clean = CleanMode::Key;
        app.polish_ui.list_focus = false;
        app.screen = Screen::Record;
        let shown = render(&mut app, 100, 24);
        assert!(
            shown[0].contains("as said") && !shown[0].contains(" clean"),
            "{}",
            shown[0]
        );
        assert!(
            shown.join("\n").contains("c clean"),
            "the key bar offers it"
        );
        press(&mut app, &[KeyCode::Char('c')]);
        assert!(app.marked());
        let shown = render(&mut app, 100, 24);
        assert!(
            shown[0].contains("clean") && !shown[0].contains("as said"),
            "{}",
            shown[0]
        );
        assert!(shown.join("\n").contains("c unmark"));
        press(&mut app, &[KeyCode::Char('c')]);
        assert!(!app.marked(), "pressed again: as said");
        assert!(
            !app.take_job("x.wav".into()).clean,
            "unmarked: pasted as said"
        );
        press(&mut app, &[KeyCode::Char('c')]);
        assert!(app.take_job("x.wav".into()).clean, "marked: cleaned");
        assert!(!app.clean_marked, "the mark goes with the take");
        press(&mut app, &[KeyCode::Char('?')]);
        let shown = render(&mut app, 100, 30).join("\n");
        assert!(shown.contains("clean up this take"), "{shown}");
        press(&mut app, &[KeyCode::Esc]);

        // Always and off: c means nothing during a take, nothing is offered.
        for mode in [CleanMode::Always, CleanMode::Off] {
            app.cfg.polish.clean = mode;
            press(&mut app, &[KeyCode::Char('c')]);
            assert!(!app.marked() && !app.clean_marked, "{mode:?}");
            let shown = render(&mut app, 100, 24);
            assert!(
                !shown[0].contains("as said") && !shown.join("\n").contains("c clean"),
                "{mode:?}"
            );
        }
        // No AI rewrite: the key means nothing in any mode.
        app.cfg.polish.clean = CleanMode::Key;
        app.cfg.polish.backend.clear();
        press(&mut app, &[KeyCode::Char('c')]);
        assert!(!app.marked());
    }

    #[test]
    fn mixing_sums_and_lines_up_tracks() {
        let x: VecDeque<f32> = vec![0.5, 0.5, 0.9, 0.0].into();
        let y: VecDeque<f32> = vec![0.25, 0.5].into();
        let mut out = VecDeque::new();
        mix_tracks(&x, &y, &mut out);
        assert_eq!(out, VecDeque::from(vec![0.75, 0.75, 1.0, 0.5]));
        mix_tracks(&VecDeque::new(), &y, &mut out);
        assert_eq!(out, y);
    }

    /// The hotkey for a take does not touch a meeting that is running.
    #[test]
    fn a_meeting_keeps_the_window_from_takes() {
        use super::meeting::Phase;
        use crate::daemon::Signal;
        for phase in [Phase::Recording, Phase::Writing] {
            let mut app = demo::meeting("terminal", phase);
            for source in [None, Some("both"), Some(hotkeys::NOTE)] {
                assert!(app.meeting_signal(source));
            }
            app.on_signal(Signal::Stop);
            app.goto_tab(2);
            assert!(app.meeting.phase == phase && app.screen == Screen::Meeting);
            assert!(app.meeting_left().is_some());
        }
        let mut app = demo::meeting("terminal", Phase::Done);
        assert!(!app.meeting_signal(None) && app.meeting_left().is_none());
        // Pressed in the middle of a take: the take goes first.
        let mut app = demo::transcribing("terminal");
        assert!(app.meeting_signal(Some(hotkeys::MEETING)));
        assert!(app.screen == Screen::Transcribing && app.capture_error.is_some());
    }
}
