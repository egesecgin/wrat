//! Searching what you said: an index of the history built once, in memory,
//! and kept up to date as takes land, so a search can run on every keystroke
//! at tens of thousands of entries. The app's History page and `wrat history`
//! both search through this.
//!
//! The rules, the same everywhere:
//! - Case and accents don't matter: "Café" finds "cafe" and the other way round.
//! - Every word must match, in any order. A word matches the start of a word
//!   ("meet" finds "meeting"); three letters or more also match inside one
//!   ("book" finds "notebook").
//! - "Quoted words" match as a phrase, those words in that order. While the
//!   closing quote is still to come, its last word may be unfinished.
//! - Words of five letters or more also find a word one typo away (a letter
//!   wrong, missing, extra or two swapped, after the first letter), also as
//!   the start of a longer word.
//! - Results come best match first (start of a word, then inside one, then a
//!   typo), newest first within each.

use crate::history::{self, Entry};
use std::collections::HashMap;
use std::ops::Range;

/// How well a word matched: higher is better, 0 is no match.
const START: u8 = 3;
const INSIDE: u8 = 2;
const TYPO: u8 = 1;

/// Shortest word that matches inside other words, and shortest that forgives
/// a typo.
const INSIDE_MIN: usize = 3;
const TYPO_MIN: usize = 5;

// ── folding ─────────────────────────────────────────────────────────────────

/// The letters `c` stands for once case and accents are gone.
fn fold_char(c: char, out: &mut String) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
        return;
    }
    let plain: &str = match c as u32 {
        0xC0..=0xC5 | 0xE0..=0xE5 | 0x100..=0x105 => "a",
        0xC6 | 0xE6 => "ae",
        0xC7 | 0xE7 | 0x106..=0x10D => "c",
        0xD0 | 0xF0 | 0x10E..=0x111 => "d",
        0xC8..=0xCB | 0xE8..=0xEB | 0x112..=0x11B => "e",
        0x11C..=0x123 => "g",
        0x124..=0x127 => "h",
        0xCC..=0xCF | 0xEC..=0xEF | 0x128..=0x131 => "i",
        0x132 | 0x133 => "ij",
        0x134 | 0x135 => "j",
        0x136..=0x138 => "k",
        0x139..=0x142 => "l",
        0xD1 | 0xF1 | 0x143..=0x14B => "n",
        0xD2..=0xD6 | 0xD8 | 0xF2..=0xF6 | 0xF8 | 0x14C..=0x151 => "o",
        0x152 | 0x153 => "oe",
        0x154..=0x159 => "r",
        0x15A..=0x161 | 0x17F | 0x218 | 0x219 => "s",
        0xDF | 0x1E9E => "ss",
        0x162..=0x167 | 0x21A | 0x21B => "t",
        0xDE | 0xFE => "th",
        0xD9..=0xDC | 0xF9..=0xFC | 0x168..=0x173 => "u",
        0x174 | 0x175 => "w",
        0xDD | 0xFD | 0xFF | 0x176..=0x178 => "y",
        0x179..=0x17E => "z",
        // Accents written as separate marks (decomposed text): dropped.
        0x300..=0x36F => "",
        _ => {
            out.extend(c.to_lowercase());
            return;
        }
    };
    out.push_str(plain);
}

/// `s` with case and accents gone, the form everything is compared in.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        fold_char(c, &mut out);
    }
    out
}

fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}' | '\u{02BC}')
}

/// The words of `text`, folded, each with the bytes of `text` it came from.
/// Letters and digits make words; an apostrophe inside a word is dropped
/// ("don't" is "dont"), anything else ends the word.
fn words(text: &str, mut each: impl FnMut(Range<usize>, &str)) {
    let mut word = String::new();
    let mut folded = String::new();
    let mut span = 0..0;
    for (i, c) in text.char_indices() {
        if is_apostrophe(c) && !word.is_empty() {
            continue;
        }
        folded.clear();
        fold_char(c, &mut folded);
        let end = i + c.len_utf8();
        if folded.is_empty() {
            // A combining accent belongs to the word it follows.
            if !word.is_empty() {
                span.end = end;
            }
            continue;
        }
        for f in folded.chars() {
            if f.is_alphanumeric() {
                if word.is_empty() {
                    span.start = i;
                }
                word.push(f);
                span.end = end;
            } else if !word.is_empty() {
                each(span.clone(), &word);
                word.clear();
            }
        }
    }
    if !word.is_empty() {
        each(span, &word);
    }
}

fn folded_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    words(text, |_, w| out.push(w.to_string()));
    out
}

// ── one word against another ────────────────────────────────────────────────

