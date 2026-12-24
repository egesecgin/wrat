//! What was said and when: subtitles and timestamps for a file, and the lines
//! of a meeting. The audio is cut at its own pauses and each piece goes to
//! the engine on its own, so it works with every engine, also the ones that
//! say nothing about time.

use crate::audio::RECORD_RATE;
use crate::engine::{self, Job};
use crate::pauses::{self, frames, Vad, FRAME};
use crate::take::CANCELLED;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Who is talking, where that is known (in a meeting it is: the microphone
/// is you, the system audio is everyone else).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speaker {
    You,
    Others,
}

impl Speaker {
    pub fn label(self) -> &'static str {
        match self {
            Speaker::You => "You",
            Speaker::Others => "Others",
        }
    }
}

/// A few seconds of speech. Times are seconds from the start of the audio.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub speaker: Option<Speaker>,
}

/// What a list of segments is written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Srt,
    Vtt,
    /// A heading, then paragraphs that start with their time.
    Markdown,
    /// Paragraphs without times.
    Text,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Srt, Format::Vtt, Format::Markdown, Format::Text];

    /// The file extension, which is also the id: "srt", "vtt", "md", "txt".
    pub fn ext(self) -> &'static str {
        match self {
            Format::Srt => "srt",
            Format::Vtt => "vtt",
            Format::Markdown => "md",
            Format::Text => "txt",
        }
    }

    pub fn from_ext(ext: &str) -> Option<Format> {
        Format::ALL
            .into_iter()
            .find(|f| f.ext().eq_ignore_ascii_case(ext))
    }

    /// For a menu.
    pub fn label(self) -> &'static str {
        match self {
            Format::Srt => "SRT subtitles",
            Format::Vtt => "WebVTT subtitles",
            Format::Markdown => "Markdown with times",
            Format::Text => "Plain text",
        }
    }
}

/// The longest piece that goes to an engine where every call costs an upload
/// or a model load.
const LONG: usize = frames(25_000);

/// Uploads under way at once. Every provider's free tier stands this many.
const AT_ONCE: usize = 3;

/// Transcribe a 16 kHz mono wav (`job.wav`) with the times in it. Blocking.
/// `percent` goes from 0 to 100; setting `cancel` ends it with
/// `take::CANCELLED` once the pieces under way are done.
pub fn transcribe(
    engine: &str,
    job: &Job,
    percent: &AtomicU8,
    cancel: &AtomicBool,
) -> Result<Vec<Segment>, String> {
    transcribe_with(
        engine,
        job,
        &Percent::of(percent),
        cancel,
        &engine::transcribe,
    )
}

/// The part of a progress bar one transcription moves.
pub(crate) struct Percent<'a> {
    pub to: &'a AtomicU8,
    pub from: u8,
    pub span: u8,
}

impl Percent<'_> {
    pub(crate) fn of(to: &AtomicU8) -> Percent<'_> {
        Percent {
            to,
            from: 0,
            span: 100,
        }
    }

    fn set(&self, part: usize, of: usize) {
        let at = self.from as usize + part * self.span as usize / of.max(1);
        self.to.fetch_max(at as u8, Ordering::Relaxed);
    }
}

pub(crate) type Hear<'a> = &'a (dyn Fn(&str, &Job) -> Result<String, String> + Sync);

