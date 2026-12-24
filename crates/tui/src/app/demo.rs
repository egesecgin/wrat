//! Invented windows for screenshots and layout tests: a take mid-sentence, a
//! populated history, settings with a few engines ready. Nothing here reads
//! the real config, history or devices.
#![allow(dead_code)]

use super::*;
use crate::engine::ModelInfo;
use wrat_core::engine::library;

/// Deterministic noise, so every shot comes out the same.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f32) / (1u64 << 31) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
}

/// One syllable of the synthetic talker.
struct Syllable {
    start: f32,
    dur: f32,
    f1: f32,
    f2: f32,
    pitch: (f32, f32),
    /// Starts with a hiss (s, sh, f).
    fricative: bool,
    loud: f32,
}

/// A speaker: syllables in words, words in phrases, with breaths between.
fn script(seconds: f32, seed: u64) -> Vec<Syllable> {
    let mut rng = Lcg(seed);
    let vowels = [
        (730.0, 1090.0),
        (530.0, 1840.0),
        (270.0, 2290.0),
        (570.0, 840.0),
        (300.0, 870.0),
        (660.0, 1720.0),
        (440.0, 1020.0),
    ];
    let mut out = Vec::new();
    let mut t = 0.15;
    let mut in_phrase = 0;
    let phrase_len = |r: &mut Lcg| 9 + (r.next() * 8.0) as usize;
    let mut phrase = phrase_len(&mut rng);
    let mut base = 135.0;
    while t < seconds + 1.0 {
        let word = 1 + (rng.next() * 3.0) as usize;
        for _ in 0..word {
            let (f1, f2) = vowels[(rng.next() * vowels.len() as f32) as usize % vowels.len()];
            let dur = rng.range(0.11, 0.24);
            // Pitch falls through a phrase, as speech does.
            let fall = 1.0 - 0.25 * in_phrase as f32 / phrase as f32;
            let p0 = base * fall * rng.range(0.95, 1.12);
            out.push(Syllable {
                start: t,
                dur,
                f1: f1 * rng.range(0.9, 1.1),
                f2: f2 * rng.range(0.9, 1.1),
                pitch: (p0, p0 * rng.range(0.88, 1.08)),
                fricative: rng.next() < 0.3,
                loud: rng.range(0.6, 1.0),
            });
            t += dur + rng.range(0.0, 0.03);
            in_phrase += 1;
        }
        t += rng.range(0.05, 0.12);
        if in_phrase >= phrase {
            t += rng.range(0.25, 0.4);
            in_phrase = 0;
            phrase = phrase_len(&mut rng);
            base = rng.range(120.0, 160.0);
        }
    }
    out
}

/// Synthesizes speech (pane 0) or music (pane 1) and feeds the graphs, as the
/// capture would.
pub struct Talker {
    words: Vec<Syllable>,
    at: usize,
    phase: f32,
    prev_noise: f32,
    rng: Lcg,
    buf: [VecDeque<f32>; 2],
    t: f32,
}

const RATE: f32 = 16_000.0;

impl Talker {
    pub fn new(seconds: f32) -> Talker {
        Talker {
            words: script(seconds, 7),
            at: 0,
            phase: 0.0,
            prev_noise: 0.0,
            rng: Lcg(99),
            buf: [VecDeque::new(), VecDeque::new()],
            t: 0.0,
        }
    }

    fn voice(&mut self, t: f32) -> f32 {
        while self.at < self.words.len() && self.words[self.at].start + self.words[self.at].dur < t
        {
            self.at += 1;
        }
        let Some(s) = self.words.get(self.at).filter(|s| s.start <= t) else {
            self.prev_noise = 0.0;
            return 0.0;
        };
        let x = (t - s.start) / s.dur;
        let noise = self.rng.next() * 2.0 - 1.0;
        let hiss = noise - self.prev_noise;
        self.prev_noise = noise;
        if s.fricative && x < 0.3 {
            return hiss * 0.18 * s.loud * (x / 0.3 * std::f32::consts::PI).sin();
        }
        let x = if s.fricative { (x - 0.3) / 0.7 } else { x };
        let env = (x * std::f32::consts::PI).sin().max(0.0).powf(0.6) * s.loud;
        let f0 = s.pitch.0 + (s.pitch.1 - s.pitch.0) * x;
        self.phase = (self.phase + f0 / RATE).fract();
        // sin(h·θ) for every harmonic by the usual recurrence: one sin and
        // one cos per sample instead of one sin per harmonic.
        let theta = std::f32::consts::TAU * self.phase;
        let (s1, c2) = (theta.sin(), 2.0 * theta.cos());
        let (mut prev, mut cur) = (0.0f32, s1);
        let mut v = 0.0;
        let mut h = 1;
        while (h as f32) * f0 < 6000.0 {
            let f = h as f32 * f0;
            let formant = 1.0 / (1.0 + ((f - s.f1) / 110.0).powi(2) * 2.0)
                + 0.55 / (1.0 + ((f - s.f2) / 170.0).powi(2) * 2.0)
                + 0.22 / (1.0 + ((f - 2800.0) / 260.0).powi(2) * 2.0)
                + 0.02;
            v += cur * formant / (h as f32).sqrt();
            let next = c2 * cur - prev;
            prev = cur;
            cur = next;
            h += 1;
        }
        v * env * 0.32 + hiss * 0.01 * env
    }