/// `a` and `b` are at most one edit apart: one letter changed, added,
/// removed, or two neighbours swapped.
fn one_edit<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    let (a, b) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if b.len() - a.len() > 1 {
        return false;
    }
    let same = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    if same == a.len() {
        return true;
    }
    let (ra, rb) = (&a[same..], &b[same..]);
    if a.len() == b.len() {
        // Changed, or swapped with the next one.
        ra[1..] == rb[1..]
            || (ra.len() >= 2 && ra[0] == rb[1] && ra[1] == rb[0] && ra[2..] == rb[2..])
    } else {
        // One more letter in the longer.
        ra == &rb[1..]
    }
}

/// `term` (five letters or more) is a typo of `word`, or of how `word` starts.
/// The first letter has to be right.
fn typo_of<T: PartialEq + Copy>(term: &[T], word: &[T]) -> bool {
    if term.len() < TYPO_MIN || word.len() + 1 < term.len() || word.first() != term.first() {
        return false;
    }
    let n = term.len();
    one_edit(term, word)
        || [n - 1, n, n + 1]
            .iter()
            .any(|&k| k < word.len() && one_edit(term, &word[..k]))
}

/// How well folded `word` matches folded `term`.
fn word_level(term: &str, word: &str) -> u8 {
    if word.starts_with(term) {
        return START;
    }
    if term.chars().count() >= INSIDE_MIN && word.contains(term) {
        return INSIDE;
    }
    let typo = if term.is_ascii() && word.is_ascii() {
        typo_of(term.as_bytes(), word.as_bytes())
    } else {
        let (t, w): (Vec<char>, Vec<char>) = (term.chars().collect(), word.chars().collect());
        typo_of(&t, &w)
    };
    if typo {
        TYPO
    } else {
        0
    }
}

// ── the query ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
enum Term {
    Word(String),
    /// Words that must come in this order. `open`: the closing quote has not
    /// been typed, so the last word may still be growing.
    Phrase {
        words: Vec<String>,
        open: bool,
    },
}

/// What was typed into the search field, ready to match.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    terms: Vec<Term>,
}

impl Query {
    pub fn parse(typed: &str) -> Query {
        let mut terms = Vec::new();
        let add_words = |text: &str, terms: &mut Vec<Term>| {
            for w in folded_words(text) {
                let term = Term::Word(w);
                if !terms.contains(&term) {
                    terms.push(term);
                }
            }
        };
        let mut rest = typed;
        while let Some(open) = rest.find('"') {
            add_words(&rest[..open], &mut terms);
            let after = &rest[open + 1..];
            let (inside, closed, next) = match after.find('"') {
                Some(close) => (&after[..close], true, &after[close + 1..]),
                None => (after, false, ""),
            };
            let words = folded_words(inside);
            if !words.is_empty() {
                // An open quote whose last word is finished (a space after
                // it) wants that word whole.
                let open = !closed && !inside.ends_with(char::is_whitespace);
                terms.push(Term::Phrase { words, open });
            }
            rest = next;
        }
        add_words(rest, &mut terms);
        Query { terms }
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// The byte ranges of `text` to highlight: every word that matches a word
    /// of the query, every run of words that matches a phrase. Sorted, never
    /// overlapping.
    pub fn highlights(&self, text: &str) -> Vec<Range<usize>> {
        if self.terms.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(Range<usize>, String)> = Vec::new();
        words(text, |r, w| found.push((r, w.to_string())));
        let mut marks: Vec<Range<usize>> = Vec::new();
        for term in &self.terms {
            match term {
                Term::Word(t) => marks.extend(
                    found
                        .iter()
                        .filter(|(_, w)| word_level(t, w) > 0)
                        .map(|(r, _)| r.clone()),
                ),
                Term::Phrase { words, open } => {
                    let k = words.len();
                    for start in 0..found.len().saturating_sub(k - 1) {
                        let fits = words.iter().enumerate().all(|(j, p)| {
                            let w = &found[start + j].1;
                            if *open && j + 1 == k {
                                w.starts_with(p.as_str())
                            } else {
                                w == p
                            }
                        });
                        if fits {
                            marks.push(found[start].0.start..found[start + k - 1].0.end);
                        }
                    }
                }
            }
        }
        marks.sort_by_key(|r| (r.start, r.end));
        let mut merged: Vec<Range<usize>> = Vec::new();
        for r in marks {
            match merged.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        merged
    }
}

// ── filters ─────────────────────────────────────────────────────────────────

/// Where an entry came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Dictated or recorded.
    Spoken,
    /// A transcribed file.
    File,
}

/// Which entries a search looks at, beyond the words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// Only entries at or after this time (seconds since 1970).
    pub since: Option<u64>,
    pub origin: Option<Origin>,
}

