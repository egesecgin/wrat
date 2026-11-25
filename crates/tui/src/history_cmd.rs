//! `wrat history [QUERY]`: search what you have said, from the shell. The
//! same index and the same matching as the app's History page (wrat-core's
//! `search`).

use std::io::IsTerminal;
use wrat_core::search::{self, Filter, Index, Origin, Query};

pub const HELP: &str = "\
wrat history, search everything wrat has transcribed

USAGE:
  wrat history [OPTIONS] [QUERY…]

Without a query, the newest 20. With one, the entries that match it, best
match first and newest first among equals, matches highlighted.

MATCHING:
  every word must match, in any order; case and accents don't matter
  a word matches the start of a word (meet: meeting); 3+ letters also inside one
  \"quoted words\" match as a phrase, in that order
  words of 5+ letters also find a word one typo away (meetign: meeting)

OPTIONS:
  -n, --limit N     show at most N entries (default 20)
  -a, --all         show every match
      --today       only today's
      --week        only the last 7 days
      --month       only the last 30 days
      --spoken      only dictated or recorded takes
      --files       only transcribed files
      --copy N      copy the Nth entry shown (1 is the first) to the clipboard
      --json        print the entries as JSON, one array
  -h, --help        show this help
";

pub fn run(args: Vec<String>) -> i32 {
    let mut words: Vec<String> = Vec::new();
    let mut limit = Some(20usize);
    let mut filter = Filter::default();
    let mut copy: Option<usize> = None;
    let mut json = false;
    let now = search::now();
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return 0;
            }
            "-n" | "--limit" => match args.next().and_then(|n| n.parse().ok()) {
                Some(n) => limit = Some(n),
                None => return usage("--limit needs a number"),
            },
            "-a" | "--all" => limit = None,
            "--today" => filter.since = Some(search::day_start(now, 0)),
            "--week" => filter.since = Some(search::day_start(now, 6)),
            "--month" => filter.since = Some(search::day_start(now, 29)),
            "--spoken" => filter.origin = Some(Origin::Spoken),
            "--files" => filter.origin = Some(Origin::File),
            "--copy" => match args.next().and_then(|n| n.parse().ok()).filter(|n| *n > 0) {
                Some(n) => copy = Some(n),
                None => return usage("--copy needs the number of an entry, 1 for the first"),
            },
            "--json" => json = true,
            "--" => words.extend(args.by_ref()),
            flag if flag.starts_with('-') && flag.len() > 1 => {
                return usage(&format!("unknown option {flag}"))
            }
            word => words.push(word.to_string()),
        }
    }
    let typed = words.join(" ");
    let query = Query::parse(&typed);
    let index = Index::load();
    let hits = index.search(&query, &filter);
    let total = hits.ids.len();
    let shown: Vec<_> = hits
        .ids
        .iter()
        .take(limit.unwrap_or(usize::MAX))
        .filter_map(|&id| index.get(id))
        .collect();

    if let Some(n) = copy {
        let Some(entry) = shown.get(n - 1) else {
            eprintln!(
                "wrat history: there is no entry {n} ({} shown)",
                shown.len()
            );
            return 1;
        };
        return match wrat_core::clipboard::copy(&entry.text) {
            Ok(()) => {
                println!(
                    "Copied entry {n} ({}, {} characters)",
                    search::date_time(entry.timestamp, now),
                    entry.text.chars().count()
                );
                0
            }
            Err(e) => {
                eprintln!("wrat history: {e}");
                1
            }
        };
    }

    if json {
        let list: Vec<serde_json::Value> = shown
            .iter()
            .map(|e| {
                serde_json::json!({
                    "text": e.text,
                    "timestamp": e.timestamp,
                    "date": search::date_time(e.timestamp, now),
                    "engine": e.engine,
                    "model": e.model,
                    "audio": e.audio,
                    "file": e.source_file(),
                    "highlights": query.highlights(&e.text).into_iter().map(|r| [r.start, r.end]).collect::<Vec<_>>(),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&list).unwrap_or_default()
        );
        return 0;
    }

    if index.is_empty() {
        println!("No history yet");
        return 0;
    }
    if total == 0 {
        println!("No matches");
        return 0;
    }
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    for (n, entry) in shown.iter().enumerate() {
        let from = match entry.source_file() {
            Some(name) => format!("from {name}"),
            None => "Spoken".to_string(),
        };
        let head = format!(
            "{:>3}  {}  ·  {from}",
            n + 1,
            search::date_time(entry.timestamp, now)
        );
        if color {
            println!("\x1b[2m{head}\x1b[0m");
        } else {
            println!("{head}");
        }
        println!(
            "     {}",
            marked(&entry.text, &query.highlights(&entry.text), color)
        );
        println!();
    }
    if shown.len() < total {
        let more = total - shown.len();
        let what = match (query.is_empty() && filter == Filter::default(), more == 1) {
            (true, true) => "entry",
            (true, false) => "entries",
            (false, true) => "match",
            (false, false) => "matches",
        };
        println!("{more} more {what} (--all, or --limit N)");
    }
    0
}

/// `text` on one line, with the matched stretches set off: bold and coloured
/// on a terminal, between [ ] when piped.
fn marked(text: &str, ranges: &[std::ops::Range<usize>], color: bool) -> String {
    let (on, off) = if color {
        ("\x1b[1;33m", "\x1b[0m")
    } else {
        ("[", "]")
    };
    let mut out = String::with_capacity(text.len() + ranges.len() * 8);
    let mut at = 0;
    for r in ranges {
        out.push_str(&text[at..r.start]);
        out.push_str(on);
        out.push_str(&text[r.clone()]);
        out.push_str(off);
        at = r.end;
    }
    out.push_str(&text[at..]);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn usage(why: &str) -> i32 {
    eprintln!("wrat history: {why}\n\n{HELP}");
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_are_set_off_and_lines_are_joined() {
        let text = "Send the\nCafé report";
        let q = Query::parse("cafe");
        assert_eq!(
            marked(text, &q.highlights(text), false),
            "Send the [Café] report"
        );
        assert_eq!(
            marked(text, &q.highlights(text), true),
            "Send the \x1b[1;33mCafé\x1b[0m report"
        );
    }
}
