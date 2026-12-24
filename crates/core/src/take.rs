//! One take, from "you stopped talking" to "here is your text": archive the
//! recording, transcribe it, clean it up. Both front-ends run exactly this, on
//! a worker thread, so a fix to the pipeline is a fix everywhere.

use crate::config::Config;
use crate::engine::{self, Job};
use crate::segments::Format;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

/// Progress of a job in flight, for whoever is drawing it.
pub const STAGE_TRANSCRIBING: u8 = 0;
pub const STAGE_POLISHING: u8 = 1;

/// A file is being converted (or cut into pieces) for the engine.
pub const STAGE_CONVERTING: u8 = 2;

/// What a cancelled `FileJob` returns.
pub const CANCELLED: &str = "Cancelled";

/// Takes shorter than this are a slipped finger, not dictation.
pub const MIN_RECORDING_SECS: f32 = 0.4;

pub struct TakeJob {
    /// The finished 16 kHz mono recording.
    pub wav: PathBuf,
    /// Where to keep it as m4a, when recordings are kept.
    pub archive: Option<PathBuf>,
    pub engine: String,
    pub model: String,
    pub language: Option<String>,
    pub api_key: Option<String>,
    pub setup: crate::polish::Setup,
    /// The app the take started from (bundle id / window id), if known.
    pub front: Option<String>,
    /// A spoken instruction for the selected text rather than dictation.
    pub command: bool,
    /// The selected text the instruction is for, copied when the take
    /// started; None copies it from `front` once the words are in.
    pub selection: Option<String>,
    /// Kept recordings older than this many days are deleted when the take
    /// runs (0 keeps them forever), see `history::prune_recordings`.
    pub keep_days: u32,
    /// Run the AI rewrite on the words. `from_cfg` sets it from the clean
    /// mode for a take the clean key was not pressed during; with
    /// `CleanMode::Key`, set it to `polish::cleans(cfg, true)` for one it
    /// was. Off, the words go out as said, with replacements and the
    /// dictionary applied. An Edit selection take rewrites regardless.
    pub clean: bool,
    /// Which spoken commands are carried out (`commands::apply`).
    pub commands: crate::config::Commands,
}

#[derive(Clone, Debug, Default)]
pub struct TakeDone {
    pub text: String,
    /// What was actually said, when clean-up changed it. With an empty `text`
    /// the take took all of itself back: put these words in the history, with
    /// the recording, and paste nothing.
    pub raw: Option<String>,
    /// Something went wrong that didn't cost the transcript.
    pub warning: Option<String>,
    /// The take ended in "press enter" or "send it" (with
    /// `Commands::send` on): once the text is pasted, and only then, press
    /// Return (`paste::press_return`).
    pub press_enter: bool,
    /// Where a `FileJob` with `timed` put its subtitles or transcript.
    pub saved: Option<PathBuf>,
}

impl TakeDone {
    /// Just these words.
    fn plain(text: String) -> TakeDone {
        TakeDone {
            text,
            ..TakeDone::default()
        }
    }
}

/// Fresh working file for a new recording. Audio streams here live; on stop it
/// is transcoded to m4a for archiving (small) or deleted.
pub fn new_recording_path() -> PathBuf {
    use std::sync::atomic::AtomicU32;
    // The stamp alone collided when two takes started in the same second (a
    // restart right after a too-short take): both wrote the same file.
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "wrat-rec-{}-{}-{n}.wav",
        stamp(),
        std::process::id()
    ))
}