// ── the index ───────────────────────────────────────────────────────────────

struct Doc {
    /// Its words, as ids, in the order said: for phrases.
    words: Box<[u32]>,
    timestamp: u64,
    file: bool,
}

/// Every entry of the history, and every word in it with the entries it is in.
pub struct Index {
    /// Oldest first; an entry's id is its place here.
    entries: Vec<Entry>,
    docs: Vec<Doc>,
    /// Every distinct folded word, by id.
    vocab: Vec<Box<str>>,
    ids: HashMap<Box<str>, u32>,
    /// Word ids in the order of their words, for finding the words that start
    /// with something.
    sorted: Vec<u32>,
    /// Every word, each followed by '\n', for finding words that contain
    /// something; `starts[id]` is where word `id` begins.
    blob: String,
    starts: Vec<u32>,
    /// For each word, the entries it is in, ascending.
    postings: Vec<Vec<u32>>,
    /// Entry ids newest first.
    order: Vec<u32>,
    /// How much of the history file has been read, and which file it was.
    read_to: u64,
    identity: Option<u64>,
}

/// What a search found: entry ids, best and newest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hits {
    pub ids: Vec<u32>,
    /// How many of them matched without forgiving a typo.
    pub exact: usize,
}

impl Default for Index {
    fn default() -> Self {
        Index::new()
    }
}

impl Index {
    pub fn new() -> Index {
        Index {
            entries: Vec::new(),
            docs: Vec::new(),
            vocab: Vec::new(),
            ids: HashMap::new(),
            sorted: Vec::new(),
            blob: String::new(),
            starts: Vec::new(),
            postings: Vec::new(),
            order: Vec::new(),
            read_to: 0,
            identity: None,
        }
    }

    /// An index of `entries`, given oldest first (the order of the file).
    pub fn build(entries: Vec<Entry>) -> Index {
        let mut index = Index::new();
        index.extend(entries);
        index
    }

    /// The history file, read once.
    pub fn load() -> Index {
        let mut index = Index::new();
        index.refresh();
        index
    }

    /// Catch up with the history file: entries appended since the last read
    /// are added; a file that was rewritten (a delete, a clear) is read again
    /// whole. Costs one `stat` when nothing changed. Whether anything did.
    pub fn refresh(&mut self) -> bool {
        match history::file_path() {
            Some(path) => self.refresh_from(&path),
            None => false,
        }
    }

    /// `refresh`, from a history file somewhere else.
    pub fn refresh_from(&mut self, path: &std::path::Path) -> bool {
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let identity = history::file_identity(path);
        if len == self.read_to && identity == self.identity {
            return false;
        }
        if len < self.read_to || identity != self.identity {
            // Replaced, or shorter than what was read: start over.
            *self = Index::new();
        }
        self.identity = identity;
        match history::read_from(path, self.read_to) {
            Some((added, read_to)) => {
                self.read_to = read_to;
                self.extend(added);
            }
            None => {
                // Rewritten in place: read it again whole.
                let mut fresh = Index::new();
                if let Some((all, read_to)) = history::read_from(path, 0) {
                    fresh.read_to = read_to;
                    fresh.identity = identity;
                    fresh.extend(all);
                }
                *self = fresh;
            }
        }
        true
    }

    /// Add entries that came after the ones already in (oldest first).
    pub fn extend(&mut self, entries: Vec<Entry>) {
        let fresh = self.vocab.len();
        let many = entries.len() > 64;
        for entry in entries {
            self.add(entry);
        }
        if many {
            self.sorted = (0..self.vocab.len() as u32).collect();
            let vocab = &self.vocab;
            self.sorted
                .sort_unstable_by(|a, b| vocab[*a as usize].cmp(&vocab[*b as usize]));
            self.order = (0..self.docs.len() as u32).collect();
            let docs = &self.docs;
            self.order.sort_by(|a, b| {
                docs[*b as usize]
                    .timestamp
                    .cmp(&docs[*a as usize].timestamp)
                    .then(b.cmp(a))
            });
        } else {
            for id in fresh as u32..self.vocab.len() as u32 {
                let word = &self.vocab[id as usize];
                let at = self
                    .sorted
                    .partition_point(|&o| self.vocab[o as usize] < *word);
                self.sorted.insert(at, id);
            }
        }
    }

    /// One entry, newer than all before it.
    pub fn push(&mut self, entry: Entry) {
        self.extend(vec![entry]);
    }

