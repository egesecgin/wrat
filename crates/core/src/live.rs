//! The words while you are still talking. A thread of its own listens along
//! with the take and runs a small speech model over the last few seconds, on
//! this machine whatever engine the take uses. It is only for looking at: the
//! finished transcript comes from the take's own engine and never from here.
//!
//! A phrase that has ended (a short silence, or ten seconds without one) is
//! transcribed once more and kept as settled; the phrase being said is done
//! again every 0.7 s as tentative. There is one thread and no queue, so a slow
//! machine gets fewer passes instead of a backlog.

use crate::audio::{Capture, Tap};
use crate::config::Config;
use crate::engine::quick::{self, Ear, Quick};
use crate::pauses::{self, Vad, FRAME};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What has been said so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveText {
    /// Phrases that have ended. Only ever added to.
    pub settled: String,
    /// The phrase being said, which may still change. Draw it dimmer.
    pub tentative: String,
}

impl LiveText {
    pub fn is_empty(&self) -> bool {
        self.settled.is_empty() && self.tentative.is_empty()
    }
}

/// Whether live words can run with these settings: a fast engine is on this
/// machine and has the language. Otherwise one plain sentence for a settings
/// row. Does not look at `Config::live_words`.
pub fn available(cfg: &Config) -> Result<(), String> {
    if quick::choose(cfg).is_some() {
        return Ok(());
    }
    Err(match cfg.language.as_deref() {
        Some(lang) if lang != "en" => format!(
            "Live words need a small Whisper model for all languages (tiny or base) to show \"{lang}\"."
        ),
        _ if cfg!(all(target_os = "macos", target_arch = "aarch64")) => {
            "Live words need Whistle, or the tiny or base Whisper model.".into()
        }
        _ => "Live words need the tiny or base Whisper model.".into(),
    })
}

struct Shared {
    text: Mutex<LiveText>,
    revision: AtomicU64,
    stop: AtomicBool,
}

impl Shared {
    fn set(&self, change: impl FnOnce(&mut LiveText)) {
        if self.stop.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut text) = self.text.lock() {
            let before = text.clone();
            change(&mut text);
            if *text != before {
                self.revision.fetch_add(1, Ordering::Release);
            }
        }
    }
}

/// Live words for one take. Dropping it stops it.
pub struct Live {
    shared: Arc<Shared>,
}

impl Live {
    /// Listen along with `capture`. None when they are turned off or nothing
    /// here can run them (see `available`). Returns at once: the model loads
    /// on the other thread.
    pub fn start(cfg: &Config, capture: &Capture) -> Option<Live> {
        if !cfg.live_words {
            return None;
        }
        let quick = quick::choose(cfg)?;
        Some(Live::over(quick, cfg.language.clone(), capture.listen()))
    }

    fn over(quick: Quick, language: Option<String>, tap: Tap) -> Live {
        let shared = Arc::new(Shared {
            text: Mutex::new(LiveText::default()),
            revision: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        });
        let worker = shared.clone();
        let _ = std::thread::Builder::new()
            .name("wrat-live".into())
            .spawn(move || {
                let mut ear = Ear::new(quick, language);
                listen(&worker, &tap, |samples| ear.hear(samples, &worker.stop));
            });
        Live { shared }
    }

    /// Goes up whenever the words change: compare it every frame and call
    /// `text` only when it moved.
    pub fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::Acquire)
    }

    pub fn text(&self) -> LiveText {
        self.shared
            .text
            .lock()
            .map(|t| t.clone())
            .unwrap_or_default()
    }

    /// Stop. Returns at once; the thread is gone a few milliseconds later,
    /// and the words stay as they are.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop();
    }
}

/// How often the phrase in progress is transcribed again, at most.
const EVERY: Duration = Duration::from_millis(700);
/// Speech in a phrase before it is worth a pass.
const LEAST_VOICED: usize = pauses::frames(500);