    fn music(&mut self, t: f32) -> f32 {
        let beat = (t * 2.0).fract();
        let kick = (std::f32::consts::TAU * (55.0 + 90.0 * (1.0 - beat).powi(6)) * t).sin()
            * (1.0 - beat).powi(4);
        let chord = [220.0, 277.2, 329.6, 440.0];
        let step = ((t / 2.0) as usize) % 4;
        let roots = [1.0, 0.89, 0.75, 0.84];
        let pad: f32 = chord
            .iter()
            .map(|f| (std::f32::consts::TAU * f * roots[step] * t).sin())
            .sum::<f32>()
            * 0.06;
        let hat_env = (1.0 - (t * 4.0 + 0.5).fract()).powi(12);
        let hat = (self.rng.next() * 2.0 - 1.0) * 0.12 * hat_env;
        kick * 0.5 + pad + hat
    }

    /// One 33 ms tick of signal into `app`'s graphs.
    pub fn tick(&mut self, app: &mut App, panes: usize) {
        const N: usize = 533;
        for pane in 0..panes {
            let mut peak = 0.0f32;
            for i in 0..N {
                let t = self.t + i as f32 / RATE;
                let s = if pane == 0 {
                    self.voice(t)
                } else {
                    self.music(t)
                };
                peak = peak.max(s.abs());
                if self.buf[pane].len() >= audio::VIZ_SAMPLES {
                    self.buf[pane].pop_front();
                }
                self.buf[pane].push_back(s);
            }
            app.scenes[pane].feed(&self.buf[pane], peak.min(1.0));
        }
        self.t += N as f32 / RATE;
        app.trace_levels();
    }
}

/// One talker tick, in seconds.
pub const TICK_SECS: f32 = 533.0 / RATE;

/// Run the talker for `seconds` of take.
pub fn speak(app: &mut App, seconds: f32) {
    let panes = if app.two_panes() { 2 } else { 1 };
    let mut talker = Talker::new(seconds);
    let ticks = (seconds / TICK.as_secs_f32()) as usize;
    for _ in 0..ticks {
        talker.tick(app, panes);
    }
    app.rec_seconds = seconds;
}

fn settings() -> SettingsState {
    let mut s = SettingsState::empty();
    s.engines = engine::ENGINES
        .iter()
        .map(|id| EngineRow {
            id: id.to_string(),
            label: engine::label(id).to_string(),
            available: match *id {
                "mlx" | "parakeet" | "whispercpp" | "groq" | "openai" => Ok(()),
                "whistle" => Err("not installed: brew install whistle".into()),
                _ => Err(format!("needs an API key for {}", engine::label(id))),
            },
        })
        .collect();
    s.engine_idx = 1;
    let model = |id: &str, label: &str, detail: &str, status: ModelStatus| ModelInfo {
        id: id.into(),
        label: label.into(),
        detail: detail.into(),
        status,
    };
    s.models = vec![
        model(
            "mlx-community/parakeet-tdt-0.6b-v3",
            "tdt 0.6b v3",
            "25 languages, fastest",
            ModelStatus::Installed,
        ),
        model(
            "mlx-community/parakeet-tdt-0.6b-v2",
            "tdt 0.6b v2",
            "English, punctuation",
            ModelStatus::Installed,
        ),
        model(
            "mlx-community/parakeet-tdt-1.1b",
            "tdt 1.1b",
            "English, most accurate",
            ModelStatus::AutoDownload,
        ),
        model(
            "mlx-community/parakeet-ctc-0.6b",
            "ctc 0.6b",
            "English, streaming",
            ModelStatus::AutoDownload,
        ),
        model(
            "mlx-community/parakeet-rnnt-1.1b",
            "rnnt 1.1b",
            "English, long audio",
            ModelStatus::AutoDownload,
        ),
    ];
    s.devices = vec![
        "MacBook Pro Microphone".into(),
        "USB microphone".into(),
        "AirPods Pro".into(),
        "Elgato Wave:3".into(),
        "BlackHole 2ch".into(),
    ];
    s.device_idx = 1;
    s
}