    fn add(&mut self, entry: Entry) {
        let id = self.docs.len() as u32;
        let mut seq = Vec::new();
        words(&entry.text, |_, w| {
            let word = match self.ids.get(w) {
                Some(&word) => word,
                None => {
                    let word = self.vocab.len() as u32;
                    self.vocab.push(w.into());
                    self.ids.insert(w.into(), word);
                    self.starts.push(self.blob.len() as u32);
                    self.blob.push_str(w);
                    self.blob.push('\n');
                    self.postings.push(Vec::new());
                    word
                }
            };
            let list = &mut self.postings[word as usize];
            if list.last() != Some(&id) {
                list.push(id);
            }
            seq.push(word);
        });
        let doc = Doc {
            words: seq.into(),
            timestamp: entry.timestamp,
            file: entry.source_file().is_some(),
        };
        // Newest first; a take is nearly always the newest there is.
        let at = self.order.partition_point(|&o| {
            let other = self.docs[o as usize].timestamp;
            other > doc.timestamp || (other == doc.timestamp && o > id)
        });
        self.order.insert(at, id);
        self.docs.push(doc);
        self.entries.push(entry);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: u32) -> Option<&Entry> {
        self.entries.get(id as usize)
    }

    /// Every entry, newest first.
    pub fn newest(&self) -> impl Iterator<Item = &Entry> {
        self.order.iter().map(|&id| &self.entries[id as usize])
    }

    /// How many distinct words the history holds.
    pub fn words(&self) -> usize {
        self.vocab.len()
    }

    /// The ids of the words that start with `prefix`.
    fn starting(&self, prefix: &str) -> &[u32] {
        let lo = self
            .sorted
            .partition_point(|&id| *self.vocab[id as usize] < *prefix);
        let hi = lo
            + self.sorted[lo..].partition_point(|&id| self.vocab[id as usize].starts_with(prefix));
        &self.sorted[lo..hi]
    }

    /// How well each entry matches one word of the query, by entry id.
    fn match_word(&self, term: &str, levels: &mut [u8]) {
        let mut mark = |word: u32, level: u8| {
            for &doc in &self.postings[word as usize] {
                let l = &mut levels[doc as usize];
                *l = (*l).max(level);
            }
        };
        for &word in self.starting(term) {
            mark(word, START);
        }
        let n = term.chars().count();
        if n >= INSIDE_MIN {
            for at in memchr::memmem::find_iter(self.blob.as_bytes(), term.as_bytes()) {
                let word = self.starts.partition_point(|&s| s as usize <= at) - 1;
                // A match that runs past its word (only possible across the
                // '\n', which no term holds) or is its start was seen above.
                if self.starts[word] as usize != at {
                    mark(word as u32, INSIDE);
                }
            }
        }
        if n >= TYPO_MIN {
            let first = &term[..term.chars().next().map_or(0, char::len_utf8)];
            for &word in self.starting(first) {
                let w = &self.vocab[word as usize];
                if !w.starts_with(term) && !w.contains(term) && word_level(term, w) == TYPO {
                    mark(word, TYPO);
                }
            }
        }
    }

    /// Which entries hold the phrase.
    fn match_phrase(&self, phrase: &[String], open: bool, levels: &mut [u8]) {
        let k = phrase.len();
        // The ids each place in the phrase may be.
        let mut allowed: Vec<Vec<u32>> = Vec::with_capacity(k);
        for (j, p) in phrase.iter().enumerate() {
            let mut ids = if open && j + 1 == k {
                self.starting(p).to_vec()
            } else {
                self.ids
                    .get(p.as_str())
                    .map(|&id| vec![id])
                    .unwrap_or_default()
            };
            ids.sort_unstable();
            if ids.is_empty() {
                return;
            }
            allowed.push(ids);
        }
        // Look only where the rarest of the exact words is.
        let rarest = allowed
            .iter()
            .filter(|ids| ids.len() == 1)
            .map(|ids| ids[0])
            .min_by_key(|&id| self.postings[id as usize].len());
        let candidates: Vec<u32> = match rarest {
            Some(id) => self.postings[id as usize].clone(),
            None => {
                let mut all: Vec<u32> = allowed[k - 1]
                    .iter()
                    .flat_map(|&id| self.postings[id as usize].iter().copied())
                    .collect();
                all.sort_unstable();
                all.dedup();
                all
            }
        };
        for doc in candidates {
            let seq = &self.docs[doc as usize].words;
            if seq.len() >= k
                && seq.windows(k).any(|win| {
                    win.iter()
                        .zip(&allowed)
                        .all(|(w, ids)| ids.binary_search(w).is_ok())
                })
            {
                levels[doc as usize] = START;
            }
        }
    }

