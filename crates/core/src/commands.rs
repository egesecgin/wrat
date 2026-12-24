//! Things you say to shape the text instead of being in it: "new line", "new
//! paragraph", "scratch that", and at the very end "press enter" or "send it".
//!
//! They count only when they stand alone, the way a speech engine writes
//! something said between two pauses: punctuation, a line break or an end of
//! the text on both sides. "A new line of products" and "scratch that itch"
//! are left as they are, and so is a command an engine ran into the words
//! around it. A missed command is a word to delete; a wrong one loses text.

use crate::config::Commands;

/// What a transcript is once the commands in it are carried out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spoken {
    pub text: String,
    /// It ended in "press enter" or "send it": press Return after the paste.
    pub press_enter: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Do {
    Line,
    Paragraph,
    Scratch,
    Enter,
    Send,
}

/// Each command as its words, folded to lower case.
const SAID: [(&[&str], Do); 7] = [
    (&["new", "line"], Do::Line),
    (&["newline"], Do::Line),
    (&["new", "paragraph"], Do::Paragraph),
    (&["scratch", "that"], Do::Scratch),
    (&["press", "enter"], Do::Enter),
    (&["press", "return"], Do::Enter),
    (&["send", "it"], Do::Send),
];

/// Carry out the commands in a transcript, as `cfg` allows.
pub fn apply(raw: &str, cfg: &Commands) -> Spoken {
    let mut spoken = Spoken {
        text: raw.to_string(),
        press_enter: false,
    };
    if !cfg.on {
        return spoken;
    }
    if cfg.send {
        if let Some(text) = without_send(raw) {
            spoken.text = text;
            spoken.press_enter = true;
        }
    }
    if let Some(text) = shaped(&spoken.text) {
        spoken.text = text;
    }
    spoken
}

/// A run of letters and digits, and where it is.
struct Word {
    start: usize,
    end: usize,
    low: String,
}

fn words(text: &str) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut open = false;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() || (matches!(c, '\'' | '\u{2019}') && open) {
            if !open {
                out.push(Word {
                    start: i,
                    end: i,
                    low: String::new(),
                });
            }
            if let Some(w) = out.last_mut() {
                w.end = i + c.len_utf8();
                w.low.extend(c.to_lowercase());
            }
            open = true;
        } else {
            open = false;
        }
    }
    out
}

/// What is between two words.
#[derive(Clone, Copy, PartialEq)]
enum Gap {
    /// The start or the end of the text, or a line break.
    Edge,
    /// A full stop or the like.
    Stop,
    /// "?": nobody asks "New line?" of a machine.
    Question,
    /// A comma, a colon, a dash with room around it.
    Pause,
    /// Nothing that says there was a pause.
    None,
}

fn gap(between: &str, edge: bool) -> Gap {
    if edge || between.contains('\n') {
        // "New line?" at the end is still a question.
        return if between.contains('?') {
            Gap::Question
        } else {
            Gap::Edge
        };
    }
    if between.contains(['?', '？']) {
        Gap::Question
    } else if between.contains(['.', '!', '…', '。', '！']) {
        Gap::Stop
    } else if between.contains([',', ';', ':', '—', '–', '、', '，'])
        || between.contains(" - ")
        || between.contains("- ")
    {
        Gap::Pause
    } else {
        Gap::None
    }
}

/// The command `all[at..]` starts with, how many words it takes, and what is
/// on either side of it.
fn command_at(text: &str, all: &[Word], at: usize) -> Option<(Do, usize, Gap, Gap)> {
    let (said, what) = SAID.iter().find(|(said, _)| {
        all.len() >= at + said.len()
            && said.iter().zip(&all[at..]).all(|(s, w)| *s == w.low)
            // "new-line" is one way to write it, "new, line" is not.
            && all[at..at + said.len()]
                .windows(2)
                .all(|w| matches!(&text[w[0].end..w[1].start], " " | "-"))
    })?;
    let n = said.len();
    let before = match at.checked_sub(1) {
        Some(p) => gap(&text[all[p].end..all[at].start], false),
        None => Gap::Edge,
    };
    let last = &all[at + n - 1];
    let after = match all.get(at + n) {
        Some(next) => gap(&text[last.end..next.start], false),
        None => gap(&text[last.end..], true),
    };
    Some((*what, n, before, after))
}