/// Tests run with HOME in a scratch folder of their own, so whatever a key
/// saves, downloads or deletes never reaches the real settings, history or
/// models. Returns that folder.
#[cfg(test)]
pub fn sandbox() -> PathBuf {
    static HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let home = std::env::temp_dir().join(format!("wrat-tui-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home);
        std::env::set_var("WRAT_HOME", &home);
        std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));
        std::env::set_var("XDG_DATA_HOME", home.join(".local/share"));
        home
    })
    .clone()
}

/// A window on the given theme with an invented setup and nothing live.
pub fn app(theme: &str) -> App {
    #[cfg(test)]
    sandbox();
    let mut cfg = Config::default();
    cfg.look.theme = theme.to_string();
    cfg.engine = "parakeet".into();
    cfg.models.insert(
        "parakeet".into(),
        "mlx-community/parakeet-tdt-0.6b-v3".into(),
    );
    cfg.device = Some("USB microphone".into());
    cfg.language = Some("en".into());
    cfg.hotkey = Some("ctrl+shift".into());
    cfg.hotkey_desktop = Some("ctrl+alt+d".into());
    cfg.keep_recordings = true;
    cfg.auto_paste = true;
    cfg.polish.fillers = true;
    cfg.polish.backend = "groq".into();
    cfg.polish.style = "clean".into();
    let mut app = App::assemble(
        cfg,
        None,
        None,
        settings(),
        None,
        false,
        false,
        false,
        false,
    );
    app.engine_missing = None;
    app
}

/// Recording, mid-sentence.
pub fn recording(theme: &str, view: VizMode) -> App {
    let mut app = recording_live(theme, view);
    speak(&mut app, 16.0);
    app.live_text = LiveText {
        settled: "Okay, so for the release notes: the history page now searches as you type, \
                  words in any order, and it forgives a typo or two."
            .into(),
        tentative: "The settings screen got a proper layout, and the themes".into(),
    };
    app
}

/// About to record from the microphone, nothing said yet: feed it with a
/// `Talker` to draw a take as it goes.
pub fn recording_live(theme: &str, view: VizMode) -> App {
    let mut app = app(theme);
    app.viz_modes[0] = view;
    app.staged = Some(Staged {
        device: "USB microphone".into(),
        labels: vec!["mic"],
    });
    app
}

/// The colours of an invented custom palette made in the app.
pub const CUSTOM_COLORS: [&str; 4] = ["#7b5cff", "#ff5c8a", "#ffb35c", "#c8ff5c"];

/// Recording in `theme`, with the app set to a custom palette of its own
/// (which "custom" and "follow the app" draw with).
pub fn recording_custom(theme: &str, view: VizMode) -> App {
    let mut app = recording(theme, view);
    app.cfg.theme = wrat_core::palette::CUSTOM.into();
    app.cfg.desk.colors = CUSTOM_COLORS.iter().map(|c| c.to_string()).collect();
    app
}

/// Recording hands-free: the hotkey was let go and tapped again, the take
/// keeps going on its own.
pub fn recording_locked(theme: &str) -> App {
    let mut app = recording(theme, VizMode::Ridge);
    app.cfg.double_tap_lock = true;
    let now = Instant::now();
    app.latch.release(true, now);
    app.latch.press(now);
    app.rec_seconds = 47.2;
    app
}

/// A locked take marked to be cleaned up, the clean mode being "on a key".
pub fn recording_marked(theme: &str) -> App {
    let mut app = recording_locked(theme);
    app.cfg.polish.backend = "ollama".into();
    app.cfg.polish.clean = wrat_core::config::CleanMode::Key;
    app.clean_marked = true;
    app
}