    /// The entries that match `query` and `filter`, best and newest first.
    /// An empty query matches every entry the filter lets through.
    pub fn search(&self, query: &Query, filter: &Filter) -> Hits {
        let keep = |id: u32| {
            let doc = &self.docs[id as usize];
            filter.since.is_none_or(|since| doc.timestamp >= since)
                && match filter.origin {
                    Some(Origin::File) => doc.file,
                    Some(Origin::Spoken) => !doc.file,
                    None => true,
                }
        };
        if query.terms.is_empty() {
            let ids: Vec<u32> = self.order.iter().copied().filter(|&id| keep(id)).collect();
            return Hits {
                exact: ids.len(),
                ids,
            };
        }
        let n = self.docs.len();
        let mut all = vec![u8::MAX; n];
        let mut one = vec![0u8; n];
        for term in &query.terms {
            one.fill(0);
            match term {
                Term::Word(t) => self.match_word(t, &mut one),
                Term::Phrase { words, open } => self.match_phrase(words, *open, &mut one),
            }
            for (a, b) in all.iter_mut().zip(&one) {
                *a = (*a).min(*b);
            }
        }
        let mut by_level: [Vec<u32>; 3] = Default::default();
        for &id in &self.order {
            let level = all[id as usize];
            if level > 0 && keep(id) {
                by_level[(START - level) as usize].push(id);
            }
        }
        let exact = by_level[0].len() + by_level[1].len();
        let [mut ids, inside, typo] = by_level;
        ids.extend(inside);
        ids.extend(typo);
        Hits { ids, exact }
    }
}

// ── dates ───────────────────────────────────────────────────────────────────

/// A moment as the clock on the wall shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Local {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 is Sunday.
    pub weekday: u32,
}