/// Whether the command at `all[at]` is talked about instead of given: in a
/// quote, or after "he said" and the like.
fn told(text: &str, all: &[Word], at: usize) -> bool {
    const SAYING: [&str; 14] = [
        "said", "says", "say", "saying", "called", "told", "asked", "shouted", "typed", "wrote",
        "writes", "reads", "heard", "goes",
    ];
    let quote = |c: char| matches!(c, '"' | '“' | '”' | '„' | '«' | '»');
    let start = all[at].start;
    let quoted = text[..start].matches(quote).count() % 2 == 1 && text[start..].contains(quote);
    let said = at.checked_sub(1).is_some_and(|p| {
        SAYING.contains(&all[p].low.as_str())
            && matches!(gap(&text[all[p].end..start], false), Gap::Pause)
    });
    quoted || said
}

/// Whether "scratch that" at `all[at]` is part of what is being told to
/// someone, going by the words around it.
fn scratch_goes_on(text: &str, all: &[Word], at: usize, before: Gap, after: Gap) -> bool {
    /// Nobody goes on like this after taking a sentence back.
    const NEXT: [&str; 6] = ["and", "then", "or", "too", "also", "again"];
    /// The same, when there is only a comma: a new sentence can start so.
    const NEXT_CLAUSE: [&str; 9] = [
        "but", "because", "if", "unless", "until", "while", "though", "so", "first",
    ];
    /// "If the label is wrong, scratch that."
    const WHEN: [&str; 9] = [
        "if", "when", "whenever", "once", "unless", "before", "after", "while", "should",
    ];
    let next = all.get(at + 2).map_or("", |w| w.low.as_str());
    if NEXT.contains(&next) || (after == Gap::Pause && NEXT_CLAUSE.contains(&next)) {
        return true;
    }
    if before != Gap::Pause {
        return false;
    }
    // "The sign says: scratch that."
    if at > 0 && text[all[at - 1].end..all[at].start].contains(':') {
        return true;
    }
    let sentence = last_break(&text[..all[at].start]);
    all.iter()
        .find(|w| w.start >= sentence)
        .is_some_and(|w| WHEN.contains(&w.low.as_str()))
}

/// The text without the "press enter" or "send it" it ends in. Alone in a
/// take they are the message itself.
fn without_send(text: &str) -> Option<String> {
    let all = words(text);
    let at = all.len().checked_sub(2)?;
    let (what, _, before, after) = command_at(text, &all, at)?;
    let before = if at == 0 { Gap::None } else { before };
    let counts = match what {
        // "When you are done, press enter." and "Write the letter, send it."
        // are instructions to someone else: only a sentence of its own is one
        // to wrat.
        Do::Enter | Do::Send => matches!(before, Gap::Edge | Gap::Stop | Gap::Question),
        _ => false,
    };
    if !counts || after != Gap::Edge || told(text, &all, at) {
        return None;
    }
    let left = text[..all[at].start].trim_end();
    let left = left
        .trim_end_matches([',', ';', ':', '-', '—', '–', '、', '，'])
        .trim_end();
    Some(left.to_string())
}

/// The text with its line breaks made and its scratched parts gone, or None
/// when there is no command in it.
fn shaped(text: &str) -> Option<String> {
    let all = words(text);
    let mut out = String::new();
    let mut from = 0;
    let mut at = 0;
    let mut any = false;
    while at < all.len() {
        let found = command_at(text, &all, at).filter(|(what, _, before, after)| {
            let shapes = !matches!(what, Do::Enter | Do::Send);
            let alone = *before != Gap::None && !matches!(after, Gap::None | Gap::Question);
            let meant = || match what {
                Do::Scratch => !scratch_goes_on(text, &all, at, *before, *after),
                _ => true,
            };
            shapes && alone && !told(text, &all, at) && meant()
        });
        let Some((what, n, ..)) = found else {
            at += 1;
            continue;
        };
        any = true;
        // The punctuation after a command belongs to it, and so do the breaks
        // around one an engine put on a line of its own.
        add(&mut out, text[from..all[at].start].trim_end());
        from = all[at + n - 1].end;
        from = text.len() - after_command(&text[from..]).len();
        at += n;
        match what {
            Do::Scratch => scratch(&mut out),
            _ => {
                let kept = out
                    .trim_end_matches([' ', ',', ';', '-', '—', '–', '、', '，'])
                    .len();
                out.truncate(kept);
                // Nothing to break from at the very start.
                if !out.is_empty() {
                    out.push_str(if what == Do::Line { "\n" } else { "\n\n" });
                }
            }
        }
    }
    if !any {
        return None;
    }
    add(&mut out, &text[from..]);
    Some(out.trim().to_string())
}

