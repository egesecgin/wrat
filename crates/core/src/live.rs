//! The words while you are still talking. A thread of its own listens along
//! with the take and runs a small speech model over the last few seconds, on
//! this machine whatever engine the take uses. It is only for looking at: the
//! finished transcript comes from the take's own engine and never from here.
//!
//! A phrase that has ended (a short silence, or ten seconds without one) is
//! kept as settled; the phrase being said is done again about once a second as
//! tentative. This runs for as long as someone talks, on a battery too, so:
//! a pass leaves out the words that are certain already, where the engine
//! tells when each was said; the next one waits longer the more the last one
//! cost; and the pass at a breath, which is over the whole phrase, is the last
//! one if the phrase ends there.
//! There is one thread and no queue, so a slow machine gets fewer passes
//! instead of a backlog.

use crate::audio::{Capture, Tap, RECORD_RATE};
use crate::config::Config;
use crate::engine::quick::{self, Ear, Quick, Word};
use crate::meeting::without_echo;
use crate::pauses::{self, Vad, FRAME};
use crate::segments::{Segment, Speaker};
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
    fn add(&self, heard: &Heard) {
        self.set(|t| {
            if !heard.settled {
                t.tentative = heard.text.to_string();
                return;
            }
            if !heard.text.is_empty() {
                if !t.settled.is_empty() {
                    t.settled.push(' ');
                }
                t.settled.push_str(heard.text);
            }
            t.tentative.clear();
        });
    }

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
        Some(Live::over(
            quick,
            cfg.language.clone(),
            capture.shared.listen(0),
        ))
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
                step_back();
                let share = quick.share();
                let mut ear = Ear::new(quick, language);
                listen(
                    &worker.stop,
                    &[tap],
                    (EVERY, share),
                    |samples| ear.hear(samples, &worker.stop),
                    |heard| worker.add(&heard),
                );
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

    /// Stop. Returns at once; the thread is gone a moment later,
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

/// A line of a meeting while it runs, see `Meeting::lines`.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveLine {
    pub speaker: Speaker,
    pub text: String,
    /// Seconds into the recording.
    pub at: f64,
    /// False while it is being said and may still change. Draw it dimmer.
    pub settled: bool,
}

/// What was said on each track so far, the microphone first.
#[derive(Default)]
struct Said {
    settled: [Vec<Segment>; 2],
    tentative: [Option<Segment>; 2],
}

impl Said {
    fn add(&mut self, heard: &Heard) {
        let segment = (!heard.text.is_empty()).then(|| Segment {
            start: heard.start,
            end: heard.end,
            text: heard.text.to_string(),
            speaker: None,
        });
        if !heard.settled {
            self.tentative[heard.track] = segment;
            return;
        }
        self.tentative[heard.track] = None;
        self.settled[heard.track].extend(segment);
        // The same words can settle on either track first.
        let [mine, others] = &mut self.settled;
        let near = mine.partition_point(|m| m.end < heard.start - NEAR);
        let last = mine.split_off(near);
        mine.extend(without_echo(last, others));
    }

    fn lines(&self) -> Vec<LiveLine> {
        let [mine, others] = &self.settled;
        let [saying, theirs] = &self.tentative;
        let line = |s: &Segment, speaker, settled| LiveLine {
            speaker,
            text: s.text.clone(),
            at: s.start,
            settled,
        };
        let from = others.len().saturating_sub(20);
        let recent: Vec<Segment> = others[from..].iter().chain(theirs).cloned().collect();
        let near = mine.partition_point(|m| {
            let first = theirs.as_ref().map_or(f64::MAX, |t| t.start);
            m.end < first - NEAR
        });
        let last = without_echo(mine[near..].to_vec(), &recent);
        // Started along with a phrase of theirs, it is most likely that phrase
        // heard twice, and the two passes are not at the same word yet: wait.
        let along = |mine: &&Segment| {
            let after = |t: &Segment| (-0.3..1.5).contains(&(mine.start - t.start));
            theirs.as_ref().is_some_and(after)
        };
        let saying = saying.iter().filter(|s| !along(s)).cloned().collect();
        let saying = without_echo(saying, &recent);
        let mut lines: Vec<LiveLine> = mine[..near]
            .iter()
            .chain(&last)
            .map(|s| line(s, Speaker::You, true))
            .chain(others.iter().map(|s| line(s, Speaker::Others, true)))
            .chain(saying.iter().map(|s| line(s, Speaker::You, false)))
            .chain(theirs.iter().map(|s| line(s, Speaker::Others, false)))
            .collect();
        lines.sort_by(|a, b| a.at.total_cmp(&b.at));
        lines
    }
}

