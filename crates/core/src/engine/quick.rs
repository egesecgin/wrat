//! The engine live words run on: whatever fast one is already on this
//! machine. Nothing here downloads anything or leaves the machine.

use crate::config::Config;
use std::sync::atomic::AtomicBool;

/// Whisper models small enough to keep up with someone talking, fastest
/// first. The ones that end in `.en` know English only.
const SMALL: [&str; 7] = [
    "tiny.en-q5_1",
    "tiny.en",
    "tiny-q5_1",
    "tiny",
    "base.en-q5_1",
    "base.en",
    "base",
];

/// A fast engine that is here and speaks the configured language.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Quick {
    Whistle,
    /// A whisper.cpp model, by its library id.
    Whisper(&'static str),
}

impl Quick {
    /// How much of the time may go into passes over a phrase that is still
    /// being said. A pass of Whisper costs the same however short the phrase
    /// is, so it needs more to keep up at all.
    pub fn share(&self) -> f32 {
        match self {
            Quick::Whistle => 0.14,
            Quick::Whisper(_) => 0.5,
        }
    }
}

/// The fastest engine for `cfg`'s language, if one is here.
pub(crate) fn choose(cfg: &Config) -> Option<Quick> {
    pick(
        cfg.language.as_deref(),
        super::whistle::available().is_ok(),
        super::WHISPER_LINKED && super::whisper_cpp::available().is_ok(),
        |id| super::library::whisper_cpp_path(id).is_file(),
    )
}

fn pick(
    language: Option<&str>,
    whistle: bool,
    whisper: bool,
    here: impl Fn(&str) -> bool,
) -> Option<Quick> {
    if whistle && language.is_none_or(super::whistle::speaks) {
        return Some(Quick::Whistle);
    }
    if !whisper {
        return None;
    }
    let english = |id: &str| id.contains(".en");
    let find = |want: &dyn Fn(&str) -> bool| SMALL.iter().find(|id| want(id) && here(id));
    match language {
        Some("en") => find(&|_| true),
        Some(_) => find(&|id| !english(id)),
        // No language set: a model for all of them, else the English one,
        // which is what the take itself would run on too.
        None => find(&|id| !english(id)).or_else(|| find(&english)),
    }
    .map(|id| Quick::Whisper(id))
}

/// A word, and when it was said where the engine tells: from and to, in
/// seconds into what it was given.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Word {
    pub text: String,
    pub time: Option<(f64, f64)>,
}

/// The words of a text, without times.
pub(crate) fn words(text: &str) -> Vec<Word> {
    text.split_whitespace()
        .map(|w| Word {
            text: w.to_string(),
            time: None,
        })
        .collect()
}

/// A `Quick` with what it keeps between passes.
pub(crate) struct Ear {
    quick: Quick,
    language: Option<String>,
    /// Whistle reads a file; the same one is written over for every pass.
    wav: std::path::PathBuf,
    #[cfg(feature = "whisper")]
    whisper: Option<super::whisper_cpp::Small>,
}

impl Ear {
    pub fn new(quick: Quick, language: Option<String>) -> Ear {
        Ear {
            quick,
            language,
            wav: crate::take::new_recording_path().with_extension("live.wav"),
            #[cfg(feature = "whisper")]
            whisper: None,
        }
    }

    /// The words in `samples` (16 kHz mono). `stop` cuts it short within a
    /// few milliseconds; what comes back then is of no use.
    pub fn hear(&mut self, samples: &[f32], stop: &AtomicBool) -> Result<Vec<Word>, String> {
        let text = match &self.quick {
            Quick::Whistle => {
                crate::audio::write_private_wav(&self.wav, samples)?;
                let (text, timed) =
                    super::whistle::hear(&self.wav, self.language.as_deref(), stop)?;
                if !timed.is_empty() && !spoken(&text).is_empty() {
                    return Ok(timed);
                }
                text
            }
            #[cfg(feature = "whisper")]
            Quick::Whisper(id) => {
                if self.whisper.is_none() {
                    self.whisper = Some(super::whisper_cpp::Small::load(id)?);
                }
                let Some(small) = self.whisper.as_mut() else {
                    return Ok(Vec::new());
                };
                small.hear(samples, self.language.as_deref(), stop)?
            }
            #[cfg(not(feature = "whisper"))]
            Quick::Whisper(_) => String::new(),
        };
        Ok(words(&spoken(&text)))
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        if self.quick == Quick::Whistle {
            let _ = std::fs::remove_file(&self.wav);
        }
    }
}

/// `text`, or nothing when all of it is what Whisper writes for sounds:
/// "[BLANK_AUDIO]", "(soft music)", "*coughs*", "♪". With a word outside of
/// them it stays whole: people say things that are written in brackets too.
pub(crate) fn spoken(text: &str) -> String {
    let mut rest = text.trim();
    while let Some(c) = rest.chars().next() {
        let end = match c {
            '[' => ']',
            '(' => ')',
            '*' => '*',
            _ if c.is_alphanumeric() => return super::one_line(text),
            _ => {
                rest = &rest[c.len_utf8()..];
                continue;
            }
        };
        let inside = &rest[c.len_utf8()..];
        match inside.split_once(end) {
            Some((note, after)) if sound(note) => rest = after,
            _ => rest = inside,
        }
    }
    String::new()
}

/// A few words that are no sentence.
fn sound(note: &str) -> bool {
    note.split_whitespace().count() <= 6 && !note.contains(['.', ',', '?', '!'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fastest_engine_that_speaks_the_language_is_picked() {
        let all = |_: &str| true;
        assert_eq!(pick(None, true, true, all), Some(Quick::Whistle));
        assert_eq!(pick(Some("de"), true, true, all), Some(Quick::Whistle));
        // Whistle has no Japanese, and an .en model has only English.
        assert_eq!(
            pick(Some("ja"), true, true, all),
            Some(Quick::Whisper("tiny-q5_1"))
        );
        let english_only = |id: &str| id == "base.en";
        assert_eq!(pick(Some("ja"), true, true, english_only), None);
        assert_eq!(
            pick(Some("en"), false, true, english_only),
            Some(Quick::Whisper("base.en"))
        );
        assert_eq!(
            pick(None, false, true, english_only),
            Some(Quick::Whisper("base.en"))
        );
        // Only a large model, or a build without whisper.cpp: nothing.
        assert_eq!(pick(None, false, true, |id| id == "large-v3"), None);
        assert_eq!(pick(None, false, false, all), None);
        // Every id is one the library knows.
        for id in SMALL {
            assert!(
                super::super::library::files("whispercpp", id).is_some(),
                "{id}"
            );
        }
    }

    #[test]
    fn notes_about_sounds_are_not_words() {
        assert_eq!(spoken("[BLANK_AUDIO]"), "");
        assert_eq!(spoken("(soft music) [Music] *coughs*"), "");
        assert_eq!(spoken("[ Silence ]."), "");
        assert_eq!(spoken("..."), "");
        assert_eq!(spoken("♪ ♪"), "");
        // Anything with words of its own keeps all of them.
        for said in [
            "The price (including tax) is ninety.",
            "Five * three is fifteen, and Jonas pays the rest.",
            "Option (a is out. We signed with the other firm.",
            "(Yes, that one.)",
            "(soft music) Hello there. [Music]",
        ] {
            assert_eq!(spoken(said), said);
        }
    }
}