/// Settings with the hands-free lock on and its row selected.
pub fn settings_lock(theme: &str) -> App {
    let mut app = settings_screen(theme);
    app.cfg.double_tap_lock = true;
    app.settings.option_idx = 12;
    app.settings.status =
        "hands-free lock: holding the hotkey, let go and tap it again at once to keep recording"
            .into();
    app
}

/// Recording mic and system audio as two graphs.
pub fn recording_both(theme: &str) -> App {
    let mut app = app(theme);
    app.cfg.source = "both".into();
    app.cfg.desk.split = true;
    app.cfg.look.split = "side".into();
    app.viz_modes = [VizMode::Waterfall, VizMode::Bars];
    app.staged = Some(Staged {
        device: "USB microphone".into(),
        labels: vec!["mic", "system"],
    });
    speak(&mut app, 21.3);
    app
}

const TAKE: &str = "Okay, so for the release notes: the history page now searches as you type, \
words in any order, and it forgives a typo or two. The settings screen got a proper layout, \
and the themes follow your terminal by default. Let's ship it on Thursday after the last round \
of testing, and send the changelog to Mira before lunch.";

pub fn transcribing(theme: &str) -> App {
    let mut app = recording(theme, VizMode::Waterfall);
    app.staged = None;
    app.screen = Screen::Transcribing;
    app.transcribe_started = Some(Instant::now() - Duration::from_millis(1400));
    app
}

/// A meeting in each of its phases.
pub fn meeting(theme: &str, phase: super::meeting::Phase) -> App {
    let mut app = app(theme);
    app.screen = Screen::Meeting;
    app.meeting.phase = phase;
    app.meeting.elapsed = Duration::from_secs(2479);
    app.meeting.levels = (0.04, 0.31);
    app.meeting.percent = 64;
    app.meeting.goes = "on this Mac".into();
    app.meeting.live = true;
    app.meeting.lines = meeting_lines();
    app.meeting.past = (0..200)
        .map(|i| {
            let wave = |a: f32, b: f32| ((i as f32 * a).sin() * (i as f32 * b).sin()).abs();
            (wave(0.05, 0.7) * 0.12, wave(0.031, 0.9) * 0.4)
        })
        .collect();
    match phase {
        super::meeting::Phase::Done => {
            app.meeting.done = Some(wrat_core::meeting::MeetingDone {
                path: "/home/sam/Documents/Wrat meetings/2026-12-24 14.05.md".into(),
                words: 6210,
                title: "Meeting, 24 December 2026, 14:05".into(),
                warning: None,
            })
        }
        super::meeting::Phase::Failed => app.meeting.error = Some("no speech detected".into()),
        _ => {}
    }
    app
}

/// A meeting where no live words can run.
pub fn meeting_levels(theme: &str) -> App {
    let mut app = meeting(theme, super::meeting::Phase::Recording);
    app.meeting.live = false;
    app.meeting.lines.clear();
    app.meeting.waiting = 1;
    app
}

fn meeting_lines() -> Vec<wrat_core::meeting::LiveLine> {
    use wrat_core::segments::Speaker::{Others, You};
    let said = [
        (2398.0, Others, "So the release is out and nobody has complained yet."),
        (2403.0, You, "Give it a day. I'll look at the reports in the morning."),
        (2412.0, Others, "Then the last thing on the list is the move to the new office."),
        (2418.0, You, "The lease starts on the first of March, so we have nine weeks."),
        (2424.0, Others, "Is the network in by then? Last time we sat there for two days without it."),
        (2431.0, You, "The line is ordered. They come on the twelfth of February to test it."),
        (2437.0, You, "I'll ask them for a date in writing."),
        (2443.0, Others, "Good. And who looks after the furniture?"),
        (2447.0, Others, "I can do it if somebody sends me the floor plan."),
        (2453.0, You, "I have it here, you get it after this."),
        (2459.0, Others, "Thanks. Then let us go over the packing list on Thursday."),
        (2466.0, You, "Thursday is fine, after lunch. I'll bring the boxes we kept from last time, there should be about forty of them."),
        (2475.0, Others, "Forty is not enough for the archive alone, we counted sixty shelves in the"),
    ];
    let last = said.len() - 1;
    said.into_iter()
        .enumerate()
        .map(|(i, (at, speaker, text))| wrat_core::meeting::LiveLine {
            speaker,
            text: text.into(),
            at,
            settled: i != last,
        })
        .collect()
}