/// What follows a command, without the punctuation that ends it. A sign
/// that belongs to the next word ("$50", "-12", "¿Dónde") stays.
fn after_command(rest: &str) -> &str {
    let ends = |c: char| {
        matches!(
            c,
            '.' | ',' | ';' | ':' | '!' | '…' | '。' | '！' | '、' | '，'
        )
    };
    let next = rest.trim_start();
    let left = next.trim_start_matches(ends);
    let ended = left.len() < next.len();
    // " .5" is a number after a space, "." right after the command its end.
    if ended
        && (next.len() == rest.len() || left.is_empty() || left.starts_with(char::is_whitespace))
    {
        return left.trim_start();
    }
    // "New line - second point": a dash with room around it.
    let dash = next.trim_start_matches(['-', '—', '–']);
    if dash.len() < next.len() && dash.starts_with(char::is_whitespace) {
        return dash.trim_start();
    }
    next
}

/// Put more text after what is there, with a capital where a sentence or a
/// line now starts.
fn add(out: &mut String, more: &str) {
    let more = more.trim_matches(' ');
    if more.is_empty() {
        return;
    }
    let starts = out.is_empty() || out.ends_with('\n') || ends_sentence(out);
    if !out.is_empty() && !out.ends_with('\n') && !more.starts_with('\n') {
        out.push(' ');
    }
    // "iPhone" and "wrat.app" are written as they are.
    let word = more.split_whitespace().next().unwrap_or_default();
    let word = word.trim_end_matches(|c: char| !c.is_alphanumeric());
    let plain = !word.contains(|c: char| c.is_uppercase() || c == '.');
    let mut chars = more.chars();
    match chars.next() {
        Some(first) if starts && plain => {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
        _ => out.push_str(more),
    }
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(['"', '”', ')', ' '])
        .ends_with(['.', '!', '?', '…', '。', '！', '？'])
}

/// Take back the last sentence, or a line break when that was the last thing
/// said. "No, scratch that" means what came before the "no".
fn scratch(out: &mut String) {
    /// What people say on the way to it.
    const OH: [&str; 14] = [
        "no", "oh", "wait", "actually", "sorry", "hmm", "uh", "um", "okay", "ok", "well", "and",
        "nope", "ah",
    ];
    if out.ends_with('\n') {
        let kept = out.trim_end_matches('\n').len();
        out.truncate(kept);
        return;
    }
    loop {
        let from = last_break(out);
        let gone = words(&out[from..]);
        let only_oh = !gone.is_empty() && gone.iter().all(|w| OH.contains(&w.low.as_str()));
        out.truncate(from);
        if !only_oh || out.is_empty() || out.ends_with('\n') {
            break;
        }
    }
    let kept = out.trim_end_matches(' ').len();
    out.truncate(kept);
}

/// Where the last sentence of `text` starts: after the line break or full
/// stop before it. "3.5" and "wrat.app" have a full stop in them, not after,
/// and the one of "Dr. Smith" ends nothing.
fn last_break(text: &str) -> usize {
    const SHORT: [&str; 13] = [
        "dr", "mr", "mrs", "ms", "prof", "st", "vs", "nr", "ca", "bzw", "e.g", "i.e", "z.b",
    ];
    let short = |upto: usize| {
        let word = text[..upto].rsplit([' ', '\n', '(']).next().unwrap_or("");
        word.strip_suffix('.')
            .is_some_and(|w| SHORT.contains(&w.to_lowercase().as_str()))
    };
    let body = text.trim_end_matches(|c: char| c == ' ' || (!c.is_alphanumeric() && c != '\n'));
    let mut from = 0;
    let mut stop = false;
    for (i, c) in body.char_indices() {
        if c == '\n' {
            from = i + 1;
            stop = false;
        } else if matches!(c, '。' | '！' | '？') {
            from = i + c.len_utf8();
        } else if stop && c == ' ' {
            if !short(i) {
                from = i + 1;
            }
            stop = false;
        } else {
            // A closing quote after the full stop is still the end of it.
            let closes = matches!(c, '"' | '”' | ')');
            stop = matches!(c, '.' | '!' | '?' | '…') || (stop && closes);
        }
    }
    from
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Commands = Commands {
        on: true,
        send: true,
    };

    #[track_caller]
    fn becomes(said: &str, want: &str) {
        let got = apply(said, &ALL);
        assert_eq!(got.text, want, "from {said:?}");
        assert!(!got.press_enter, "{said:?} pressed enter");
    }

    #[test]
    fn line_breaks_however_the_engine_writes_them() {
        for said in [
            "First point. New line. Second point.",
            "First point. New line, second point.",
            "First point. new line. second point.",
            "First point. New Line. Second point.",
            "First point. Newline. Second point.",
            "First point. New-line. Second point.",
            "First point. New line! Second point.",
            "First point. New line: second point.",
            "First point.\nNew line\nsecond point.",
            "First point. — New line — second point.",
        ] {
            let got = apply(said, &ALL).text;
            assert_eq!(got, "First point.\nSecond point.", "from {said:?}");
        }
        becomes(
            "First point, new line, second point.",
            "First point\nSecond point.",
        );
        becomes(
            "Hi Mira. New paragraph. The train was late. New paragraph. See you.",
            "Hi Mira.\n\nThe train was late.\n\nSee you.",
        );
        becomes("One. New line. New line. Two.", "One.\n\nTwo.");
        becomes("Is it late? New line. Yes.", "Is it late?\nYes.");
        becomes("Look: new line, eggs.", "Look:\nEggs.");
        // Nothing to break from or to.
        becomes("New line. Hello.", "Hello.");
        becomes("Hello. New line.", "Hello.");
        becomes("New line.", "");
        // What follows keeps its opening quote.
        becomes(
            "She said. New line. \"Hello there.\"",
            "She said.\n\"Hello there.\"",
        );
        // So does everything else that is not the command's own.
        becomes("Lunch. New line. $50 for food.", "Lunch.\n$50 for food.");
        becomes("Oslo. New line. -12 degrees.", "Oslo.\n-12 degrees.");
        becomes("Oslo, new line, -12 degrees.", "Oslo\n-12 degrees.");
        becomes("Hola. New line. ¿Dónde estás?", "Hola.\n¿Dónde estás?");
        becomes("Tags. New line. #urgent, @mira.", "Tags.\n#urgent, @mira.");
        becomes("Paths. New line. /usr/bin.", "Paths.\n/usr/bin.");
        becomes("Jo did. Scratch that. €20 is gone.", "€20 is gone.");
        becomes("One. New line... Two.", "One.\nTwo.");
        becomes("One. New line - two.", "One.\nTwo.");
        becomes("Water. New line. .5 liters.", "Water.\n.5 liters.");
        // A name keeps the case it has.
        becomes("Up. New line. iPhone sales.", "Up.\niPhone sales.");
        becomes("Up. New line. wrat.app is.", "Up.\nwrat.app is.");
    }

    #[test]
    fn scratching_takes_back_the_last_sentence() {
        becomes(
            "The train was late. I blame the driver. Scratch that. It was the snow.",
            "The train was late. It was the snow.",
        );
        becomes("Come at four, scratch that, at five.", "At five.");
        becomes(
            "See you there. Come at four, scratch that, come at five.",
            "See you there. Come at five.",
        );
        becomes("Come at four. Scratch that.", "");
        becomes("One. Two. Three. Scratch that. Scratch that.", "One.");
        becomes("Scratch that. Hello.", "Hello.");
        // Only back to the last line break.
        becomes(
            "Milk. New line. Eggs and flour, scratch that, bread.",
            "Milk.\nBread.",
        );
        // Right after a break it takes back the break.
        becomes("Milk. New line. Scratch that. Eggs.", "Milk. Eggs.");
        // The "no" on the way there is not the sentence meant.
        becomes(
            "The train was late. Come at four. No, scratch that. Come at five.",
            "The train was late. Come at five.",
        );
        becomes(
            "Come at four. Oh wait, scratch that. Come at five.",
            "Come at five.",
        );
        // A full stop inside a number or a name does not end a sentence.
        becomes(
            "Hello. It costs 3.5 on wrat.app today. Scratch that. It is free.",
            "Hello. It is free.",
        );
        becomes(
            "Hello. \"Go away.\" Scratch that. Come in.",
            "Hello. Come in.",
        );
        // Nor does the one of a title.
        becomes("I met Dr. Smith. Scratch that. I met Jo.", "I met Jo.");
        // These can start what is said instead.
        becomes("Come at four, scratch that, after five.", "After five.");
        becomes(
            "Come at four. Scratch that. If you can, at five.",
            "If you can, at five.",
        );
        becomes(
            "Come at four. Scratch that. But bring milk.",
            "But bring milk.",
        );
    }

    #[test]
    fn words_that_only_look_like_commands_stay() {
        for said in [
            "We have a new line of products.",
            "The new line, which opens in May, is long.",
            "It needs a new line.",
            "Start a new paragraph here.",
            "New line managers start on Monday.",
            "He started on the new line. It was late.",
            "A brand-new line. Really.",
            "New line?",
            "Is that the new line? Yes.",
            "Scratch that itch.",
            "You can scratch that, I think.",
            "Can you scratch that?",
            "I had to scratch that off the list.",
            "If the label is wrong, scratch that, and start over.",
            "When the label is wrong, scratch that.",
            "It is late. If it rains, scratch that, please.",
            "Take the old one, scratch that, then paint it.",
            "Sand it, scratch that, or leave it.",
            "Read the notes, scratch that, but keep the title.",
            "Wipe it, scratch that, until it shines.",
            "Buy the lamp. Scratch that, too.",
            "He said, \"Scratch that,\" and left the room.",
            "He said, “Scratch that.” I did not.",
            "Er sagte: „Scratch that.“ Und ging.",
            "She said, scratch that, we are late.",
            "The sign says: scratch that.",
            "She wrote \"Hello. New line. Bye.\" on the board.",
            "The key says, \"Press enter.\"",
            "Something new, line by line.",
            "The newline character.",
            "Press enter to continue.",
            "Then press enter, and wait for it.",
            "You have to press enter.",
            "When you are done, press enter.",
            "Type your password and, when it asks, press enter.",
            "Last step: press return.",
            "Can you send it?",
            "Please send it.",
            "I will send it.",
            "Write the letter to Jonas, send it.",
            "Send it to Mira.",
            "Send it. Then call me.",
            // Alone, it is the message.
            "Send it.",
            "Press enter.",
            "",
            "  ",
            "...",
        ] {
            becomes(said, said);
        }
    }

    #[test]
    fn a_final_send_leaves_the_text_and_presses_enter() {
        for (said, want) in [
            ("See you at five. Send it.", "See you at five."),
            ("See you at five. send it", "See you at five."),
            ("See you at five? Send it!", "See you at five?"),
            ("See you at five. Press enter.", "See you at five."),
            ("See you at five\npress Enter", "See you at five"),
            ("See you at five. Press return.", "See you at five."),
            ("One. New line. Two. Send it.", "One.\nTwo."),
            ("One, scratch that, two. Press enter.", "Two."),
        ] {
            let got = apply(said, &ALL);
            assert_eq!(
                (got.text.as_str(), got.press_enter),
                (want, true),
                "{said:?}"
            );
        }
        // Off until it is turned on; and with commands off, nothing is.
        let said = "One. New line. Two. Send it.";
        let quiet = apply(said, &Commands::default());
        assert_eq!(
            (quiet.text.as_str(), quiet.press_enter),
            ("One.\nTwo. Send it.", false)
        );
        let off = Commands {
            on: false,
            send: true,
        };
        assert_eq!(apply(said, &off).text, said);
        assert!(!apply(said, &off).press_enter);
    }
}
