//! The windows in the README: smaller than a real one, so the words can be
//! read on a phone, and each in colours of its own.

use crate::app::demo::{self, Talker, TICK_SECS};
use crate::app::meeting::Phase;
use crate::app::{App, Screen, Staged, VizMode};
use crate::{config, history, ui};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::time::Duration;
use wrat_core::live::LiveText;
use wrat_core::meeting::LiveLine;
use wrat_core::segments::Speaker;

const MIC: &str = "USB microphone";

/// The animation's window.
pub const TAKE: (u16, u16) = (84, 22);

/// Name, columns, rows, window.
pub type Shot = (String, u16, u16, Box<dyn Fn() -> App>);

pub fn shots() -> Vec<Shot> {
    let mut shots: Vec<Shot> = vec![
        ("readme-hero".into(), 84, 25, Box::new(hero)),
        ("readme-meeting".into(), 78, 22, Box::new(meeting)),
        ("readme-history".into(), 88, 17, Box::new(search)),
    ];
    // Every view, each in a theme of its own.
    for (theme, view) in [
        ("spectrum", VizMode::Waterfall),
        ("aurora", VizMode::Ridge),
        ("synthwave", VizMode::Bars),
        ("magma", VizMode::Rings),
        ("moss", VizMode::Duo),
        ("rose", VizMode::Lissa),
        ("citrus", VizMode::Matrix),
        ("ice", VizMode::Swarm),
        ("ember", VizMode::Flame),
        ("custom", VizMode::Plasma),
        ("graphite", VizMode::Warp),
        ("paper", VizMode::Scope),
    ] {
        shots.push((
            format!("wall-{}-{theme}", view.name()),
            60,
            20,
            Box::new(move || spoken(theme, view, 60, 20)),
        ));
    }
    shots
}

/// Sixteen seconds of a take, drawn as it goes: some views (flame) build up
/// from one frame to the next.
fn spoken(theme: &str, view: VizMode, w: u16, h: u16) -> App {
    let mut app = plain(demo::recording_custom(theme, view));
    app.live_text = LiveText::default();
    let mut talker = Talker::new(17.0);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    for k in 0..(16.0 / TICK_SECS) as usize {
        talker.tick(&mut app, 1);
        app.rec_seconds = k as f32 * TICK_SECS;
        term.draw(|f| ui::draw(f, &mut app)).unwrap();
    }
    app
}

/// The built-in engine and a microphone without a brand.
fn plain(mut app: App) -> App {
    app.cfg.engine = "whispercpp".into();
    app.cfg.models.insert("whispercpp".into(), "base".into());
    app.cfg.device = Some(MIC.into());
    if let Some(staged) = &mut app.staged {
        staged.device = MIC.into();
    }
    app
}

fn words(settled: &str, tentative: &str) -> LiveText {
    LiveText {
        settled: settled.into(),
        tentative: tentative.into(),
    }
}

fn hero() -> App {
    let mut app = plain(demo::recording("synthwave", VizMode::Ridge));
    app.live_text = words(
        "The tomatoes go out after the last frost. Last year I planted them in April, because \
         the sun was shining,",
        "and by the weekend I had very expensive compost",
    );
    app
}

fn meeting() -> App {
    use Speaker::{Others, You};
    let said = [
        (
            1684.0,
            Others,
            "Next is the coffee machine. It makes a noise.",
        ),
        (1690.0, You, "It has made that noise since March."),
        (
            1694.0,
            Others,
            "Then it has started to make a second noise.",
        ),
        (1701.0, You, "I'll call the repair people this afternoon."),
        (1706.0, Others, "Do we get a spare one until it's back?"),
        (
            1711.0,
            You,
            "I'll ask. If not, there is a kettle in the cellar.",
        ),
        (
            1718.0,
            Others,
            "Nobody wants to go back to the kettle, so let's say",
        ),
    ];
    let mut app = plain(demo::meeting("ember", Phase::Recording));
    app.meeting.elapsed = Duration::from_secs(1722);
    app.meeting.lines = said
        .iter()
        .enumerate()
        .map(|(i, (at, speaker, text))| LiveLine {
            speaker: *speaker,
            text: text.to_string(),
            at: *at,
            settled: i + 1 != said.len(),
        })
        .collect();
    app
}