/// `transcribe`, with the engine call supplied: what the tests stand in for.
pub(crate) fn transcribe_with(
    engine: &str,
    job: &Job,
    percent: &Percent,
    cancel: &AtomicBool,
    hear: Hear,
) -> Result<Vec<Segment>, String> {
    percent.to.store(percent.from, Ordering::Relaxed);
    let (pieces, midway) = cut(&listen(&job.wav)?);
    let cloud = engine::is_cloud(engine);
    // These two are quick to ask again; the rest load their model each time.
    let quick = engine == "whistle" || (engine == "whispercpp" && engine::WHISPER_LINKED);
    let asks = if quick {
        pieces.chunks(1).map(<[_]>::to_vec).collect()
    } else {
        joined(&pieces)
    };
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let failed = Mutex::new(None);
    let heard = Mutex::new(vec![Vec::new(); asks.len()]);
    let work = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let Some(ask) = asks.get(i) else {
            return;
        };
        if cancel.load(Ordering::Relaxed) || failed.lock().is_ok_and(|f| f.is_some()) {
            return;
        }
        match one(engine, job, ask, cloud, cancel, hear) {
            Ok(segments) => {
                if let Ok(mut h) = heard.lock() {
                    h[i] = segments;
                }
            }
            Err(e) => {
                if let Ok(mut f) = failed.lock() {
                    f.get_or_insert(e);
                }
                return;
            }
        }
        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
        percent.set(n, asks.len());
    };
    std::thread::scope(|s| {
        for _ in 1..if cloud { AT_ONCE } else { 1 } {
            s.spawn(work);
        }
        work();
    });
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    if let Some(e) = failed.into_inner().unwrap_or(None) {
        return Err(e);
    }
    percent.set(1, 1);
    let mut all = heard.into_inner().unwrap_or_default().concat();
    // Cut without a pause, mid-sentence: the engine put a full stop there
    // because the sound stopped.
    for s in all.iter_mut().filter(|_| quick) {
        if midway.iter().any(|at| seconds(*at) == s.end) {
            s.text = crate::live::unfinished(&s.text).to_string();
        }
    }
    Ok(all)
}

