//! `wrat meeting --finish` and `--list`, without a window.

use crate::config::Config;
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wrat_core::take::STAGE_POLISHING;
use wrat_core::{meeting, segments};

pub fn list(cfg: &Config) -> i32 {
    for past in meeting::list(cfg) {
        println!("{} {}  {}", past.date, past.time, past.path.display());
    }
    let waiting = meeting::unfinished().len();
    if waiting > 0 {
        eprintln!("{waiting} not written up: wrat meeting --finish");
    }
    0
}

/// Write up every meeting whose audio is still waiting.
pub fn finish(cfg: &Config) -> i32 {
    let waiting = meeting::unfinished();
    if waiting.is_empty() {
        println!("every meeting is written up");
        return 0;
    }
    let mut code = 0;
    for one in waiting {
        let length = segments::clock(one.seconds);
        let percent = one.percent.clone();
        let stage = Arc::new(AtomicU8::new(0));
        let (cfg, at) = (cfg.clone(), stage.clone());
        let worker = std::thread::spawn(move || one.finish(&cfg, &at));
        let shown = std::io::stderr().is_terminal();
        while !worker.is_finished() {
            if shown {
                let doing = match stage.load(Ordering::Relaxed) {
                    STAGE_POLISHING => "summary".to_string(),
                    _ => format!("{}%", percent.load(Ordering::Relaxed)),
                };
                eprint!("\r\x1b[Kmeeting of {length}  {doing}");
                let _ = std::io::stderr().flush();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if shown {
            eprint!("\r\x1b[K");
        }
        match worker.join() {
            Ok(Ok(done)) => {
                println!("{}", done.path.display());
                if let Some(w) = done.warning {
                    eprintln!("wrat: {w}");
                }
            }
            Ok(Err(e)) => {
                eprintln!("wrat: meeting of {length}: {e}");
                code = 1;
            }
            Err(_) => code = 1,
        }
    }
    code
}