fn listen(shared: &Shared, tap: &Tap, mut hear: impl FnMut(&[f32]) -> Result<String, String>) {
    let mut phrases = Phrases::new();
    let mut words = Words::default();
    let mut next = Instant::now();
    let mut heard_at = 0usize;
    let mut failures = 0;
    while !shared.stop.load(Ordering::Relaxed) {
        let fresh: Vec<f32> = match tap.lock() {
            Ok(mut t) => t.drain(..).collect(),
            Err(_) => return,
        };
        let mut done = Vec::new();
        phrases.feed(&fresh, &mut done);
        for phrase in done {
            if shared.stop.load(Ordering::Relaxed) {
                return;
            }
            match hear(&lifted(&phrase.samples)) {
                Ok(text) => {
                    let text = if phrase.cut { unfinished(&text) } else { &text };
                    shared.set(|t| {
                        if !text.is_empty() {
                            if !t.settled.is_empty() {
                                t.settled.push(' ');
                            }
                            t.settled.push_str(text);
                        }
                        t.tentative.clear();
                    });
                    failures = 0;
                }
                Err(_) => failures += 1,
            }
            words = Words::default();
            heard_at = 0;
        }
        // Only when there is more speech than last time: a pause does not
        // change what was said before it.
        if phrases.voiced >= LEAST_VOICED && phrases.voiced > heard_at && Instant::now() >= next {
            heard_at = phrases.voiced;
            let started = Instant::now();
            match hear(&lifted(&phrases.phrase)) {
                Ok(text) => {
                    let shown = words.next(unfinished(&text));
                    shared.set(|t| t.tentative = shown);
                    failures = 0;
                }
                Err(_) => failures += 1,
            }
            // At most half the time is spent on this: a machine that
            // takes a second for a pass gets one every two.
            next = started + EVERY.max(started.elapsed() * 2);
        }
        // A model that cannot run now will not run in a second either.
        if failures >= 3 {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Quiet speech brought up to where the models expect it, as the take's own
/// file is (`audio::lift_quiet_take`).
fn lifted(samples: &[f32]) -> Vec<f32> {
    let peak = samples.iter().fold(0.0f32, |p, s| p.max(s.abs()));
    let gain = if (0.003..0.45).contains(&peak) {
        (0.7 / peak).min(12.0)
    } else {
        1.0
    };
    samples.iter().map(|s| s * gain).collect()
}

/// Every engine ends what it is given with a full stop. A phrase cut in the
/// middle of a sentence has none.
pub(crate) fn unfinished(text: &str) -> &str {
    text.strip_suffix('.')
        .filter(|t| !t.ends_with('.'))
        .unwrap_or(text)
}

// ── cutting at pauses ───────────────────────────────────────────────────────

struct Phrase {
    samples: Vec<f32>,
    /// It was still going when it reached the longest a phrase gets.
    cut: bool,
}

/// Silence that ends a phrase.
const PAUSE: usize = pauses::frames(600);
/// Kept before the first word and after the last, so neither is clipped.
const LEAD: usize = pauses::frames(300);
/// The longest a phrase gets before it is cut at its quietest place.
const LONGEST: usize = pauses::frames(10_000);

/// Sorts what comes in into phrases, dropping the silence between them.
struct Phrases {
    vad: Vad,
    /// Less than a frame, waiting for the rest of it.
    held: Vec<f32>,
    phrase: Vec<f32>,
    /// Loudness and speech for each frame of `phrase`.
    loud: Vec<(f32, bool)>,
    /// Frames of speech in `phrase`.
    voiced: usize,
    quiet: usize,
}

impl Phrases {
    fn new() -> Phrases {
        Phrases {
            vad: Vad::new(),
            held: Vec::new(),
            phrase: Vec::new(),
            loud: Vec::new(),
            voiced: 0,
            quiet: 0,
        }
    }

    /// Take in some samples; phrases that ended in them go to `done`.
    fn feed(&mut self, samples: &[f32], done: &mut Vec<Phrase>) {
        self.held.extend_from_slice(samples);
        let whole = self.held.len() / FRAME * FRAME;
        let held = std::mem::take(&mut self.held);
        self.held = held[whole..].to_vec();
        for frame in held[..whole].chunks_exact(FRAME) {
            let (loud, speech) = self.vad.hear(frame);
            self.phrase.extend_from_slice(frame);
            self.loud.push((loud, speech));
            if speech {
                self.voiced += 1;
                self.quiet = 0;
            } else {
                self.quiet += 1;
            }
            if self.voiced < 3 && self.quiet > LEAD {
                // Nobody has started yet (a click is not a start): keep only
                // the run-up to a first word.
                let extra = self.loud.len() - LEAD;
                self.phrase.drain(..extra * FRAME);
                self.loud.drain(..extra);
                self.voiced = self.loud.iter().filter(|(_, s)| *s).count();
            } else if self.quiet >= PAUSE {
                let keep = self.loud.len() - (self.quiet - LEAD);
                self.cut_at(keep, false, done);
            } else if self.loud.len() >= LONGEST {
                let loud: Vec<f32> = self.loud.iter().map(|(l, _)| *l).collect();
                let at = pauses::quietest(&loud, LONGEST * 6 / 10, LONGEST - LEAD);
                self.cut_at(at, true, done);
            }
        }
    }

    /// End the phrase after `frames`; what follows starts the next one.
    fn cut_at(&mut self, frames: usize, cut: bool, done: &mut Vec<Phrase>) {
        let rest = self.phrase.split_off(frames * FRAME);
        let loud = self.loud.split_off(frames);
        let samples = std::mem::replace(&mut self.phrase, rest);
        let voiced = std::mem::replace(&mut self.loud, loud)
            .iter()
            .filter(|(_, s)| *s)
            .count();
        self.voiced = self.loud.iter().filter(|(_, s)| *s).count();
        self.quiet = self.loud.iter().rev().take_while(|(_, s)| !s).count();
        // A cough or a chair is not a phrase; a model would hear words in it.
        if voiced >= pauses::frames(120) {
            done.push(Phrase { samples, cut });
        }
    }
}

// ── keeping words where they are ────────────────────────────────────────────

/// The words of the phrase in progress. Two passes in a row agreeing on a
/// word makes it stay, so the line grows at its end instead of being
/// rewritten from the start by every pass.
#[derive(Default)]
struct Words {
    /// Words that stay.
    kept: Vec<String>,
    /// The pass before this one.
    last: Vec<String>,
    shown: String,
}

impl Words {
    /// The text to show after a pass that heard `text`.
    fn next(&mut self, text: &str) -> String {
        let now: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        // A pass that heard nothing in a phrase that had words is a bad one.
        if now.is_empty() {
            return self.shown.clone();
        }
        let from = self.resume(&now);
        self.shown = self
            .kept
            .iter()
            .chain(&now[from..])
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let agreed = now
            .iter()
            .zip(&self.last)
            .take_while(|(a, b)| same(a, b))
            .count();
        // The last word of a pass is often half a word: it never stays.
        let upto = agreed.min(now.len() - 1);
        if upto > from {
            self.kept.extend_from_slice(&now[from..upto]);
        }
        self.last = now;
        self.shown.clone()
    }

    /// Where in `now` the words after the kept ones start: past the last kept
    /// word, looked for a little either side of where it was, since a pass can
    /// hear one word more or less before it.
    fn resume(&self, now: &[String]) -> usize {
        let n = self.kept.len();
        let Some(last) = self.kept.last() else {
            return 0;
        };
        [0isize, 1, -1, 2, -2]
            .iter()
            .filter_map(|d| n.checked_add_signed(*d))
            .find(|i| *i > 0 && now.get(i - 1).is_some_and(|w| same(w, last)))
            .unwrap_or(n)
            .min(now.len())
    }
}

/// The same word, whatever its case and punctuation.
fn same(a: &str, b: &str) -> bool {
    let bare = |w: &str| {
        w.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    bare(a) == bare(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::RECORD_RATE;
    use crate::pauses::tests::{hush, voice};

    fn run(parts: &[Vec<f32>]) -> (Vec<Phrase>, Phrases) {
        let mut phrases = Phrases::new();
        let mut done = Vec::new();
        // In pieces of an odd size, as a device delivers them.
        for piece in parts.concat().chunks(701) {
            phrases.feed(piece, &mut done);
        }
        (done, phrases)
    }

    #[test]
    fn a_phrase_ends_at_a_pause_and_silence_is_dropped() {
        let (done, left) = run(&[
            hush(3000),
            voice(1500),
            hush(300),
            voice(1000),
            hush(2000),
            voice(800),
        ]);
        assert_eq!(done.len(), 1, "a short breath does not end a phrase");
        let secs = done[0].samples.len() as f32 / RECORD_RATE as f32;
        assert!((3.0..3.7).contains(&secs), "{secs}");
        assert!(!done[0].cut);
        assert!(left.voiced > 30, "the next one is under way");
        // Silence alone, or a click in it, is nothing.
        let (done, left) = run(&[hush(5000), voice(30), hush(5000)]);
        assert!(done.is_empty() && left.voiced < 3);
        assert!(left.phrase.len() <= LONGEST * FRAME / 10);
    }

    #[test]
    fn a_phrase_without_a_pause_is_cut_at_its_quietest() {
        let (done, _) = run(&[voice(8000), hush(120), voice(9000), hush(1000)]);
        assert!(done.len() >= 2);
        assert!(done[0].cut);
        let secs = done[0].samples.len() as f32 / RECORD_RATE as f32;
        assert!((7.9..8.3).contains(&secs), "cut at the breath: {secs}");
        assert!(!done.last().unwrap().cut);
    }

    #[test]
    fn words_stay_where_they_are() {
        let mut w = Words::default();
        assert_eq!(w.next("The library"), "The library");
        assert_eq!(w.next("The library opens at"), "The library opens at");
        // The first word was agreed on: a pass that hears it otherwise does
        // not rewrite it, and what follows still comes through.
        assert_eq!(
            w.next("A library opens at 9 in"),
            "The library opens at 9 in"
        );
        assert_eq!(
            w.next("The library opens at nine in the"),
            "The library opens at nine in the"
        );
        // One word more before the kept ones: found again, nothing doubled.
        let mut w = Words::default();
        w.next("we should go now");
        w.next("we should go now and");
        assert_eq!(w.kept, ["we", "should", "go", "now"]);
        assert_eq!(
            w.next("so we should go now and eat"),
            "we should go now and eat"
        );
        // Nothing heard: the words stand.
        assert_eq!(w.next(""), "we should go now and eat");
        // Shorter than what is kept: nothing to add, nothing taken away.
        assert_eq!(w.next("we should"), "we should go now");
    }

    #[test]
    fn a_cut_phrase_has_no_full_stop() {
        assert_eq!(unfinished("only leaves the."), "only leaves the");
        assert_eq!(unfinished("and then..."), "and then...");
        assert_eq!(unfinished("Is it?"), "Is it?");
    }

    /// The whole thread with a stand-in model: settled and tentative come out
    /// right, silence costs no pass, and stopping is quick.
    #[test]
    fn phrases_settle_and_the_last_one_is_tentative() {
        let tap = Tap::default();
        let shared = Arc::new(Shared {
            text: Default::default(),
            revision: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        });
        let passes = Arc::new(AtomicU64::new(0));
        let worker = {
            let (shared, tap, passes) = (shared.clone(), tap.clone(), passes.clone());
            std::thread::spawn(move || {
                listen(&shared, &tap, |s| {
                    passes.fetch_add(1, Ordering::Relaxed);
                    Ok(format!("{} s.", s.len() / RECORD_RATE as usize))
                })
            })
        };
        let wait = |what: &dyn Fn(&LiveText) -> bool| {
            for _ in 0..400 {
                if what(&shared.text.lock().unwrap()) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        };
        tap.lock().unwrap().extend(hush(2000));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(passes.load(Ordering::Relaxed), 0);
        tap.lock()
            .unwrap()
            .extend([voice(2000), hush(1000), voice(3000)].concat());
        assert!(wait(&|t| t.settled == "2 s." && t.tentative == "3 s"));
        assert!(shared.revision.load(Ordering::Relaxed) >= 2);
        tap.lock().unwrap().extend(hush(1000));
        assert!(wait(&|t| t.settled == "2 s. 3 s." && t.tentative.is_empty()));
        let t = Instant::now();
        shared.stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        assert!(t.elapsed() < Duration::from_millis(100));
    }

    #[cfg(unix)]
    fn cpu() -> f32 {
        [libc::RUSAGE_SELF, libc::RUSAGE_CHILDREN]
            .iter()
            .map(|who| {
                let mut u = std::mem::MaybeUninit::<libc::rusage>::zeroed();
                // SAFETY: getrusage fills the struct it is given.
                let u = unsafe {
                    libc::getrusage(*who, u.as_mut_ptr());
                    u.assume_init()
                };
                let secs = |t: libc::timeval| t.tv_sec as f32 + t.tv_usec as f32 / 1e6;
                secs(u.ru_utime) + secs(u.ru_stime)
            })
            .sum()
    }

    /// Real speech through the stand-in capture, in real time:
    /// `HOME=<scratch with a model> WRAT_TEST_WAV=<16 kHz wav> [WRAT_TEST_LANG=ja]
    /// cargo test -p wrat-core --release -- --ignored --nocapture live_words_from_a_real`.
    #[test]
    #[ignore]
    #[cfg(unix)]
    fn live_words_from_a_real_voice() {
        let Some(wav) = std::env::var_os("WRAT_TEST_WAV") else {
            return;
        };
        let mut voice: Vec<f32> = hound::WavReader::open(wav)
            .unwrap()
            .samples::<i16>()
            .map(|s| s.unwrap() as f32 / 32768.0)
            .collect();
        let secs = voice.len() as f32 / RECORD_RATE as f32 + 1.5;
        voice.extend(hush(60_000));
        let mut cfg = Config::default();
        cfg.language = std::env::var("WRAT_TEST_LANG").ok();
        let path = std::env::temp_dir().join(format!("wrat-live-{}.wav", std::process::id()));
        let capture = Capture::stand_in(&path, voice).unwrap();
        println!("engine: {:?}", quick::choose(&cfg));
        let (started, before) = (Instant::now(), cpu());
        let live = Live::start(&cfg, &capture).expect("a fast engine in this HOME");
        let mut seen = 0;
        while started.elapsed().as_secs_f32() < secs {
            if live.revision() != seen {
                seen = live.revision();
                let t = live.text();
                println!(
                    "{:5.2}  {} | {}",
                    started.elapsed().as_secs_f32(),
                    t.settled,
                    t.tentative
                );
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        let used = cpu() - before;
        let t = Instant::now();
        live.stop();
        while Arc::strong_count(&live.shared) > 1 {
            std::thread::sleep(Duration::from_micros(200));
        }
        println!("stopped in {:?}", t.elapsed());
        println!("cpu: {:.0}% of one core", used / secs * 100.0);
        assert!(!live.text().settled.is_empty() || cfg.language.is_some());
    }
}