#[cfg(unix)]
fn utc_offset(at: i64) -> i64 {
    // struct tm, as macOS and glibc lay it out.
    #[repr(C)]
    struct Tm {
        sec: i32,
        min: i32,
        hour: i32,
        mday: i32,
        mon: i32,
        year: i32,
        wday: i32,
        yday: i32,
        isdst: i32,
        gmtoff: std::ffi::c_long,
        zone: *const std::ffi::c_char,
    }
    extern "C" {
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
    // SAFETY: localtime_r fills the struct it is given and keeps no pointer to it.
    let done = unsafe { localtime_r(&at, tm.as_mut_ptr()) };
    if done.is_null() {
        return 0;
    }
    // c_long: i64 where wrat runs, but not on every target.
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    // SAFETY: filled in by the successful call above.
    let offset = unsafe { tm.assume_init() }.gmtoff as i64;
    offset
}

#[cfg(windows)]
fn utc_offset(at: i64) -> i64 {
    crate::win::utc_offset(at)
}

/// `timestamp` (seconds since 1970) in the local time zone.
pub fn local(timestamp: u64) -> Local {
    let at = timestamp as i64 + utc_offset(timestamp as i64);
    let (days, secs) = (at.div_euclid(86_400), at.rem_euclid(86_400));
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    Local {
        year,
        month,
        day,
        hour: (secs / 3600) as u32,
        minute: (secs % 3600 / 60) as u32,
        second: (secs % 60) as u32,
        weekday: (days + 4).rem_euclid(7) as u32,
    }
}

/// When the local day that `timestamp` falls in began, `days_back` days earlier.
pub fn day_start(timestamp: u64, days_back: u64) -> u64 {
    let l = local(timestamp);
    let into = u64::from(l.hour * 3600 + l.minute * 60 + l.second);
    timestamp
        .saturating_sub(into)
        .saturating_sub(days_back * 86_400)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// "Today 14:32", "Yesterday 09:05", "Mon 17 Nov 14:32", "3 Mar 2025 08:10".
pub fn date_time(timestamp: u64, now: u64) -> String {
    let (at, today) = (local(timestamp), local(now));
    let clock = format!("{:02}:{:02}", at.hour, at.minute);
    let day = |t: u64| day_start(t, 0);
    if day(timestamp) == day(now) {
        format!("Today {clock}")
    } else if day(timestamp) == day_start(now, 1) {
        format!("Yesterday {clock}")
    } else if at.year == today.year {
        format!(
            "{} {} {} {clock}",
            WEEKDAYS[at.weekday as usize % 7],
            at.day,
            MONTHS[(at.month as usize + 11) % 12]
        )
    } else {
        format!(
            "{} {} {} {clock}",
            at.day,
            MONTHS[(at.month as usize + 11) % 12],
            at.year
        )
    }
}

/// Seconds since 1970, now.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str, timestamp: u64) -> Entry {
        Entry {
            text: text.into(),
            raw: None,
            before: None,
            timestamp,
            engine: "parakeet".into(),
            model: String::new(),
            audio: None,
        }
    }

    /// Texts oldest first, a minute apart; ids are their places.
    fn index(texts: &[&str]) -> Index {
        Index::build(
            texts
                .iter()
                .enumerate()
                .map(|(i, t)| entry(t, 1_700_000_000 + i as u64 * 60))
                .collect(),
        )
    }

    fn find(index: &Index, typed: &str) -> Vec<u32> {
        index.search(&Query::parse(typed), &Filter::default()).ids
    }

    #[test]
    fn folding_drops_case_and_accents() {
        assert_eq!(fold("Café CRÈME Ünïcödé"), "cafe creme unicode");
        assert_eq!(
            fold("Straße Æsir Øre İstanbul ışık şğç"),
            "strasse aesir ore istanbul isik sgc"
        );
        // Accents written as separate marks.
        assert_eq!(folded_words("Cafe\u{301} na\u{308}ive"), ["cafe", "naive"]);
        assert_eq!(
            folded_words("don't, l’heure; e-mail 3.5"),
            ["dont", "lheure", "e", "mail", "3", "5"]
        );
    }

    #[test]
    fn case_and_accents_never_matter() {
        let ix = index(&[
            "The CAFÉ on the corner",
            "nothing here",
            "Señor Müller called",
        ]);
        assert_eq!(find(&ix, "cafe"), [0]);
        assert_eq!(find(&ix, "Café"), [0]);
        assert_eq!(find(&ix, "café"), [0]);
        assert_eq!(find(&ix, "senor muller"), [2]);
        assert_eq!(find(&ix, "MÜLLER"), [2]);
    }

    #[test]
    fn every_word_must_match_in_any_order() {
        let ix = index(&[
            "budget for the meeting",
            "meeting about lunch",
            "the budget is late",
        ]);
        assert_eq!(find(&ix, "meeting budget"), [0]);
        assert_eq!(find(&ix, "budget meeting"), [0]);
        assert_eq!(find(&ix, "budget"), [2, 0]);
        assert!(find(&ix, "budget lunch").is_empty());
    }

    #[test]
    fn words_match_the_start_of_words_and_inside_from_three_letters() {
        let ix = index(&["a notebook", "the books", "bo diddley"]);
        assert_eq!(
            find(&ix, "book"),
            [1, 0],
            "the start of a word first, then inside one"
        );
        assert_eq!(find(&ix, "bo"), [2, 1], "two letters only match the start");
    }

    #[test]
    fn quoted_phrases_match_those_words_in_that_order() {
        let ix = index(&[
            "send the report to Anna",
            "the report, send it to Anna",
            "send the reports",
        ]);
        assert_eq!(
            find(&ix, "\"send the report\""),
            [0],
            "whole words once the quote is closed"
        );
        assert_eq!(
            find(&ix, "\"send the report"),
            [2, 0],
            "still typing: the last word may grow"
        );
        assert_eq!(find(&ix, "\"send report\""), Vec::<u32>::new());
        assert_eq!(find(&ix, "anna \"the report\""), [1, 0]);
        // Punctuation between the words is no matter.
        assert_eq!(find(&ix, "\"report send it\""), [1]);
    }

    #[test]
    fn a_typo_in_a_long_word_still_finds_it_after_the_exact_matches() {
        let ix = index(&[
            "the meeting is at three",
            "meetings all day",
            "a quick note",
            "mediating",
        ]);
        // Letter swapped, missing, extra, changed.
        assert_eq!(find(&ix, "meetign"), [1, 0]);
        assert_eq!(find(&ix, "meting"), [1, 0]);
        assert_eq!(find(&ix, "meeeting"), [1, 0]);
        assert_eq!(find(&ix, "meetung"), [1, 0]);
        // Short words are not forgiven: "nite" is not "note".
        assert!(find(&ix, "nite").is_empty());
        assert_eq!(find(&ix, "meetnig"), [1, 0]);
        // Two typos are too many, and so is a wrong first letter.
        assert!(find(&ix, "mxxting").is_empty());
        assert!(find(&ix, "neeting").is_empty());
        // A typo while still typing the start of a longer word.
        let ix = index(&["international calls", "a quiet evening"]);
        assert_eq!(find(&ix, "intrenat"), [0]);
    }

    #[test]
    fn exact_matches_come_first_then_the_newest() {
        // Oldest first: 0 is an exact match, 1 a typo, 2 an exact match.
        let ix = index(&[
            "planning the budget",
            "plannign it later",
            "the planning is done",
        ]);
        let hits = ix.search(&Query::parse("planning"), &Filter::default());
        assert_eq!(hits.ids, [2, 0, 1]);
        assert_eq!(hits.exact, 2);
    }

    #[test]
    fn highlights_cover_the_matched_words_and_phrases() {
        let text = "Send the Café report to Anna, then the report again";
        let q = Query::parse("cafe anna");
        let marked: Vec<&str> = q.highlights(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(marked, ["Café", "Anna"]);
        let q = Query::parse("\"the report\" reprot");
        let marked: Vec<&str> = q.highlights(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(marked, ["report", "the report"], "a typo highlights too");
        assert!(Query::parse("").highlights(text).is_empty());
    }

    #[test]
    fn filters_by_time_and_by_where_it_came_from() {
        let mut from_file = entry("notes from the file", 1_700_000_000);
        from_file.audio = Some("/Users/x/Movies/talk.mp4".into());
        let ix = Index::build(vec![from_file, entry("notes spoken later", 1_700_100_000)]);
        let q = Query::parse("notes");
        let spoken = Filter {
            origin: Some(Origin::Spoken),
            ..Filter::default()
        };
        let files = Filter {
            origin: Some(Origin::File),
            ..Filter::default()
        };
        let recent = Filter {
            since: Some(1_700_050_000),
            ..Filter::default()
        };
        assert_eq!(ix.search(&q, &spoken).ids, [1]);
        assert_eq!(ix.search(&q, &files).ids, [0]);
        assert_eq!(ix.search(&q, &recent).ids, [1]);
        assert_eq!(
            ix.search(&Query::parse(""), &Filter::default()).ids,
            [1, 0],
            "no words: everything, newest first"
        );
    }

    #[test]
    fn entries_added_later_are_found_like_the_rest() {
        let mut ix = index(&["first take"]);
        ix.push(entry("zebra crossing", 1_800_000_000));
        ix.push(entry("another zebra", 1_800_000_100));
        assert_eq!(find(&ix, "zebra"), [2, 1]);
        assert_eq!(find(&ix, "zeb"), [2, 1]);
        assert_eq!(find(&ix, "zebar"), [2, 1]);
        assert_eq!(
            ix.newest().next().map(|e| e.text.as_str()),
            Some("another zebra")
        );
    }

    #[test]
    fn refresh_reads_only_what_was_added_and_starts_over_after_a_rewrite() {
        let dir = std::env::temp_dir().join(format!("wrat-search-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.jsonl");
        let line =
            |text: &str, t: u64| format!("{}\n", serde_json::to_string(&entry(text, t)).unwrap());
        std::fs::write(&path, line("alpha one", 1) + &line("beta two", 2)).unwrap();
        let mut ix = Index::new();
        assert!(ix.refresh_from(&path));
        assert_eq!(ix.len(), 2);
        assert!(!ix.refresh_from(&path), "nothing new: nothing to do");
        // A take lands, and half of the next line is still being written.
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        use std::io::Write;
        write!(f, "{}{{\"text\": \"half", line("gamma three", 3)).unwrap();
        drop(f);
        assert!(ix.refresh_from(&path));
        assert_eq!(ix.len(), 3);
        assert_eq!(
            ix.search(&Query::parse("gamma"), &Filter::default()).ids,
            [2]
        );
        // A delete writes a new, shorter file in its place.
        let tmp = dir.join("new.jsonl");
        std::fs::write(&tmp, line("beta two", 2)).unwrap();
        std::fs::rename(&tmp, &path).unwrap();
        assert!(ix.refresh_from(&path));
        assert_eq!(ix.len(), 1);
        assert!(ix
            .search(&Query::parse("alpha"), &Filter::default())
            .ids
            .is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Made-up dictation, never anyone's real history: `n` entries a few
    /// minutes apart, from a fixed seed.
    pub fn generated(n: usize) -> Vec<Entry> {
        const WORDS: &[&str] = &[
            "the",
            "a",
            "and",
            "to",
            "of",
            "we",
            "I",
            "you",
            "it",
            "is",
            "that",
            "for",
            "on",
            "with",
            "this",
            "be",
            "can",
            "should",
            "need",
            "meeting",
            "budget",
            "release",
            "Thursday",
            "Tuesday",
            "morning",
            "afternoon",
            "report",
            "slides",
            "contract",
            "client",
            "email",
            "Anna",
            "Ben",
            "Chloé",
            "Zoë",
            "Müller",
            "café",
            "naïve",
            "résumé",
            "deadline",
            "project",
            "audio",
            "capsule",
            "display",
            "window",
            "shortcut",
            "history",
            "search",
            "keyboard",
            "microphone",
            "recording",
            "transcript",
            "engine",
            "model",
            "settings",
            "theme",
            "remember",
            "tomorrow",
            "yesterday",
            "quickly",
            "please",
            "maybe",
            "actually",
            "important",
            "question",
            "answer",
            "notes",
            "groceries",
            "milk",
            "bread",
            "coffee",
            "dentist",
            "appointment",
            "flight",
            "hotel",
            "invoice",
            "payment",
            "review",
            "draft",
            "international",
            "configuration",
            "performance",
            "benchmark",
            "refactor",
            "database",
            "interface",
            "experience",
            "everything",
        ];
        let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        (0..n)
            .map(|i| {
                let len = 6 + (next() % 60) as usize;
                let mut text = String::new();
                for k in 0..len {
                    let mut w = WORDS[(next() % WORDS.len() as u64) as usize].to_string();
                    // Rarer words, so the vocabulary keeps growing like a
                    // real one (about 40,000 distinct words at 50,000 entries).
                    if next() % 40 == 0 {
                        w.push_str(&format!("{}", next() % 1000));
                    }
                    if k == 0 {
                        w = w[..1].to_uppercase() + &w[1..];
                    }
                    text.push_str(&w);
                    text.push_str(if next() % 9 == 0 { ". " } else { " " });
                }
                let mut e = entry(text.trim(), 1_600_000_000 + i as u64 * 300);
                if i % 25 == 0 {
                    e.audio = Some(format!("/Users/someone/Movies/talk {i}.mp4"));
                }
                e
            })
            .collect()
    }

    /// Prints what the index costs at 50,000 entries. Run in a release build:
    /// `cargo test --release -p wrat-core search_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn search_speed() {
        let n: usize = std::env::var("WRAT_BENCH_ENTRIES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(50_000);
        let entries = generated(n);
        let dir = std::env::temp_dir().join(format!("wrat-search-bench-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.jsonl");
        let body: String = entries
            .iter()
            .map(|e| serde_json::to_string(e).unwrap() + "\n")
            .collect();
        std::fs::write(&path, &body).unwrap();
        let started = std::time::Instant::now();
        let mut ix = Index::new();
        ix.refresh_from(&path);
        let build = started.elapsed();
        println!(
            "{n} entries, {:.1} MB, {} distinct words: read and indexed in {:.0} ms",
            body.len() as f64 / 1e6,
            ix.words(),
            build.as_secs_f64() * 1000.0
        );
        let all = Filter::default();
        let week = Filter {
            since: Some(1_600_000_000 + n as u64 * 300 - 7 * 86_400),
            ..Filter::default()
        };
        for typed in [
            "m",
            "me",
            "mee",
            "meet",
            "meeti",
            "meeting",
            "meeting bud",
            "meeting budget",
            "budget meeting thursday",
            "\"the budget\"",
            "\"budget for",
            "meetign",
            "internatinal",
            "cafe",
            "zzzz",
            "the",
            "a",
        ] {
            let q = Query::parse(typed);
            let runs = 30;
            let mut took: Vec<f64> = (0..runs)
                .map(|_| {
                    let t = std::time::Instant::now();
                    std::hint::black_box(ix.search(&q, &all));
                    t.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            took.sort_by(f64::total_cmp);
            let hits = ix.search(&q, &all);
            let filtered = ix.search(&q, &week).ids.len();
            println!("{typed:>26}: median {:.3} ms, worst {:.3} ms, {} hits ({} exact), {filtered} in the last week", took[runs / 2], took[runs - 1], hits.ids.len(), hits.exact);
        }
        let t = std::time::Instant::now();
        ix.push(entry(
            "one more take about the budget",
            1_600_000_000 + n as u64 * 300 + 60,
        ));
        println!(
            "adding one entry: {:.3} ms",
            t.elapsed().as_secs_f64() * 1000.0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_edit_apart() {
        let e = |a: &str, b: &str| one_edit(a.as_bytes(), b.as_bytes());
        assert!(e("meeting", "meeting"));
        assert!(e("meeting", "meetign"));
        assert!(e("meeting", "meting"));
        assert!(e("meeting", "meeeting"));
        assert!(e("meeting", "meetong"));
        assert!(e("meeting", "meetnig"));
        assert!(!e("meeting", "metenig"));
        assert!(!e("meeting", "mting"));
    }

    #[test]
    fn local_dates_are_civil_dates() {
        // Whatever the zone, a date and its weekday agree, and midnight is midnight.
        let t = 1_764_000_000; // November 2025
        let l = local(t);
        assert_eq!((l.year, l.month), (2025, 11));
        let midnight = day_start(t, 0);
        let m = local(midnight);
        assert_eq!((m.hour, m.minute, m.second, m.day), (0, 0, 0, l.day));
        assert_eq!(local(midnight + 86_400 * 7).weekday, m.weekday);
        assert!(date_time(t, t + 60).starts_with("Today "));
        assert!(date_time(midnight - 60, t).starts_with("Yesterday "));
        assert_eq!(
            date_time(t, t + 400 * 86_400),
            format!("{} Nov 2025 {:02}:{:02}", l.day, l.hour, l.minute)
        );
    }
}