/// Send one stretch of audio and spread its words over the pieces in it.
fn one(
    engine: &str,
    job: &Job,
    ask: &[Range<usize>],
    cloud: bool,
    cancel: &AtomicBool,
    hear: Hear,
) -> Result<Vec<Segment>, String> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let (Some(first), Some(last)) = (ask.first(), ask.last()) else {
        return Ok(Vec::new());
    };
    let mut samples = read(&job.wav, first.start..last.end)?;
    // Models make things up from less than a second of sound.
    samples.resize(samples.len().max(RECORD_RATE as usize * 6 / 5), 0.0);
    let wav = std::env::temp_dir().join(format!(
        "wrat-piece-{}-{}.wav",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    crate::audio::write_private_wav(&wav, &samples)?;
    let job = Job {
        wav: wav.clone(),
        ..job.clone()
    };
    let mut heard = hear(engine, &job);
    // A file is many requests in a short time, so a limit can be reached
    // that a take never meets.
    for wait in [3, 10, 30] {
        let busy = |e: &String| e.contains("HTTP 429");
        if !cloud || !heard.as_ref().is_err_and(busy) {
            break;
        }
        for _ in 0..wait * 10 {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        heard = hear(engine, &job);
    }
    let _ = std::fs::remove_file(&wav);
    // Music, or a door: nothing was said here, the rest still counts.
    if heard.as_ref().is_err_and(|e| e == engine::NOTHING_HEARD) {
        return Ok(Vec::new());
    }
    let text = engine::quick::spoken(&heard?);
    let spans: Vec<Range<f64>> = ask
        .iter()
        .map(|r| seconds(r.start)..seconds(r.end))
        .collect();
    Ok(spread(&text, &spans))
}

fn seconds(frame: usize) -> f64 {
    frame as f64 / 50.0
}

/// Every frame's loudness, and whether someone talks in it. A few megabytes
/// for a day of audio; the samples themselves are not kept.
fn listen(wav: &Path) -> Result<Vec<(f32, bool)>, String> {
    let mut reader = open(wav)?;
    let mut vad = Vad::new();
    let mut frame = Vec::with_capacity(FRAME);
    let mut out = Vec::with_capacity(reader.len() as usize / FRAME);
    for sample in reader.samples::<i16>() {
        frame.push(sample.map_err(unreadable)? as f32 / 32768.0);
        if frame.len() == FRAME {
            out.push(vad.hear(&frame));
            frame.clear();
        }
    }
    Ok(out)
}

type Wav = hound::WavReader<std::io::BufReader<std::fs::File>>;

fn unreadable(e: hound::Error) -> String {
    format!("could not read the audio: {e}")
}

fn open(wav: &Path) -> Result<Wav, String> {
    let reader = hound::WavReader::open(wav).map_err(unreadable)?;
    if reader.spec() != crate::audio::WAV {
        return Err("could not read the audio: not a 16 kHz mono wav".into());
    }
    Ok(reader)
}

fn read(wav: &Path, at: Range<usize>) -> Result<Vec<f32>, String> {
    let mut reader = open(wav)?;
    reader
        .seek((at.start * FRAME) as u32)
        .map_err(|e| format!("could not read the audio: {e}"))?;
    reader
        .samples::<i16>()
        .take(at.len() * FRAME)
        .map(|s| s.map(|s| s as f32 / 32768.0).map_err(unreadable))
        .collect()
}

/// The pieces of speech, in frames: from one pause to the next, 2 to 7
/// seconds where the talking allows it. What is silent is in none of them.
/// Also the places where there was no pause to cut at.
fn cut(heard: &[(f32, bool)]) -> (Vec<Range<usize>>, Vec<usize>) {
    const SHORT: usize = frames(2_000);
    const MAX: usize = frames(7_000);
    /// A breath ends a piece that is long enough, a real pause ends any.
    const BREATH: usize = frames(300);
    const PAUSE: usize = frames(1_000);
    /// Less speech than this is a click or a cough.
    const LEAST: usize = frames(120);
    /// Quiet kept around the speech, for the soft ends of words.
    const BEFORE: usize = frames(120);
    const AFTER: usize = frames(200);

    let loud: Vec<f32> = heard.iter().map(|h| h.0).collect();
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut midway = Vec::new();
    let mut start = None;
    let mut last = 0;
    let mut speech = 0;
    let mut close = |from: usize, to: usize, speech: usize| {
        if speech >= LEAST {
            let floor = out.last().map_or(0, |r| r.end);
            out.push(from.saturating_sub(BEFORE).max(floor)..to.min(heard.len()));
        }
    };
    for (i, (_, talking)) in heard.iter().enumerate() {
        if let Some(from) = start {
            let quiet = i - last;
            if quiet > PAUSE || (quiet > BREATH && last - from >= SHORT) {
                close(from, last + 1 + AFTER.min(quiet - 1), speech);
                start = None;
            } else if i - from >= MAX {
                // No breath in seven seconds: the quietest moment in the
                // later half will do.
                let at = pauses::quietest(&loud, from + MAX / 2, i);
                close(from, at, speech);
                midway.push(at);
                start = Some(at);
                speech = heard[at..i].iter().filter(|h| h.1).count();
                last = last.max(at);
            }
        }
        if *talking {
            if start.is_none() {
                start = Some(i);
                speech = 0;
            }
            speech += 1;
            last = i;
        }
    }
    if let Some(from) = start {
        close(from, last + 1 + AFTER, speech);
    }
    (out, midway)
}

/// Pieces put together into stretches of up to 25 seconds.
fn joined(pieces: &[Range<usize>]) -> Vec<Vec<Range<usize>>> {
    let mut out: Vec<Vec<Range<usize>>> = Vec::new();
    for piece in pieces {
        match out.last_mut() {
            Some(group) if piece.end - group[0].start <= LONG => group.push(piece.clone()),
            _ => out.push(vec![piece.clone()]),
        }
    }
    out
}

/// Give each span its share of the words, by how long it lasts. A sentence
/// or a comma near where a span ends is taken as the place.
fn spread(text: &str, spans: &[Range<f64>]) -> Vec<Segment> {
    let words = pieces_of(text);
    let size = |w: &str| w.chars().count() as f64;
    let total: f64 = words.iter().map(|w| size(w)).sum();
    let time: f64 = spans.iter().map(|s| s.end - s.start).sum();
    let mut out = Vec::new();
    let (mut at, mut said, mut passed) = (0, 0.0, 0.0);
    for (n, span) in spans.iter().enumerate() {
        passed += span.end - span.start;
        let mut to = words.len();
        if n + 1 < spans.len() {
            let want = total * passed / time.max(0.001);
            let mut best = f64::MAX;
            let mut here = said;
            to = at;
            for i in at..=words.len() {
                let bonus = match i.checked_sub(1).map(|p| words[p].trim_end()) {
                    Some(w) if w.ends_with(['.', '!', '?', '…', '。', '！', '？']) => 15.0,
                    Some(w) if w.ends_with([',', ';', ':', '、', '，']) => 7.0,
                    _ => 0.0,
                };
                let off = (here - want).abs() - bonus;
                if off < best {
                    best = off;
                    to = i;
                }
                here += words.get(i).map_or(0.0, |w| size(w));
            }
        }
        let text = words[at..to].concat().trim().to_string();
        said += words[at..to].iter().map(|w| size(w)).sum::<f64>();
        at = to;
        if !text.is_empty() {
            out.push(Segment {
                start: span.start,
                end: span.end,
                text,
                speaker: None,
            });
        }
    }
    out
}

/// Where a text can be broken: after each word with its space, and between
/// the letters of scripts that write no spaces.
pub(crate) fn pieces_of(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let end = i + c.len_utf8();
        let next = chars.peek().map(|n| n.1);
        let closes = next.is_some_and(|n| "、。，！？」』）".contains(n));
        if (c.is_whitespace() || no_spaces(c)) && !closes {
            out.push(&text[from..end]);
            from = end;
        }
    }
    if from < text.len() {
        out.push(&text[from..]);
    }
    out
}

/// Kana, Chinese characters and the like, Thai, Lao, Khmer, Burmese.
fn no_spaces(c: char) -> bool {
    matches!(c as u32, 0x3000..=0x30ff | 0x3400..=0x9fff | 0xf900..=0xfaff | 0xff00..=0xffef
        | 0x0e00..=0x0eff | 0x1000..=0x109f | 0x1780..=0x17ff)
}

/// The segments as a file of that format. `title` is Markdown's heading;
/// empty leaves it out.
pub fn write(segments: &[Segment], format: Format, title: &str) -> String {
    let mut out = String::new();
    match format {
        Format::Srt => {
            for (i, c) in cues(segments).iter().enumerate() {
                let who = c
                    .speaker
                    .map_or(String::new(), |s| s.label().to_string() + ": ");
                out.push_str(&format!(
                    "{}\n{} --> {}\n{}\n\n",
                    i + 1,
                    stamp(c.start, ','),
                    stamp(c.end, ','),
                    two_lines(&(who + &c.text))
                ));
            }
        }
        Format::Vtt => {
            out.push_str("WEBVTT\n\n");
            for c in cues(segments) {
                let who = c
                    .speaker
                    .map_or(String::new(), |s| format!("<v {}>", s.label()));
                let text = two_lines(&c.text)
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                out.push_str(&format!(
                    "{} --> {}\n{who}{text}\n\n",
                    stamp(c.start, '.'),
                    stamp(c.end, '.'),
                ));
            }
        }
        Format::Markdown => {
            if !title.is_empty() {
                out.push_str(&format!("# {title}\n\n"));
            }
            for p in paragraphs(segments) {
                let who = p
                    .speaker
                    .map_or(String::new(), |s| format!("**{}** ", s.label()));
                out.push_str(&format!("{who}{} {}\n\n", clock(p.start), p.text));
            }
        }
        Format::Text => {
            for p in paragraphs(segments) {
                let who = p
                    .speaker
                    .map_or(String::new(), |s| s.label().to_string() + ": ");
                out.push_str(&format!("{who}{}\n\n", p.text));
            }
        }
    }
    // One line break at the end, or none in an empty file.
    let kept = out.trim_end().len();
    out.truncate(kept);
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Write them to `to`, or to "name 2" beside it when that is taken: nothing
/// is ever overwritten. Says where they went.
pub fn save(
    segments: &[Segment],
    format: Format,
    title: &str,
    to: &Path,
) -> Result<PathBuf, String> {
    let (path, mut file) = new_file(to, false)?;
    file.write_all(write(segments, format, title).as_bytes())
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    Ok(path)
}

/// Create `to`, or the first "name 2", "name 3" that is free. `private`: only
/// for you to read.
pub(crate) fn new_file(to: &Path, private: bool) -> Result<(PathBuf, std::fs::File), String> {
    let failed = |e: std::io::Error| format!("could not write {}: {e}", to.display());
    if let Some(dir) = to.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(failed)?;
    }
    let part = |p: Option<&std::ffi::OsStr>| p.map(|s| s.to_string_lossy().into_owned());
    let stem = part(to.file_stem()).unwrap_or_default();
    let ext = part(to.extension()).map_or(String::new(), |e| format!(".{e}"));
    for n in 1.. {
        let path = match n {
            1 => to.to_path_buf(),
            n => to.with_file_name(format!("{stem} {n}{ext}")),
        };
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        if private {
            crate::private::owner_only(&mut options);
        }
        let made = options.open(&path);
        match made {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(failed(e)),
        }
    }
    unreachable!("some number is free")
}

/// "0:42", "1:02:03".
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

/// "00:00:42,500", with the mark the format wants.
fn stamp(seconds: f64, mark: char) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    let s = ms / 1000;
    format!(
        "{:02}:{:02}:{:02}{mark}{:03}",
        s / 3600,
        s / 60 % 60,
        s % 60,
        ms % 1000
    )
}