fn stamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl TakeJob {
    /// Everything a take needs from the settings as they are right now.
    pub fn from_cfg(cfg: &Config, wav: PathBuf, front: Option<String>, command: bool) -> TakeJob {
        // Kept recordings are archived as m4a, roughly a fifth the size of the
        // WAV for speech, and a format every cloud engine accepts as-is.
        let archive = cfg.keep_recordings.then(|| {
            let dir = crate::history::ensure_recordings_dir();
            let mut path = dir.join(format!("wrat-{}.m4a", stamp()));
            let mut n = 1;
            while path.exists() || path.with_extension("wav").exists() {
                n += 1;
                path = dir.join(format!("wrat-{}-{n}.m4a", stamp()));
            }
            path
        });
        // An unset engine means "pick for me", the same pick everywhere.
        let engine = engine::resolve(cfg);
        TakeJob {
            wav,
            archive,
            model: cfg.model_for(&engine),
            api_key: cfg.api_key_for(&engine),
            engine,
            language: cfg.language.clone(),
            keep_days: cfg.keep_days,
            setup: crate::polish::Setup::from_cfg(cfg, front.as_deref()),
            front,
            command,
            selection: None,
            clean: crate::polish::cleans(cfg, false),
            commands: cfg.commands,
        }
    }

    /// The recording kept for this take, if one was actually written: the m4a,
    /// or the wav when there was no encoder.
    pub fn kept(archive: Option<&PathBuf>) -> Option<PathBuf> {
        let m4a = archive?;
        [m4a.clone(), m4a.with_extension("wav")]
            .into_iter()
            .find(|p| p.exists())
    }

    /// Blocking: call it from a worker thread.
    pub fn run(self, stage: &AtomicU8) -> Result<TakeDone, String> {
        self.run_with(stage, engine::transcribe)
    }

    /// `run`, with the engine call supplied: what the tests stand in for.
    pub fn run_with(
        self,
        stage: &AtomicU8,
        transcribe: impl Fn(&str, &Job) -> Result<String, String>,
    ) -> Result<TakeDone, String> {
        stage.store(STAGE_TRANSCRIBING, Ordering::Relaxed);
        let TakeJob {
            wav,
            archive,
            engine: engine_id,
            model,
            language,
            api_key,
            mut setup,
            front,
            command,
            selection,
            keep_days,
            clean,
            commands,
        } = self;
        // Retention lives here so both front-ends enforce it alike. Off the UI
        // thread, and before this take's own file is old enough to matter.
        crate::history::prune_recordings(keep_days);
        // Whispered takes are quiet takes: lift them before the model hears them.
        crate::audio::lift_quiet_take(&wav);
        // Archive first: transcoding to m4a shrinks speech ~5x, and the result
        // is also what gets uploaded, so long recordings can't trip the 25 MB
        // cloud cap the way raw WAV did (Groq answered 413).
        //
        // An engine on this machine has no upload to shrink, and several of
        // them want exactly the wav that was recorded: handing those the m4a
        // meant converting it straight back, slower and a little less
        // accurate. They hear the original, and it goes once they are done.
        let local = !engine::is_cloud(&engine_id);
        let source = match &archive {
            Some(m4a) if crate::media::transcode_m4a(&wav, m4a).is_ok() => {
                if local {
                    wav.clone()
                } else {
                    let _ = std::fs::remove_file(&wav);
                    m4a.clone()
                }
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
        let hint = crate::polish::vocabulary(&setup.words);
        // `prepare` is a no-op when the engine already accepts this file, and
        // converts (e.g. m4a -> wav for whisper-cli) when it doesn't.
        let raw = match crate::media::prepare(&source, &engine_id) {
            Ok(prepared) => {
                let job = Job {
                    wav: prepared.clone(),
                    model,
                    language,
                    api_key,
                    hint,
                };
                let out = transcribe(&engine_id, &job);
                if crate::media::is_temp_conversion(&source, &prepared) {
                    let _ = std::fs::remove_file(&prepared);
                }
                out
            }
            Err(e) => Err(e),
        };
        if local && archive.as_ref().is_some_and(|m4a| m4a.exists()) {
            let _ = std::fs::remove_file(&wav);
        }
        let raw = match raw {
            Ok(text) => {
                // Nothing is being kept and the words are safe: the working
                // wav has done its job.
                if archive.is_none() {
                    let _ = std::fs::remove_file(&wav);
                }
                text
            }
            // The engine failed (no network, a bad key, a stalled model).
            // What you said exists only in this file now, so it moves next to
            // the kept recordings instead of being cleaned up with the take.
            Err(e) if archive.is_none() => {
                let dir = crate::history::ensure_recordings_dir();
                let rescued = dir.join(format!("wrat-unsent-{}.wav", stamp()));
                return Err(
                    if std::fs::rename(&wav, &rescued).is_ok()
                        || std::fs::copy(&wav, &rescued).is_ok()
                    {
                        let _ = std::fs::remove_file(&wav);
                        format!("{e}. Your recording is safe: {}", rescued.display())
                    } else {
                        e
                    },
                );
            }
            Err(e) => {
                let kept = Self::kept(archive.as_ref())
                    .map(|p| format!(". Your recording is safe: {}", p.display()));
                return Err(format!("{e}{}", kept.unwrap_or_default()));
            }
        };
        if raw.trim().is_empty() {
            return Ok(TakeDone::plain(raw));
        }
        // Not to be cleaned: everything but the rewrite still applies, and
        // nothing says it is being cleaned up.
        if !clean && !command {
            setup.backend.clear();
        }
        if command || !setup.backend.is_empty() {
            stage.store(STAGE_POLISHING, Ordering::Relaxed);
        }
        if command {
            let selection = match selection {
                Some(text) => text,
                None => {
                    let app = front
                        .as_deref()
                        .ok_or("voice commands start from the app you're editing in")?;
                    crate::paste::copy_selection(app)?
                }
            };
            let text = crate::polish::command(&raw, &selection, &setup)?;
            return Ok(TakeDone::plain(text));
        }
        // A failed clean-up keeps the plain transcript: it's what you said, and
        // the warning says why it wasn't polished.
        let spoken = crate::commands::apply(&raw, &commands);
        // All of it was taken back: nothing to clean up or to paste.
        if spoken.text.is_empty() {
            return Ok(TakeDone {
                raw: Some(raw),
                ..TakeDone::plain(String::new())
            });
        }
        let (text, warning) = crate::polish::run(&spoken.text, &setup);
        let raw = (text != raw).then_some(raw);
        Ok(TakeDone {
            text,
            raw,
            warning,
            press_enter: spoken.press_enter,
            saved: None,
        })
    }
}

/// An audio or video file to transcribe (dropped, picked, opened with the
/// app): the same engine, model and rewrite as a spoken take, on a file that
/// is not wrat's own and is never moved or deleted.
pub struct FileJob {
    pub path: PathBuf,
    /// Write what was said with its times to a file, see `segments`. None
    /// gives the text alone.
    pub timed: Option<Timed>,
    /// How much of the file is transcribed, 0 to 100. It moves only with
    /// `timed` on; keep a clone to watch it.
    pub percent: Arc<AtomicU8>,
    pub engine: String,
    pub model: String,
    pub language: Option<String>,
    pub api_key: Option<String>,
    pub setup: crate::polish::Setup,
}

/// A file to write next to what a `FileJob` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timed {
    pub format: Format,
    /// None puts it beside the media file, with the same name. A name that
    /// is taken gets a number after it; nothing is overwritten.
    pub to: Option<PathBuf>,
}

impl FileJob {
    pub fn from_cfg(cfg: &Config, path: PathBuf) -> FileJob {
        let engine = engine::resolve(cfg);
        let mut setup = crate::polish::Setup::from_cfg(cfg, None);
        // A file has no take to press the clean key during: cleaned only
        // when every take is.
        if !crate::polish::cleans(cfg, false) {
            setup.backend.clear();
        }
        FileJob {
            path,
            timed: None,
            percent: Default::default(),
            model: cfg.model_for(&engine),
            api_key: cfg.api_key_for(&engine),
            language: cfg.language.clone(),
            setup,
            engine,
        }
    }

    /// Blocking: call it from a worker thread. `stage` follows it through
    /// converting, transcribing and rewriting; setting `cancel` stops it
    /// before the next step (a step already running finishes on its own).
    pub fn run(
        self,
        stage: &AtomicU8,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<TakeDone, String> {
        self.run_with(stage, cancel, engine::transcribe)
    }

    /// `run`, with the engine call supplied: what the tests stand in for.
    pub fn run_with(
        self,
        stage: &AtomicU8,
        cancel: &std::sync::atomic::AtomicBool,
        transcribe: impl Fn(&str, &Job) -> Result<String, String> + Sync,
    ) -> Result<TakeDone, String> {
        if let Some(timed) = self.timed.clone() {
            return self.run_timed(&timed, stage, cancel, &transcribe);
        }
        let cancelled = || cancel.load(Ordering::Relaxed);
        let name = crate::media::file_name(&self.path);
        stage.store(STAGE_CONVERTING, Ordering::Relaxed);
        let prepared = crate::media::prepare_file(&self.path, &self.engine)?;
        let hint = crate::polish::vocabulary(&self.setup.words);
        let mut parts = Vec::new();
        stage.store(STAGE_TRANSCRIBING, Ordering::Relaxed);
        for piece in &prepared.pieces {
            if cancelled() {
                break;
            }
            let job = Job {
                wav: piece.clone(),
                model: self.model.clone(),
                language: self.language.clone(),
                api_key: self.api_key.clone(),
                hint: hint.clone(),
            };
            match transcribe(&self.engine, &job) {
                Ok(text) => parts.push(engine::one_line(&text)),
                Err(e) => {
                    prepared.cleanup();
                    return Err(format!("{name}: {}", engine::one_line(&e)));
                }
            }
        }
        prepared.cleanup();
        if cancelled() {
            return Err(CANCELLED.into());
        }
        let raw = parts
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if raw.trim().is_empty() {
            return Ok(TakeDone::plain(raw));
        }
        stage.store(STAGE_POLISHING, Ordering::Relaxed);
        let (text, warning) = crate::polish::run(&raw, &self.setup);
        if cancelled() {
            return Err(CANCELLED.into());
        }
        let raw = (text != raw).then_some(raw);
        Ok(TakeDone {
            raw,
            warning,
            ..TakeDone::plain(text)
        })
    }

    /// The dictionary, replacements and filler words apply to each segment;
    /// the AI rewrite does not, it would move words away from their times.
    fn run_timed(
        self,
        timed: &Timed,
        stage: &AtomicU8,
        cancel: &std::sync::atomic::AtomicBool,
        transcribe: crate::segments::Hear,
    ) -> Result<TakeDone, String> {
        let name = crate::media::file_name(&self.path);
        stage.store(STAGE_CONVERTING, Ordering::Relaxed);
        // The pieces are cut from a wav whatever engine they go to.
        let prepared = crate::media::prepare_file(&self.path, "whispercpp")?;
        stage.store(STAGE_TRANSCRIBING, Ordering::Relaxed);
        let job = Job {
            wav: prepared.pieces[0].clone(),
            model: self.model.clone(),
            language: self.language.clone(),
            api_key: self.api_key.clone(),
            hint: crate::polish::vocabulary(&self.setup.words),
        };
        let heard = crate::segments::transcribe_with(
            &self.engine,
            &job,
            &crate::segments::Percent::of(&self.percent),
            cancel,
            transcribe,
        );
        prepared.cleanup();
        let mut segments = heard.map_err(|e| match e.as_str() {
            CANCELLED => e,
            _ => format!("{name}: {}", engine::one_line(&e)),
        })?;
        crate::polish::tidy_segments(&mut segments, &self.setup);
        if segments.is_empty() {
            return Ok(TakeDone::default());
        }
        let to = timed
            .to
            .clone()
            .unwrap_or_else(|| self.path.with_extension(timed.format.ext()));
        let title = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let saved = crate::segments::save(&segments, timed.format, &title, &to)?;
        let text = crate::segments::write(&segments, Format::Text, "");
        Ok(TakeDone {
            saved: Some(saved),
            ..TakeDone::plain(text.trim_end().to_string())
        })
    }
}

/// Where a take goes, in a few words, from the settings as they are: "on this
/// Mac" when nothing leaves the machine, else what goes where, "audio → Groq",
/// "text → OpenRouter", or both joined by " · ". The speech engine gets the
/// audio; the rewrite, when one is on, gets the transcript.
pub fn destination(cfg: &Config) -> String {
    let backend = cfg.polish.backend.as_str();
    // A hosted rewrite without a key never sends anything.
    let keyless = crate::polish::needs_key(backend) && cfg.api_key_for(backend).is_none();
    let text = crate::polish::sends_to(backend, &cfg.polish.base_url).filter(|_| !keyless);
    destination_with(cfg, text)
}

/// `destination`, with where the text goes already known.
pub(crate) fn destination_with(cfg: &Config, text: Option<String>) -> String {
    let mut parts = Vec::new();
    if let Some(p) = engine::cloud::provider(&engine::resolve(cfg)) {
        parts.push(format!("audio → {}", p.label));
    }
    parts.extend(text.map(|to| format!("text → {to}")));
    if parts.is_empty() {
        return if cfg!(target_os = "macos") {
            "on this Mac"
        } else {
            "on this computer"
        }
        .to_string();
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    fn tone(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wrat-take-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{name}.wav"));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..16_000 {
            w.write_sample(((i as f32 * 0.05).sin() * 6000.0) as i16)
                .unwrap();
        }
        w.finalize().unwrap();
        path
    }

    /// A whole take with a stand-in engine and a stand-in rewrite server:
    /// dictation into an app with a rule, a replacement and a dictionary
    /// word; then Edit selection on text copied when it started.
    #[test]
    fn a_take_goes_from_words_to_finished_text() {
        use crate::polish::tests::{custom_setup, stand_in_server};
        fn answer(system: &str, user: &str) -> String {
            if system.starts_with("You edit text") {
                // "Instruction: make it shorter\n<text>…</text>"
                let text = user
                    .split("<text>")
                    .nth(1)
                    .unwrap_or("")
                    .trim_end_matches("</text>");
                return text.split(',').next().unwrap_or("").to_string() + ".";
            }
            let said = user
                .trim_start_matches("<transcript>")
                .trim_end_matches("</transcript>");
            if system.contains("Format as an email body") {
                format!("Hi,\n\n{said}")
            } else {
                said.to_string()
            }
        }
        let (url, seen) = stand_in_server(answer);
        let mut cfg = Config::default();
        cfg.engine = "groq".into();
        cfg.polish.backend = "custom".into();
        cfg.polish.base_url = custom_setup(&url).base_url;
        cfg.polish.dictionary = vec!["Supabase".into()];
        crate::polish::set_replacement(
            &mut cfg.polish.replacements,
            "my link",
            "https://cal.com/ege",
        );
        crate::polish::add_app_rule(&mut cfg.polish.apps, "com.apple.mail", "Mail");
        cfg.polish.apps[0].style = "email".into();
        let heard = Mutex::new(Vec::new());
        let engine = |_: &str, job: &Job| {
            heard.lock().unwrap().push(job.hint.clone());
            Ok("the supabase notes are at my link".to_string())
        };
        let stage = AtomicU8::new(0);
        let take = TakeJob::from_cfg(&cfg, tone("take"), Some("com.apple.mail".into()), false);
        let done = take.run_with(&stage, engine).unwrap();
        assert_eq!(
            done.text,
            "Hi,\n\nthe supabase notes are at https://cal.com/ege"
        );
        assert_eq!(
            done.raw.as_deref(),
            Some("the supabase notes are at my link")
        );
        assert_eq!(
            heard.lock().unwrap()[0].as_deref(),
            Some("Supabase"),
            "the engine was told the dictionary"
        );
        assert!(seen.lock().unwrap()[0]
            .0
            .contains("Spell these exactly when they occur: Supabase"));
        // Edit selection: the spoken words are the instruction.
        let mut edit = TakeJob::from_cfg(&cfg, tone("edit"), Some("com.apple.mail".into()), true);
        edit.selection = Some("We can meet on Friday, or on Monday if Friday is full".into());
        let done = edit
            .run_with(&stage, |_: &str, _: &Job| Ok("make it shorter".into()))
            .unwrap();
        assert_eq!(done.text, "We can meet on Friday.");
        let (_, user) = seen.lock().unwrap().last().cloned().unwrap();
        assert_eq!(user, "Instruction: make it shorter\n<text>We can meet on Friday, or on Monday if Friday is full</text>");
        // Without a rewrite it says what it needs.
        cfg.polish.backend.clear();
        let mut edit = TakeJob::from_cfg(&cfg, tone("edit2"), None, true);
        edit.selection = Some("text".into());
        assert!(edit
            .run_with(&stage, |_: &str, _: &Job| Ok("shorter".into()))
            .is_err());
    }

    /// Clean mode, all three ways, with a stand-in engine and a stand-in
    /// rewrite server: Always rewrites every take; On a key rewrites only a
    /// marked one; Off never does. Replacements and the dictionary apply to
    /// every take, rewritten or not; with no backend it is Off whatever is set.
    #[test]
    fn a_take_is_cleaned_as_the_clean_mode_says() {
        use crate::config::CleanMode;
        use crate::polish::tests::{custom_setup, stand_in_server};
        fn shout(_: &str, user: &str) -> String {
            user.trim_start_matches("<transcript>")
                .trim_end_matches("</transcript>")
                .to_uppercase()
        }
        let (url, seen) = stand_in_server(shout);
        let mut cfg = Config::default();
        cfg.engine = "groq".into();
        cfg.polish.backend = "custom".into();
        cfg.polish.base_url = custom_setup(&url).base_url;
        cfg.polish.dictionary = vec!["Supabase".into()];
        crate::polish::set_replacement(
            &mut cfg.polish.replacements,
            "my link",
            "https://cal.com/ege",
        );
        let said = |_: &str, _: &Job| Ok("the supabass notes are at my link".to_string());
        let stage = AtomicU8::new(0);
        let take = |cfg: &Config, marked: bool| {
            let mut job = TakeJob::from_cfg(cfg, tone("clean-mode"), None, false);
            if marked {
                job.clean = crate::polish::cleans(cfg, true);
            }
            let calls = seen.lock().unwrap().len();
            let done = job.run_with(&stage, said).unwrap();
            let sent = seen.lock().unwrap().len() > calls;
            // Said to be cleaning up only when it is.
            assert_eq!(stage.load(Ordering::Relaxed) == STAGE_POLISHING, sent);
            (done.text, sent)
        };
        const RAW: &str = "the Supabase notes are at https://cal.com/ege";
        const CLEANED: &str = "THE SUPABASS NOTES ARE AT https://cal.com/ege";
        assert_eq!(cfg.polish.clean, CleanMode::Always, "the default");
        assert_eq!(take(&cfg, false), (CLEANED.to_string(), true));
        cfg.polish.clean = CleanMode::Key;
        assert_eq!(
            take(&cfg, false),
            (RAW.to_string(), false),
            "not marked: raw, never sent"
        );
        assert_eq!(
            take(&cfg, true),
            (CLEANED.to_string(), true),
            "marked: cleaned"
        );
        cfg.polish.clean = CleanMode::Off;
        assert_eq!(take(&cfg, false), (RAW.to_string(), false));
        assert_eq!(
            take(&cfg, true),
            (RAW.to_string(), false),
            "a mark means nothing when off"
        );
        // No backend: nothing is cleaned in any mode.
        cfg.polish.backend.clear();
        for mode in [CleanMode::Always, CleanMode::Key] {
            cfg.polish.clean = mode;
            assert_eq!(take(&cfg, true), (RAW.to_string(), false), "{mode:?}");
        }
        assert!(
            !crate::polish::clean_on_key(&cfg),
            "no backend: the clean key means nothing"
        );
        // Edit selection rewrites whatever the mode.
        cfg.polish.backend = "custom".into();
        cfg.polish.clean = CleanMode::Off;
        let mut edit = TakeJob::from_cfg(&cfg, tone("clean-edit"), None, true);
        edit.selection = Some("text".into());
        assert!(!edit.clean);
        assert!(edit
            .run_with(&stage, |_: &str, _: &Job| Ok("shorter".into()))
            .is_ok());
        assert!(seen
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .1
            .starts_with("Instruction: shorter"));
        // A file follows the mode as a take nobody marked.
        cfg.polish.clean = CleanMode::Key;
        assert!(FileJob::from_cfg(&cfg, tone("clean-file"))
            .setup
            .backend
            .is_empty());
        cfg.polish.clean = CleanMode::Always;
        assert_eq!(
            FileJob::from_cfg(&cfg, tone("clean-file")).setup.backend,
            "custom"
        );
    }

    /// Commands are carried out before replacements and the rewrite, the
    /// original words are kept, and Return is asked for only when it is on.
    #[test]
    fn spoken_commands_shape_a_take() {
        let mut cfg = Config::default();
        cfg.engine = "groq".into();
        crate::polish::set_replacement(
            &mut cfg.polish.replacements,
            "my link",
            "https://cal.com/ege",
        );
        let stage = AtomicU8::new(0);
        let said = "It is at my link. New line. Come at four, scratch that, at five. Send it.";
        let take = |cfg: &Config, said: &str| {
            let said = said.to_string();
            TakeJob::from_cfg(cfg, tone("commands"), None, false)
                .run_with(&stage, move |_: &str, _: &Job| Ok(said.clone()))
                .unwrap()
        };
        let done = take(&cfg, said);
        assert_eq!(
            done.text,
            "It is at https://cal.com/ege.\nAt five. Send it."
        );
        assert_eq!(done.raw.as_deref(), Some(said));
        assert!(!done.press_enter);
        cfg.commands.send = true;
        let done = take(&cfg, said);
        assert!(done.press_enter && done.text.ends_with("At five."));
        // Everything taken back: no text, and the words are still there.
        let done = take(&cfg, "Come at four. Scratch that.");
        assert!(done.text.is_empty() && done.raw.is_some());
        cfg.commands.on = false;
        assert!(take(&cfg, said).text.contains("New line."));
    }

    /// Subtitles land beside the file, the dictionary is applied, and the
    /// rewrite is not asked.
    #[test]
    fn a_file_becomes_subtitles() {
        let wav = tone("subtitles");
        let voiced = crate::pauses::tests::voice(3000);
        crate::audio::write_private_wav(&wav, &voiced).unwrap();
        let srt = wav.with_extension("srt");
        let _ = std::fs::remove_file(&srt);
        let mut job = job(wav.clone(), "whistle");
        job.setup.words = vec!["Supabase".into()];
        job.setup.backend = "custom".into();
        job.setup.base_url = "http://127.0.0.1:1".into();
        job.timed = Some(Timed {
            format: Format::Srt,
            to: None,
        });
        let percent = job.percent.clone();
        let done = job
            .run_with(
                &AtomicU8::new(0),
                &AtomicBool::new(false),
                |_: &str, _: &Job| Ok("we use supabase".into()),
            )
            .unwrap();
        assert_eq!(done.saved.as_deref(), Some(srt.as_path()));
        assert_eq!(
            (done.text.as_str(), done.warning),
            ("we use Supabase", None)
        );
        assert_eq!(percent.load(Ordering::Relaxed), 100);
        let text = std::fs::read_to_string(&srt).unwrap();
        assert!(text.starts_with("1\n00:00:00,000 --> 00:00:03,"), "{text}");
        assert!(wav.exists(), "the file itself is left alone");
        let _ = std::fs::remove_file(wav);
        let _ = std::fs::remove_file(srt);
    }

    fn job(path: PathBuf, engine: &str) -> FileJob {
        FileJob {
            path,
            timed: None,
            percent: Default::default(),
            engine: engine.into(),
            model: "m".into(),
            language: None,
            api_key: Some("k".into()),
            setup: crate::polish::Setup::from_cfg(&Config::default(), None),
        }
    }

    /// A file goes to the engine and its words come back; a cloud engine is
    /// handed a compressed file, never the wav; the original stays.
    #[test]
    fn a_file_comes_back_as_its_words() {
        let wav = tone("words");
        let seen = Mutex::new(Vec::new());
        let stage = AtomicU8::new(0);
        let done = job(wav.clone(), "groq")
            .run_with(&stage, &AtomicBool::new(false), |engine, job| {
                seen.lock().unwrap().push((
                    engine.to_string(),
                    crate::media::ext_of(&job.wav),
                    job.wav.exists(),
                ));
                Ok("hello\nfrom a file".into())
            })
            .unwrap();
        assert_eq!(done.text, "hello from a file");
        assert_eq!(
            *seen.lock().unwrap(),
            vec![("groq".to_string(), "m4a".to_string(), true)]
        );
        assert!(wav.exists());
        // Cancelled before it starts: nothing reaches the engine.
        let calls = Mutex::new(0);
        let e = job(wav.clone(), "whispercpp").run_with(&stage, &AtomicBool::new(true), |_, _| {
            *calls.lock().unwrap() += 1;
            Ok(String::new())
        });
        assert_eq!(e.err().as_deref(), Some(CANCELLED));
        assert_eq!(*calls.lock().unwrap(), 0);
        // An engine error names the file, on one line.
        let e = job(wav.clone(), "whispercpp").run_with(&stage, &AtomicBool::new(false), |_, _| {
            Err("model\nmissing".into())
        });
        assert_eq!(e.err().as_deref(), Some("words.wav: model missing"));
        let _ = std::fs::remove_dir_all(wav.parent().unwrap());
    }

    #[test]
    fn destination_says_what_leaves_the_machine() {
        let here = if cfg!(target_os = "macos") {
            "on this Mac"
        } else {
            "on this computer"
        };
        let mut cfg = Config::default();
        cfg.engine = "whispercpp".into();
        assert_eq!(destination(&cfg), here);
        cfg.polish.backend = "ollama".into();
        assert_eq!(destination(&cfg), here);
        cfg.polish.backend = "custom".into();
        cfg.polish.base_url = "http://127.0.0.1:8080/v1".into();
        assert_eq!(destination(&cfg), here);
        cfg.polish.base_url = "https://llm.example.com/v1".into();
        assert_eq!(destination(&cfg), "text → llm.example.com");
        cfg.engine = "groq".into();
        cfg.polish.backend = "openrouter".into();
        cfg.api_keys.insert("openrouter".into(), "k".into());
        assert_eq!(destination(&cfg), "audio → Groq · text → OpenRouter");
        cfg.polish.backend = String::new();
        assert_eq!(destination(&cfg), "audio → Groq");
    }
}