pub fn result(theme: &str) -> App {
    let mut app = recording(theme, VizMode::Waterfall);
    app.staged = None;
    app.screen = Screen::Result;
    app.transcript = Some(TAKE.into());
    app.raw_transcript = Some(format!("um {TAKE}"));
    app.transcribe_took = Some(Duration::from_millis(820));
    app
}

pub fn tucked(theme: &str) -> App {
    let mut app = result(theme);
    app.screen = Screen::Tucked;
    app
}

/// Believable dictation, newest first, ages in seconds.
const HISTORY: [(u64, &str); 24] = [
    (240, "Reply to Jonas: thanks for the review, I folded in the naming changes and left the retry logic as it was, since the timeout already covers it."),
    (1_500, "Note for tomorrow: check why the build cache misses on the release branch, it might be the timestamp in the version string."),
    (5_400, "Grocery list: oat milk, two lemons, basil, the good sourdough, coffee beans, and something for dinner on Friday."),
    (7_200, "Release checklist: bump the version, tag it, write the notes in plain words, and post the link before anyone asks."),
    (9_800, "The meeting with the design team moved to Thursday at three. Bring the onboarding screenshots and the numbers from the last test."),
    (18_000, "Dear Ms. Alvarez, thank you for the quick turnaround on the contract. I have signed the second page and attached it to this email."),
    (30_000, "Idea: the transcript view could show where the speaker paused, maybe as a faint gap between sentences."),
    (52_000, "Remind me to call the dentist before Wednesday and to move the standup if the release slips again."),
    (80_000, "In the paper's second section the authors compare three decoding strategies; beam search wins on long audio but costs twice the memory."),
    (100_000, "Commit message: history search, shared index in core, case and accent blind, any word order, phrases, small typos."),
    (115_000, "Ask Mira whether the release can wait a day, the installer still wants a signed build and I would rather not rush it."),
    (130_000, "Podcast notes: the guest argued that keyboards are not going anywhere, voice is for drafts and keyboards are for editing."),
    (170_000, "Tell Mira the slides look great, but slide nine needs a source for the chart, and the font on the title slide is too thin."),
    (220_000, "Weekend plan: hike up to the lake on Saturday if the weather holds, otherwise the museum and that ramen place."),
    (300_000, "Bug: when the microphone is unplugged mid-take the level meter freezes instead of showing the error. Repro on the USB hub."),
    (380_000, "Draft for the newsletter: this month we shipped offline transcription on every Mac with Apple silicon, no account needed."),
    (460_000, "Translate for Lena: the train leaves at nine fifteen from platform four, I will wait at the front of the second car."),
    (560_000, "Quote from the talk: the best interface is the one you stop noticing after a week."),
    (700_000, "Standup: yesterday I fixed the paste-back race, today the onboarding copy, no blockers."),
    (900_000, "Write down the router password location: the label under the modem, not the one on the box."),
    (1_200_000, "Book idea: a detective who can only solve cases by listening to old voicemails."),
    (1_500_000, "Follow up with the landlord about the radiator in the bedroom, it still knocks at night."),
    (1_900_000, "Recipe tweak: less salt in the dough, and let it rest an hour longer before shaping."),
    (2_400_000, "Interview notes: candidate had strong systems background, wants to work on audio, ask about the Rust experience."),
];

pub fn history_entries() -> Vec<history::Entry> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    HISTORY
        .iter()
        .enumerate()
        .map(|(i, (age, text))| history::Entry {
            text: text.to_string(),
            timestamp: now - age,
            engine: if i % 4 == 3 {
                "groq".into()
            } else {
                "parakeet".into()
            },
            model: if i % 4 == 3 {
                "whisper-large-v3-turbo".into()
            } else {
                "mlx-community/parakeet-tdt-0.6b-v3".into()
            },
            raw: None,
            before: None,
            audio: match i {
                8 => Some("/Users/demo/Papers/decoding-talk.m4a".into()),
                11 => Some("/Users/demo/Podcasts/episode-212.mp3".into()),
                _ => None,
            },
        })
        .collect()
}

/// Picking a style for an old take.
pub fn history_rewrite(theme: &str) -> App {
    let mut app = history(theme, "");
    app.rewrite.pick = Some(3);
    app
}

pub fn history(theme: &str, query: &str) -> App {
    let mut app = app(theme);
    app.screen = Screen::History;
    app.set_history(history_entries());
    app.history_query = query.to_string();
    app.run_history_search();
    app.history_sel = 1.min(app.history_view.len().saturating_sub(1));
    app
}