/// How far back, in seconds, one track can still echo the other.
const NEAR: f64 = 15.0;

/// The live words of a meeting, both tracks. Dropping it stops it.
pub(crate) struct LiveLines {
    said: Arc<Mutex<Said>>,
    revision: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl LiveLines {
    /// As `Live::start`, for a meeting.
    pub fn start(cfg: &Config, capture: &crate::audio::Shared) -> Option<LiveLines> {
        if !cfg.live_words {
            return None;
        }
        let quick = quick::choose(cfg)?;
        let share = quick.share();
        let mut ear = Ear::new(quick, cfg.language.clone());
        let taps = [capture.listen(0), capture.listen(1)];
        let (said, revision, stop) =
            <(Arc<Mutex<Said>>, Arc<AtomicU64>, Arc<AtomicBool>)>::default();
        let (to, changed, ended) = (said.clone(), revision.clone(), stop.clone());
        let worker = std::thread::Builder::new()
            .name("wrat-live".into())
            .spawn(move || {
                step_back();
                listen(
                    &ended,
                    &taps,
                    (EVERY_MEETING, share),
                    |samples| ear.hear(samples, &ended),
                    |heard| {
                        if ended.load(Ordering::Relaxed) {
                            return;
                        }
                        if let Ok(mut said) = to.lock() {
                            said.add(&heard);
                            changed.fetch_add(1, Ordering::Release);
                        }
                    },
                )
            })
            .ok();
        Some(LiveLines {
            said,
            revision,
            stop,
            worker,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn lines(&self) -> Vec<LiveLine> {
        self.said.lock().map(|s| s.lines()).unwrap_or_default()
    }

    /// False once it has given up, because the model does not run.
    pub fn running(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }
}

impl Drop for LiveLines {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// How often the phrase in progress is transcribed again, at most.
const EVERY: Duration = Duration::from_millis(700);
/// The same in a meeting, which goes on for an hour on a battery.
const EVERY_MEETING: Duration = Duration::from_millis(1200);
/// Speech in a phrase before it is worth a pass.
const LEAST_VOICED: usize = pauses::frames(500);

/// Silence after which the words so far are worth a pass at once: the phrase
/// may be over, and then this pass was its last.
const BREATH: usize = pauses::frames(400);

/// Let the app itself, and whatever else is in use, go first. On a Mac this
/// also means the cores that need less power.
fn step_back() {
    #[cfg(target_os = "macos")]
    // SAFETY: it changes the calling thread and nothing else.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

/// Processor time of the programs this one ran and waited for, where a pass
/// is one of those.
fn spent() -> Option<Duration> {
    #[cfg(target_os = "macos")]
    {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
        // SAFETY: getrusage fills the struct it is given.
        let usage = unsafe {
            libc::getrusage(libc::RUSAGE_CHILDREN, usage.as_mut_ptr());
            usage.assume_init()
        };
        let time = |t: libc::timeval| {
            Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64)
        };
        Some(time(usage.ru_utime) + time(usage.ru_stime))
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// What one pass made of a phrase.
struct Heard<'a> {
    /// Which of the taps.
    track: usize,
    /// Seconds into the recording.
    start: f64,
    end: f64,
    /// Can be empty for a phrase that has ended: it was a noise.
    text: &'a str,
    /// The phrase has ended.
    settled: bool,
}

/// One input being listened to.
struct Ongoing<'a> {
    tap: &'a Tap,
    phrases: Phrases,
    words: Words,
    /// Frames of speech there were at the last pass.
    heard_at: usize,
    /// The last pass was at a breath.
    breath: bool,
}

impl Ongoing<'_> {
    /// The words of a phrase that has ended, and those said after the place
    /// it was cut at.
    fn settle(
        &mut self,
        phrase: &Phrase,
        hear: &mut impl FnMut(&[f32]) -> Result<Vec<Word>, String>,
    ) -> Result<String, String> {
        let mut words = std::mem::take(&mut self.words);
        let heard_at = std::mem::take(&mut self.heard_at);
        if phrase.cut {
            self.words = words.split_off(phrase.samples.len() as f64 / RECORD_RATE as f64);
        } else if self.breath && heard_at == phrase.voiced && !words.is_empty() {
            return Ok(words.text());
        }
        let mut whole = Words::default();
        whole.next(hear(&lifted(&phrase.samples))?, 0.0);
        Ok(whole.text())
    }
}

/// Turn what comes in on `taps` into words until `stop`. With two of them the
/// passes take turns, so two people talking cost no more than one. A pass
/// runs every `pace.0` at most, and passes take no more than `pace.1` of the
/// time.
fn listen(
    stop: &AtomicBool,
    taps: &[Tap],
    pace: (Duration, f32),
    mut hear: impl FnMut(&[f32]) -> Result<Vec<Word>, String>,
    mut say: impl FnMut(Heard),
) {
    let mut inputs: Vec<Ongoing> = taps
        .iter()
        .map(|tap| Ongoing {
            tap,
            phrases: Phrases::new(),
            words: Words::default(),
            heard_at: 0,
            breath: false,
        })
        .collect();
    // System audio first: the microphone may only be hearing it again.
    let mut turn = taps.len() - 1;
    let mut next = Instant::now();
    let mut failures = 0;
    let mut worked = false;
    while !stop.load(Ordering::Relaxed) {
        for (track, input) in inputs.iter_mut().enumerate().rev() {
            let (start, fresh) = match input.tap.lock() {
                Ok(mut t) => t.take(),
                Err(_) => return,
            };
            let mut done = Vec::new();
            input.phrases.feed(start, &fresh, &mut done);
            for phrase in done {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                // After an error the words of the last pass are what there is.
                let shown = input.words.text();
                let heard = input.settle(&phrase, &mut hear);
                failures = if heard.is_ok() { 0 } else { failures + 1 };
                worked |= heard.is_ok();
                let text = heard.unwrap_or(shown);
                say(Heard {
                    track,
                    start: phrase.start,
                    end: phrase.end,
                    text: if phrase.cut { unfinished(&text) } else { &text },
                    settled: true,
                });
                if !input.words.is_empty() {
                    let (start, end) = input.phrases.span();
                    say(Heard {
                        track,
                        start,
                        end,
                        text: unfinished(&input.words.text()),
                        settled: false,
                    });
                }
            }
        }
        // Only when there is more speech than last time: a pause does not
        // change what was said before it.
        let in_time = Instant::now() >= next;
        let ready = |i: &Ongoing| {
            let voiced = i.phrases.voiced;
            let new = voiced >= LEAST_VOICED && voiced > i.heard_at;
            new && (in_time || i.phrases.quiet >= BREATH)
        };
        let due = (0..inputs.len())
            .map(|i| (turn + i) % inputs.len())
            .find(|i| ready(&inputs[*i]));
        if let Some(track) = due {
            turn = track + 1;
            let input = &mut inputs[track];
            input.heard_at = input.phrases.voiced;
            input.breath = input.phrases.quiet >= BREATH;
            if input.breath {
                input.words.start_over();
            }
            let (started, before) = (Instant::now(), spent());
            let window = &input.phrases.phrase[input.words.window()..];
            let secs = window.len() as f64 / RECORD_RATE as f64;
            match hear(&lifted(window)) {
                Ok(words) => {
                    input.words.next(words, secs);
                    let (start, end) = input.phrases.span();
                    say(Heard {
                        track,
                        start,
                        end,
                        text: unfinished(&input.words.text()),
                        settled: false,
                    });
                    failures = 0;
                    worked = true;
                }
                Err(_) => failures += 1,
            }
            // By the processor and not the clock: on a busy machine a pass
            // takes long without costing more, and waiting even longer after
            // it would leave the words behind. Never more than half the time.
            let took = started.elapsed();
            // The pass at a breath is not counted: the phrase needs one that
            // is over all of it anyway.
            let cost = match input.breath {
                true => Duration::ZERO,
                false => before.zip(spent()).map_or(took, |(a, b)| b - a),
            };
            next = started + pace.0.max(took * 2).max(cost.div_f32(pace.1));
        }
        if failures >= 3 {
            // A model that never ran will not run in a second either. One
            // that did gets another try: a meeting is long.
            if !worked {
                return;
            }
            let again = Instant::now() + Duration::from_secs(20);
            while Instant::now() < again && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
            }
            failures = 0;
        }
        std::thread::sleep(Duration::from_millis(30));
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
    /// First to last word, in seconds into the recording.
    start: f64,
    end: f64,
    /// It was still going when it reached the longest a phrase gets.
    cut: bool,
    /// Frames of speech in it.
    voiced: usize,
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
    /// Where `phrase` ends in the recording, in samples.
    at: u64,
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
            at: 0,
        }
    }

    /// First to last word of the phrase in progress, in seconds.
    fn span(&self) -> (f64, f64) {
        let first = self.at - (self.loud.len() * FRAME) as u64;
        let secs = |frames: usize| (first + (frames * FRAME) as u64) as f64 / RECORD_RATE as f64;
        let from = self.loud.iter().position(|(_, s)| *s).unwrap_or(0);
        (secs(from), secs(self.loud.len() - self.quiet))
    }

    /// Take in some samples, the first of them `start` samples into the
    /// recording; phrases that ended in them go to `done`.
    fn feed(&mut self, start: u64, samples: &[f32], done: &mut Vec<Phrase>) {
        // Some may have been missed since last time.
        self.at = (start.saturating_sub(self.held.len() as u64)).max(self.at);
        self.held.extend_from_slice(samples);
        let whole = self.held.len() / FRAME * FRAME;
        let held = std::mem::take(&mut self.held);
        self.held = held[whole..].to_vec();
        for frame in held.as_chunks::<FRAME>().0 {
            let (loud, speech) = self.vad.hear(frame);
            self.phrase.extend_from_slice(frame);
            self.at += FRAME as u64;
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
        let end = self.at;
        let rest = self.phrase.split_off(frames * FRAME);
        let loud = self.loud.split_off(frames);
        self.at -= rest.len() as u64;
        self.quiet = self.loud.iter().rev().take_while(|(_, s)| !s).count();
        let (start, until) = self.span();
        self.at = end;
        let samples = std::mem::replace(&mut self.phrase, rest);
        let voiced = std::mem::replace(&mut self.loud, loud)
            .iter()
            .filter(|(_, s)| *s)
            .count();
        self.voiced = self.loud.iter().filter(|(_, s)| *s).count();
        self.quiet = self.loud.iter().rev().take_while(|(_, s)| !s).count();
        // A cough or a chair is not a phrase; a model would hear words in it.
        if voiced >= pauses::frames(120) {
            done.push(Phrase {
                samples,
                start,
                end: until,
                cut,
                voiced,
            });
        }
    }
}

// ── keeping words where they are ────────────────────────────────────────────

/// The words of the phrase in progress. Two passes in a row agreeing on a
/// word makes it stay, and so does being well past it, so the line grows at
/// its end instead of being rewritten from the start by every pass. Times are
/// in seconds into the phrase.
#[derive(Default)]
struct Words {
    /// Words that stay.
    kept: Vec<Word>,
    /// How many of those are before the window: what the next pass is given.
    before: usize,
    /// Where the window starts.
    from: f64,
    /// The rest of what the last pass heard.
    last: Vec<Word>,
    /// How far into the phrase the last pass went.
    upto: f64,
}

/// A word this many seconds from the end of a pass will not come out
/// differently when more is heard after it.
const SURE: f64 = 0.7;

impl Words {
    fn is_empty(&self) -> bool {
        self.kept.is_empty() && self.last.is_empty()
    }

    fn text(&self) -> String {
        let words = self.kept.iter().chain(&self.last);
        words.map(|w| &*w.text).collect::<Vec<_>>().join(" ")
    }

    /// The sample of the phrase the next pass starts from: a word that stays,
    /// to find the place by.
    fn window(&self) -> usize {
        (self.from * RECORD_RATE as f64) as usize
    }

    /// Take in a pass over the `secs` from the start of the window.
    fn next(&mut self, now: Vec<Word>, secs: f64) {
        self.upto = self.from + secs;
        // A pass that heard nothing in a phrase that had words is a bad one.
        if now.is_empty() {
            return;
        }
        let mut rest = self.after_kept(now);
        let agreed = rest
            .iter()
            .zip(&self.last)
            .take_while(|(a, b)| same(&a.text, &b.text))
            .count();
        let sure = self.upto - SURE;
        let past = |w: &&Word| w.time.is_some_and(|(_, end)| end < sure);
        let past = rest.iter().take_while(past).count();
        // The last word of a pass is often half a word: it never stays.
        let stay = agreed.max(past).min(rest.len().saturating_sub(1));
        self.last = rest.split_off(stay);
        self.kept.extend(rest);
        // Move the window up to the last word that stays.
        if let Some((start, _)) = self.kept.last().and_then(|w| w.time) {
            self.before = self.kept.len() - 1;
            self.from = (start - 0.1).max(self.from);
        }
    }

    /// Have the next pass go over the whole phrase, and believe it.
    fn start_over(&mut self) {
        self.kept.append(&mut self.last);
        self.last = std::mem::take(&mut self.kept);
        self.before = 0;
        self.from = 0.0;
    }

    /// The words after the kept ones: past the last kept word, looked for a
    /// little either side of where it was, since a pass can hear one word more
    /// or less before it.
    fn after_kept(&self, mut now: Vec<Word>) -> Vec<Word> {
        for (start, end) in now.iter_mut().filter_map(|w| w.time.as_mut()) {
            *start += self.from;
            *end += self.from;
        }
        let n = self.kept.len() - self.before;
        let Some(last) = self.kept.last() else {
            return now;
        };
        let at = [0isize, 1, -1, 2, -2]
            .iter()
            .filter_map(|d| n.checked_add_signed(*d))
            .find(|i| *i > 0 && now.get(i - 1).is_some_and(|w| same(&w.text, &last.text)))
            .unwrap_or(n)
            .min(now.len());
        now.split_off(at)
    }

    /// Leave the words said before `at` and return the others, timed from
    /// there. Without times there is no telling, and none are returned.
    fn split_off(&mut self, at: f64) -> Words {
        let later = |w: &Word| w.time.is_some_and(|(start, end)| (start + end) / 2.0 >= at);
        let kept = self.kept.iter().position(later).unwrap_or(self.kept.len());
        let last = self.last.iter().position(later).unwrap_or(self.last.len());
        let mut after = self.kept.split_off(kept);
        after.extend(self.last.split_off(last));
        for (start, end) in after.iter_mut().filter_map(|w| w.time.as_mut()) {
            *start = (*start - at).max(0.0);
            *end -= at;
        }
        if self.kept.len() <= self.before {
            // The window started after the cut.
            self.before = self.kept.len().saturating_sub(1);
            let last = self.kept.last().and_then(|w| w.time);
            self.from = last.map_or(0.0, |(start, _)| (start - 0.1).max(0.0));
        }
        Words {
            last: after,
            ..Words::default()
        }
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
    use crate::pauses::tests::{hush, voice};

    fn run(parts: &[Vec<f32>]) -> (Vec<Phrase>, Phrases) {
        let mut phrases = Phrases::new();
        let mut done = Vec::new();
        let mut at = 0;
        // In pieces of an odd size, as a device delivers them.
        for piece in parts.concat().chunks(701) {
            phrases.feed(at, piece, &mut done);
            at += piece.len() as u64;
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
        assert!((done[0].start - 3.0).abs() < 0.1, "{}", done[0].start);
        assert!((done[0].end - 5.8).abs() < 0.1, "{}", done[0].end);
        assert!((left.span().0 - 7.8).abs() < 0.1, "{:?}", left.span());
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
        struct Shown(Words);
        impl Shown {
            fn next(&mut self, text: &str) -> String {
                self.0.next(quick::words(text), 1.0);
                self.0.text()
            }
        }
        let mut w = Shown(Words::default());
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
        let mut w = Shown(Words::default());
        w.next("we should go now");
        w.next("we should go now and");
        assert_eq!(w.0.kept, quick::words("we should go now"));
        assert_eq!(
            w.next("so we should go now and eat"),
            "we should go now and eat"
        );
        // Nothing heard: the words stand.
        assert_eq!(w.next(""), "we should go now and eat");
        // Shorter than what is kept: nothing to add, nothing taken away.
        assert_eq!(w.next("we should"), "we should go now and");
    }

    /// `words`, half a second each, the first at `from`.
    fn timed(words: &str, from: f64) -> Vec<Word> {
        let mut words = quick::words(words);
        for (i, w) in words.iter_mut().enumerate() {
            let start = from + i as f64 * 0.5;
            w.time = Some((start, start + 0.5));
        }
        words
    }

    #[test]
    fn a_pass_leaves_out_the_words_that_are_certain() {
        let mut w = Words::default();
        w.next(timed("we go on until the", 0.0), 2.5);
        // "on" ends 1 s before the end, "until" half a second.
        assert_eq!((w.kept.len(), w.last.len()), (3, 2));
        assert_eq!(w.window(), (0.9 * RECORD_RATE as f64) as usize);
        // The next one starts at "on", and is timed from there.
        w.next(timed("on until the end of", 0.1), 2.6);
        assert_eq!(w.text(), "we go on until the end of");
        assert_eq!(w.kept.last().unwrap().text, "the");
        let time = w.kept.last().unwrap().time.unwrap();
        assert!((time.0 - 2.0).abs() < 0.01, "{time:?}");
        w.next(timed("the end of May.", 0.1), 2.0);
        assert_eq!(w.text(), "we go on until the end of May.");
        // Cut in the middle: every word is on one side.
        let after = w.split_off(3.0);
        assert_eq!(w.text(), "we go on until the end");
        assert_eq!(after.text(), "of May.");
        assert_eq!(after.window(), 0);
        assert!((after.last[0].time.unwrap().0).abs() < 0.01);
    }

    /// A phrase that ends at a breath that had a pass gets no other.
    #[test]
    fn the_pass_at_a_breath_is_the_last_one() {
        let tap = Tap::default();
        let stop = AtomicBool::new(false);
        let passes = AtomicU64::new(0);
        let said = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let hear = |_: &[f32]| {
                    passes.fetch_add(1, Ordering::Relaxed);
                    Ok(quick::words("All of it."))
                };
                listen(&stop, std::slice::from_ref(&tap), (EVERY, 0.5), hear, |h| {
                    said.lock().unwrap().push((h.text.to_string(), h.settled))
                })
            });
            tap.lock()
                .unwrap()
                .extend([voice(1500), hush(500)].concat());
            std::thread::sleep(Duration::from_millis(300));
            tap.lock().unwrap().extend(hush(500));
            std::thread::sleep(Duration::from_millis(300));
            stop.store(true, Ordering::Relaxed);
        });
        let said = said.into_inner().unwrap();
        assert_eq!(
            said,
            [("All of it".into(), false), ("All of it.".into(), true)]
        );
        assert_eq!(passes.into_inner(), 1);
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
                let hear = |s: &[f32]| {
                    passes.fetch_add(1, Ordering::Relaxed);
                    Ok(quick::words(&format!(
                        "{} s.",
                        s.len() / RECORD_RATE as usize
                    )))
                };
                listen(&shared.stop, &[tap], (EVERY, 0.5), hear, |h| shared.add(&h))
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

    /// Two tracks, one after the other and at once: each keeps its own words
    /// and its place in time, and nobody waits for the other to stop.
    #[test]
    fn two_tracks_take_turns() {
        let taps = [Tap::default(), Tap::default()];
        let stop = AtomicBool::new(false);
        let said = Mutex::new(Said::default());
        let order = Mutex::new(Vec::new());
        let feed = |track: usize, parts: &[Vec<f32>]| {
            let mut tap = taps[track].lock().unwrap();
            tap.extend(parts.concat());
        };
        feed(0, &[hush(5000), voice(2000), hush(3000), voice(1000)]);
        feed(1, &[hush(1000), voice(3000), hush(4000), voice(4000)]);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                listen(
                    &stop,
                    &taps,
                    (Duration::from_millis(20), 0.5),
                    |s| {
                        Ok(quick::words(&format!(
                            "{} s.",
                            s.len() / RECORD_RATE as usize
                        )))
                    },
                    |h| {
                        if !h.settled {
                            order.lock().unwrap().push(h.track);
                        }
                        said.lock().unwrap().add(&h);
                    },
                )
            });
            let settled = |n: usize| {
                (0..400).any(|_| {
                    std::thread::sleep(Duration::from_millis(10));
                    said.lock().unwrap().lines().len() == n
                })
            };
            assert!(settled(4));
            feed(0, &[voice(500)]);
            feed(1, &[voice(500)]);
            std::thread::sleep(Duration::from_millis(200));
            stop.store(true, Ordering::Relaxed);
        });
        let lines = said.lock().unwrap().lines();
        let at: Vec<(Speaker, i64, bool)> = lines
            .iter()
            .map(|l| (l.speaker, l.at.round() as i64, l.settled))
            .collect();
        assert_eq!(
            at,
            [
                (Speaker::Others, 1, true),
                (Speaker::You, 5, true),
                (Speaker::Others, 8, false),
                (Speaker::You, 10, false),
            ]
        );
        assert_eq!(order.lock().unwrap()[..2], [1, 0], "in turns");
    }

    /// The microphone hears the loudspeaker too: those words are shown once,
    /// whichever track gets to them first.
    #[test]
    fn an_echo_is_not_a_line_of_yours() {
        let heard = |track, start, text, settled| Heard {
            track,
            start,
            end: start + 3.0,
            text,
            settled,
        };
        let mut said = Said::default();
        let texts = |said: &Said| -> Vec<(Speaker, String)> {
            let lines = said.lines();
            lines.into_iter().map(|l| (l.speaker, l.text)).collect()
        };
        said.add(&heard(0, 1.0, "Hello from my side of the table.", true));
        said.add(&heard(0, 10.2, "the build is green again since", false));
        assert_eq!(texts(&said).len(), 2);
        said.add(&heard(1, 10.0, "The build is green again", false));
        assert_eq!(texts(&said).len(), 2, "one of them is the echo");
        said.add(&heard(
            0,
            10.2,
            "The build is green again since noon.",
            true,
        ));
        assert_eq!(
            texts(&said)[1],
            (Speaker::Others, "The build is green again".into())
        );
        said.add(&heard(
            1,
            10.0,
            "The build is green again since noon.",
            true,
        ));
        said.add(&heard(1, 90.0, "Next.", true));
        assert_eq!(
            texts(&said),
            [
                (Speaker::You, "Hello from my side of the table.".into()),
                (
                    Speaker::Others,
                    "The build is green again since noon.".into()
                ),
                (Speaker::Others, "Next.".into()),
            ]
        );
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