/// Newest first, ages in seconds.
const TAKES: [(u64, &str); 9] = [
    (400, "Tell the neighbours the parcel is with us, and that it is heavier than it looks."),
    (6_000, "Shopping: oat milk, two lemons, basil, coffee, and something for dinner on Friday."),
    (15_000, "The plumber comes on Thursday between eight and four, so one of us works from the kitchen."),
    (90_000, "Recipe: less salt in the dough next time, and let it rest an hour longer before shaping."),
    (180_000, "Idea for a story: a detective who solves cases by listening to old voicemails."),
    (260_000, "The plumber says the pipe is older than the house. He would not explain how."),
    (420_000, "Saturday: up to the lake if the weather holds, otherwise the museum."),
    (700_000, "Ask the plumber for the invoice again, politely this time."),
    (900_000, "The label with the router password is under the modem, not on the box."),
];

fn search() -> App {
    let mut app = plain(demo::history("aurora", ""));
    let now = wrat_core::search::now();
    app.set_history(
        TAKES
            .iter()
            .map(|(age, text)| history::Entry {
                before: None,
                text: text.to_string(),
                timestamp: now - age,
                engine: "whispercpp".into(),
                model: "base".into(),
                raw: None,
                audio: None,
            })
            .collect(),
    );
    app.history_query = "plumbr".into();
    app.run_history_search();
    app.history_sel = 1;
    app
}

/// What is said in the animation. The phrases end where a speaker breathes.
const SAID: [&str; 8] = [
    "Three things for Saturday.",
    "New line.",
    "The tent is behind the paint.",
    "Scratch that.",
    "The tent is behind the ladder.",
    "New line.",
    "Bring a second stove.",
    "And if it rains, we go anyway.",
];

/// A take from the first word to the transcript, `each` called for every
/// tick of it.
pub fn take(mut each: impl FnMut(&mut App)) {
    /// Seconds a word takes, and the breath after a phrase.
    const WORD: f32 = 0.3;
    const BREATH: f32 = 0.35;
    /// How often the phrase being said is heard again.
    const PASS: f32 = 0.6;

    let mut app = plain(demo::recording_live("spectrum", VizMode::Bars));
    // When each word has been said, and whether it ends its phrase.
    let mut said: Vec<(f32, &str, bool)> = Vec::new();
    let mut t = 0.4;
    for phrase in SAID {
        let words: Vec<&str> = phrase.split(' ').collect();
        for (i, word) in words.iter().enumerate() {
            t += WORD;
            said.push((t, word, i + 1 == words.len()));
        }
        t += BREATH;
    }
    let seconds = t + 0.2;
    let mut talker = Talker::new(seconds + 1.0);
    // Room for the words before the first one.
    app.live_text.tentative = " ".into();
    let ticks = (seconds / TICK_SECS) as usize;
    let mut heard = 0.0;
    for k in 0..ticks {
        let now = (k + 1) as f32 * TICK_SECS;
        talker.tick(&mut app, 1);
        app.rec_seconds = now;
        if now - heard >= PASS {
            heard = now;
            let here = said.iter().take_while(|w| w.0 <= now).count();
            let done = said[..here].iter().rposition(|w| w.2).map_or(0, |i| i + 1);
            let join =
                |w: &[(f32, &str, bool)]| w.iter().map(|w| w.1).collect::<Vec<_>>().join(" ");
            app.live_text = words(&join(&said[..done]), &join(&said[done..here]));
            if app.live_text.is_empty() {
                app.live_text.tentative = " ".into();
            }
        }
        each(&mut app);
    }

    let raw = SAID.join(" ");
    app.staged = None;
    app.screen = Screen::Transcribing;
    for k in 0..21 {
        // By the animation's clock: drawing takes longer than showing.
        let waited = Duration::from_secs_f32(k as f32 * TICK_SECS);
        app.transcribe_started = std::time::Instant::now().checked_sub(waited);
        each(&mut app);
    }
    app.screen = Screen::Result;
    app.transcribe_took = Some(Duration::from_millis(700));
    app.transcript = Some(wrat_core::commands::apply(&raw, &config::Commands::default()).text);
    app.raw_transcript = Some(raw);
    for _ in 0..90 {
        each(&mut app);
    }
}