pub fn settings_screen(theme: &str) -> App {
    let mut app = app(theme);
    app.screen = Screen::Settings;
    app.settings.panel = 3;
    app.settings.option_idx = 5;
    app
}

/// An invented whisper.cpp library: a few models here, the rest not, one
/// recommended. Sizes are the real ones.
pub fn whisper_library() -> Vec<library::Model> {
    use library::{Speed, State};
    let model = |id: &str, speed, languages, bytes: u64, state| library::Model {
        engine: "whispercpp",
        id: id.into(),
        label: id.into(),
        speed,
        languages,
        bytes,
        host: "huggingface.co",
        featured: true,
        state,
    };
    vec![
        model(
            "tiny.en-q5_1",
            Speed::Fastest,
            "English",
            32_166_155,
            State::Ready {
                on_disk: 32_166_155,
                removable: true,
            },
        ),
        model(
            "tiny-q5_1",
            Speed::Fastest,
            "99 languages",
            32_152_673,
            State::Missing,
        ),
        model(
            "base.en",
            Speed::Fast,
            "English",
            147_964_211,
            State::Ready {
                on_disk: 147_964_211,
                removable: true,
            },
        ),
        model(
            "base",
            Speed::Fast,
            "99 languages",
            147_951_465,
            State::Missing,
        ),
        model(
            "small",
            Speed::Balanced,
            "99 languages",
            487_601_967,
            State::Missing,
        ),
        model(
            "medium",
            Speed::Balanced,
            "99 languages",
            1_533_763_059,
            State::Missing,
        ),
        model(
            "large-v3-turbo-q5_0",
            Speed::Balanced,
            "99 languages",
            574_041_195,
            State::Ready {
                on_disk: 574_041_195,
                removable: true,
            },
        ),
        model(
            "large-v3-turbo",
            Speed::MostAccurate,
            "99 languages",
            1_624_555_275,
            State::Missing,
        ),
        model(
            "large-v3",
            Speed::MostAccurate,
            "99 languages",
            3_095_033_483,
            State::Missing,
        ),
    ]
}

/// A download that stands still at `received` of `total` bytes: nothing is
/// fetched, nothing is written.
pub fn download_at(engine: &str, id: &str, received: u64, total: u64) -> Arc<Download> {
    use std::sync::atomic::Ordering;
    let dl = Download::spawn(engine, id, Vec::new());
    while dl.finished().is_none() {
        std::thread::sleep(Duration::from_millis(1));
    }
    if let Ok(mut done) = dl.done.lock() {
        *done = None;
    }
    dl.total.store(total, Ordering::Relaxed);
    dl.received.store(received, Ordering::Relaxed);
    dl
}

/// Settings on whisper.cpp with the model panel in focus and `small`
/// coming in.
pub fn settings_models(theme: &str) -> App {
    let mut app = settings_screen(theme);
    app.cfg.engine = "whispercpp".into();
    app.cfg
        .models
        .insert("whispercpp".into(), "large-v3-turbo-q5_0".into());
    let lib = whisper_library();
    app.settings.models = lib
        .iter()
        .map(|m| ModelInfo {
            id: m.id.clone(),
            label: m.label.clone(),
            detail: m.summary(),
            status: if m.ready() {
                ModelStatus::Installed
            } else {
                ModelStatus::NeedsDownload {
                    url: String::new(),
                    dest: PathBuf::new(),
                }
            },
        })
        .collect();
    app.settings.library = lib;
    app.settings.recommended = "large-v3-turbo-q5_0".into();
    app.settings.disk = 754_171_561;
    app.settings.engine_idx = 2;
    app.settings.panel = 1;
    app.settings.model_idx = 4;
    app.download = Some(download_at("whispercpp", "small", 204_792_826, 487_601_967));
    app
}

/// The model step of setup, the same library, a download running.
pub fn setup_models(theme: &str) -> App {
    let mut app = settings_models(theme);
    app.screen = Screen::Onboard;
    let mut ob = Onboard::new();
    ob.step = Step::Model;
    ob.sel = 4;
    app.onboard = Some(ob);
    app
}

pub fn look(theme: &str) -> App {
    let mut app = app(theme);
    app.screen = Screen::Look;
    app.look_sel = 3;
    app.staged = Some(Staged {
        device: "USB microphone".into(),
        labels: vec!["mic"],
    });
    speak(&mut app, 9.0);
    app.staged = None;
    app
}