/// Letters on a subtitle line, and on a cue of two lines.
const LINE: usize = 42;
const CUE: usize = 2 * LINE - 4;

/// Segments as subtitles: no more than two lines at a time, and on screen
/// for at least a second where the next one leaves room.
fn cues(segments: &[Segment]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for s in segments {
        let n = s.text.chars().count().div_ceil(CUE).max(1);
        let each = (s.end - s.start) / n as f64;
        let spans: Vec<Range<f64>> = (0..n)
            .map(|i| s.start + each * i as f64..s.start + each * (i + 1) as f64)
            .collect();
        out.extend(spread(&s.text, &spans).into_iter().map(|c| Segment {
            speaker: s.speaker,
            ..c
        }));
    }
    for i in 0..out.len() {
        let room = out.get(i + 1).map_or(f64::MAX, |next| next.start);
        let want = out[i].end.max(out[i].start + 1.0);
        out[i].end = want.min(room.max(out[i].end));
    }
    out
}

/// Break a cue near its middle when it is too wide for one line.
fn two_lines(text: &str) -> String {
    let all = text.chars().count();
    if all <= LINE {
        return text.to_string();
    }
    let words = pieces_of(text);
    let mut here = 0;
    let mut best = (usize::MAX, 0);
    for (i, w) in words.iter().enumerate() {
        best = best.min(((all / 2).abs_diff(here), i));
        here += w.chars().count();
    }
    let (top, rest) = words.split_at(best.1);
    match top.concat().trim() {
        "" => text.to_string(),
        top => format!("{top}\n{}", rest.concat().trim()),
    }
}

/// Segments run together until someone else talks, there is a real pause, or
/// a sentence ends after half a minute.
fn paragraphs(segments: &[Segment]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for s in segments {
        match out.last_mut() {
            Some(p)
                if p.speaker == s.speaker
                    && s.start - p.end < 2.0
                    && !(s.start - p.start > 30.0 && p.text.ends_with(['.', '!', '?', '。'])) =>
            {
                if !p.text.ends_with(no_spaces) {
                    p.text.push(' ');
                }
                p.text.push_str(&s.text);
                p.end = s.end;
            }
            _ => out.push(s.clone()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pauses::tests::{hush, voice};

    fn wav(name: &str, parts: &[Vec<f32>]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("wrat-seg-{}-{name}.wav", std::process::id()));
        crate::audio::write_private_wav(&path, &parts.concat()).unwrap();
        path
    }

    fn job(wav: &Path) -> Job {
        Job {
            wav: wav.to_path_buf(),
            model: "m".into(),
            language: None,
            api_key: None,
            hint: None,
        }
    }

    fn seg(start: f64, end: f64, text: &str) -> Segment {
        Segment {
            start,
            end,
            text: text.into(),
            speaker: None,
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.25
    }

    #[test]
    fn audio_is_cut_at_its_pauses() {
        // Two phrases with a breath, a long pause, a short answer, a click,
        // and then talk without a breath.
        let path = wav(
            "cut",
            &[
                hush(1000),
                voice(3000),
                hush(500),
                voice(2500),
                hush(3000),
                voice(400),
                hush(2000),
                voice(60),
                hush(2000),
                voice(16_000),
                hush(500),
            ],
        );
        let (got, midway) = cut(&listen(&path).unwrap());
        assert!(midway.len() >= 2 && midway.iter().all(|at| *at > 700));
        let got: Vec<(f64, f64)> = got
            .iter()
            .map(|r| (seconds(r.start), seconds(r.end)))
            .collect();
        assert!(near(got[0].0, 0.9) && near(got[0].1, 4.2), "{got:?}");
        assert!(near(got[1].0, 4.4) && near(got[1].1, 7.2), "{got:?}");
        assert!(near(got[2].0, 9.9) && near(got[2].1, 10.6), "{got:?}");
        assert!(near(got[3].0, 14.35), "{got:?}");
        assert!(
            got.len() >= 6 && near(got.last().unwrap().1, 30.65),
            "{got:?}"
        );
        for (a, b) in got.iter().zip(&got[1..]) {
            assert!(a.1 <= b.0, "they overlap: {got:?}");
        }
        assert!(got.iter().all(|(a, b)| b - a <= 7.4), "{got:?}");
        let _ = std::fs::remove_file(path);
        let silent = wav("silent", &[hush(4000)]);
        assert!(cut(&listen(&silent).unwrap()).0.is_empty());
        let _ = std::fs::remove_file(silent);
    }

    #[test]
    fn engines_on_this_machine_get_one_piece_at_a_time() {
        let path = wav(
            "local",
            &[voice(2500), hush(800), voice(300), hush(1500), voice(2200)],
        );
        let percent = AtomicU8::new(0);
        let seen = Mutex::new(Vec::new());
        let hear = |_: &str, j: &Job| {
            let secs = hound::WavReader::open(&j.wav).unwrap().duration() as f32 / 16_000.0;
            let mut seen = seen.lock().unwrap();
            seen.push(secs);
            Ok(match seen.len() {
                1 => "One.".into(),
                2 => return Err(engine::NOTHING_HEARD.into()),
                _ => "Three.".into(),
            })
        };
        let got = transcribe_with(
            "whistle",
            &job(&path),
            &Percent::of(&percent),
            &AtomicBool::new(false),
            &hear,
        )
        .unwrap();
        assert_eq!(
            got.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
            ["One.", "Three."]
        );
        assert!(near(got[1].start, 5.0), "{got:?}");
        assert!(seen.lock().unwrap().iter().all(|s| *s >= 1.19));
        assert_eq!(percent.load(Ordering::Relaxed), 100);

        let stop = AtomicBool::new(true);
        let got = transcribe_with("whistle", &job(&path), &Percent::of(&percent), &stop, &hear);
        assert_eq!(got, Err(CANCELLED.to_string()));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn cloud_engines_get_few_long_pieces_in_order() {
        let talk: Vec<Vec<f32>> = (0..16).flat_map(|_| [voice(3000), hush(500)]).collect();
        let path = wav("cloud", &talk);
        let (now, most, asked) = (
            AtomicUsize::new(0),
            AtomicUsize::new(0),
            AtomicUsize::new(0),
        );
        let hear = |_: &str, j: &Job| {
            most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            asked.fetch_add(1, Ordering::SeqCst);
            let secs = hound::WavReader::open(&j.wav).unwrap().duration() as f32 / 16_000.0;
            assert!(secs <= 25.0, "{secs}");
            std::thread::sleep(Duration::from_millis(30));
            now.fetch_sub(1, Ordering::SeqCst);
            Ok("One two three. ".repeat((secs / 3.4).round() as usize))
        };
        let percent = AtomicU8::new(0);
        let got = transcribe_with(
            "groq",
            &job(&path),
            &Percent::of(&percent),
            &AtomicBool::new(false),
            &hear,
        )
        .unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 3);
        assert!(most.load(Ordering::SeqCst) <= AT_ONCE);
        assert_eq!(got.len(), 16);
        for (i, s) in got.iter().enumerate() {
            assert_eq!(s.text, "One two three.");
            assert!(near(s.start, i as f64 * 3.5), "{i}: {s:?}");
        }
        // Any other error ends it, and says what it was.
        let bad = |_: &str, _: &Job| Err("the key was refused".to_string());
        let got = transcribe_with(
            "groq",
            &job(&path),
            &Percent::of(&percent),
            &AtomicBool::new(false),
            &bad,
        );
        assert_eq!(got, Err("the key was refused".to_string()));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn words_are_spread_by_length_and_sentence() {
        let spans = [0.0..4.0, 5.0..9.0];
        let got = spread("The train was late again. So we took the bus.", &spans);
        assert_eq!(got[0].text, "The train was late again.");
        assert_eq!(
            (got[1].start, got[1].text.as_str()),
            (5.0, "So we took the bus.")
        );
        let got = spread("今日は良い天気です。明日は雨です。", &spans);
        assert_eq!(got[0].text, "今日は良い天気です。");
        assert_eq!(got[1].text, "明日は雨です。");
        assert_eq!(spread("Yes.", &spans).len(), 1);
        assert!(spread("", &spans).is_empty());
    }

    #[test]
    fn the_files_are_written_right() {
        let mut list = vec![
            seg(0.5, 3.0, "Hello & <welcome>."),
            seg(3.4, 3.6, "Yes."),
            seg(
                3661.25,
                3668.25,
                "This one is far too long to be read on one line of a subtitle, or on two of them, so it is cut.",
            ),
        ];
        assert_eq!(
            write(&list[..2], Format::Srt, ""),
            "1\n00:00:00,500 --> 00:00:03,000\nHello & <welcome>.\n\n2\n00:00:03,400 --> 00:00:04,400\nYes.\n"
        );
        assert_eq!(
            write(&list[..1], Format::Vtt, ""),
            "WEBVTT\n\n00:00:00.500 --> 00:00:03.000\nHello &amp; &lt;welcome&gt;.\n"
        );
        let srt = write(&list, Format::Srt, "");
        assert!(srt.contains("01:01:01,250 --> "), "{srt}");
        let long: Vec<&str> = srt.lines().skip(8).collect();
        assert!(long.iter().all(|l| l.chars().count() <= LINE + 6), "{srt}");
        assert_eq!(srt.matches("-->").count(), 4, "{srt}");
        assert_eq!(
            write(&list[..2], Format::Markdown, "Talk"),
            "# Talk\n\n0:00 Hello & <welcome>. Yes.\n"
        );
        list[0].speaker = Some(Speaker::You);
        list[1].speaker = Some(Speaker::Others);
        assert_eq!(
            write(&list[..2], Format::Markdown, ""),
            "**You** 0:00 Hello & <welcome>.\n\n**Others** 0:03 Yes.\n"
        );
        assert_eq!(write(&list[2..], Format::Text, "x").trim(), list[2].text);
        assert_eq!(write(&[], Format::Text, "x"), "");
        assert_eq!(clock(3723.9), "1:02:03");
    }

    #[test]
    fn nothing_is_overwritten() {
        let dir = std::env::temp_dir().join(format!("wrat-seg-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let to = dir.join("My talk.srt");
        let list = [seg(0.0, 1.0, "One.")];
        let names: Vec<_> = (0..3)
            .map(|_| save(&list, Format::Srt, "", &to).unwrap())
            .collect();
        assert_eq!(names[0], to);
        assert_eq!(names[1], dir.join("My talk 2.srt"));
        assert_eq!(names[2], dir.join("My talk 3.srt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Brackets and stars are words' too: none of them goes, whatever it is
    /// next to. A piece that is only a sound is not a line.
    #[test]
    fn words_in_brackets_stay_in_the_text() {
        let path = std::env::temp_dir().join(format!("wrat-brackets-{}.wav", std::process::id()));
        crate::audio::write_private_wav(&path, &[voice(3000), hush(1500)].concat()).unwrap();
        for (said, want) in [
            ("The price (including tax) is ninety.", None),
            ("Option (a is out. We signed with the other firm.", None),
            ("[Music]", Some("")),
        ] {
            let job = Job {
                wav: path.clone(),
                model: String::new(),
                language: None,
                api_key: None,
                hint: None,
            };
            let got = transcribe_with(
                "groq",
                &job,
                &Percent::of(&AtomicU8::new(0)),
                &AtomicBool::new(false),
                &|_: &str, _: &Job| Ok(said.to_string()),
            )
            .unwrap();
            let text: Vec<&str> = got.iter().map(|s| s.text.as_str()).collect();
            assert_eq!(text.join(" "), want.unwrap_or(said));
        }
        let _ = std::fs::remove_file(&path);
    }
}