pub fn polish(theme: &str) -> App {
    let mut app = app(theme);
    app.screen = Screen::Polish;
    app.polish_ui.sel = 4;
    if let Ok(mut trial) = app.polish_ui.trial.lock() {
        *trial = Some(Ok("The meeting is on Tuesday at three. We need to bring: 1. the slides, 2. the budget, 3. the contract.".into()));
    }
    app
}

/// Clean-up with an invented dictionary, the list in focus, a word being
/// typed into the input line.
pub fn polish_dictionary(theme: &str) -> App {
    let mut app = polish(theme);
    for w in [
        "Supabase",
        "ratatui",
        "Mira Okonkwo",
        "Kubernetes",
        "Marguerite Yourcenar",
        "pgvector",
        "Zürich",
        "SwiftUI",
        "Tailscale",
        "OAuth",
    ] {
        crate::polish::add_word(&mut app.cfg.polish.dictionary, w);
    }
    app.polish_ui.sel = 7;
    app.polish_ui.list_focus = true;
    app.polish_ui.list_sel[0] = 3;
    app.polish_ui.input = Some(polish_ui::ListInput {
        kind: ListKind::Words,
        what: InputFor::Word(None),
        text: "Grafa".into(),
    });
    app
}

/// Replacements: phrases and the text each becomes, one being edited.
pub fn polish_replacements(theme: &str) -> App {
    let mut app = polish(theme);
    let r = &mut app.cfg.polish.replacements;
    for (say, text) in [
        ("my link", "https://cal.com/mira/30min"),
        ("sign off", "Thanks,\nMira"),
        ("my address", "Seestrasse 41, 8002 Zürich"),
        ("standup template", "Yesterday:\nToday:\nBlockers: none"),
        ("my email", "mira@example.com"),
        ("todo marker", "TODO(mira):"),
    ] {
        crate::polish::set_replacement(r, say, text);
    }
    app.polish_ui.sel = 8;
    app.polish_ui.list_focus = true;
    app.polish_ui.list_sel[1] = 1;
    app
}

/// Styles per app: a rule for each of four apps, one being added with a
/// suggestion from the apps that are open.
pub fn polish_apps(theme: &str) -> App {
    let mut app = polish(theme);
    let apps = &mut app.cfg.polish.apps;
    for (id, name, style, lang, how) in [
        (
            "com.apple.mail",
            "Mail",
            "email",
            "",
            "sign as Mira, keep it short",
        ),
        (
            "com.tinyspeck.slackmacgap",
            "Slack",
            "casual",
            "",
            "no greeting, lowercase is fine",
        ),
        (
            "com.microsoft.VSCode",
            "Visual Studio Code",
            "code",
            "off",
            "",
        ),
        (
            "com.apple.Notes",
            "Notes",
            "notes",
            "German",
            "bullet points",
        ),
    ] {
        crate::polish::add_app_rule(apps, id, name);
        let rule = apps.last_mut().unwrap();
        rule.style = style.into();
        rule.translate = lang.into();
        rule.instructions = how.into();
    }
    if let Ok(mut running) = app.polish_ui.running.lock() {
        *running = vec![
            ("Linear".into(), "com.linear".into()),
            ("Mail".into(), "com.apple.mail".into()),
            ("Obsidian".into(), "md.obsidian".into()),
            ("Slack".into(), "com.tinyspeck.slackmacgap".into()),
        ];
    }
    app.polish_ui.sel = 9;
    app.polish_ui.list_focus = true;
    app.polish_ui.list_sel[2] = 1;
    app.polish_ui.input = Some(polish_ui::ListInput {
        kind: ListKind::Apps,
        what: InputFor::App,
        text: "Obs".into(),
    });
    app
}

pub fn setup(theme: &str, step: Step) -> App {
    let mut app = app(theme);
    let mut ob = Onboard::new();
    ob.step = step;
    ob.sel = match step {
        Step::Engine => 1,
        Step::Mic => 1,
        _ => 0,
    };
    if step == Step::Mic {
        ob.mic_ok = true;
        app.staged = Some(Staged {
            device: "USB microphone".into(),
            labels: vec!["mic"],
        });
        speak(&mut app, 8.0);
    }
    app.onboard = Some(ob);
    app.screen = Screen::Onboard;
    app
}

pub fn help(theme: &str) -> App {
    let mut app = recording(theme, VizMode::Waterfall);
    app.help = true;
    app
}
