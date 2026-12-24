//! `wrat film.mp4 --srt`: files to subtitles or a transcript with times,
//! without opening the window.

use crate::config::Config;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wrat_core::media::file_name;
use wrat_core::segments::Format;
use wrat_core::take::{FileJob, Timed, STAGE_CONVERTING};

/// What to write: a format that was named, else what `--out` ends in.
pub fn format(named: Option<Format>, out: Option<&PathBuf>) -> Result<Format, String> {
    let ending = out
        .and_then(|p| p.extension())
        .and_then(|e| Format::from_ext(&e.to_string_lossy()));
    named
        .or(ending)
        .ok_or_else(|| "--out needs --srt, --vtt, --md or --txt, or a name that ends in one".into())
}

/// Transcribe `files` one after the other. The exit code: 1 if any failed.
pub fn run(cfg: &Config, files: Vec<PathBuf>, format: Format, out: Option<PathBuf>) -> i32 {
    if files.is_empty() {
        eprintln!("wrat: which file? As in: wrat film.mp4 --{}", format.ext());
        return 2;
    }
    let folder = out.as_ref().is_some_and(|o| o.is_dir());
    if files.len() > 1 && out.is_some() && !folder {
        eprintln!("wrat: --out has to be a folder when there is more than one file");
        return 2;
    }
    let mut code = 0;
    for path in files {
        let name = file_name(&path);
        let to = out.clone().map(|o| match folder {
            true => o
                .join(path.file_name().unwrap_or_default())
                .with_extension(format.ext()),
            false => o,
        });
        let mut job = FileJob::from_cfg(cfg, path);
        job.timed = Some(Timed { format, to });
        match watch(job, &name) {
            Ok(Some(saved)) => println!("{}", saved.display()),
            Ok(None) => {
                eprintln!("wrat: {name}: no speech detected");
                code = 1;
            }
            Err(e) => {
                eprintln!("wrat: {e}");
                code = 1;
            }
        }
    }
    code
}

/// Run the job with how far it is on the terminal's last line.
fn watch(job: FileJob, name: &str) -> Result<Option<PathBuf>, String> {
    let percent = job.percent.clone();
    let stage = Arc::new(AtomicU8::new(STAGE_CONVERTING));
    let at = stage.clone();
    let worker = std::thread::spawn(move || job.run(&at, &AtomicBool::new(false)));
    let shown = std::io::stderr().is_terminal();
    while !worker.is_finished() {
        if shown {
            let doing = match stage.load(Ordering::Relaxed) {
                STAGE_CONVERTING => "converting".to_string(),
                _ => format!("{}%", percent.load(Ordering::Relaxed)),
            };
            eprint!("\r\x1b[K{name}  {doing}");
            let _ = std::io::stderr().flush();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if shown {
        eprint!("\r\x1b[K");
    }
    worker
        .join()
        .map_err(|_| format!("{name}: the transcription stopped"))?
        .map(|done| done.saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_format_comes_from_the_flag_or_the_name() {
        let out = PathBuf::from("/tmp/a.VTT");
        assert_eq!(format(None, Some(&out)), Ok(Format::Vtt));
        assert_eq!(format(Some(Format::Srt), Some(&out)), Ok(Format::Srt));
        assert!(format(None, Some(&PathBuf::from("/tmp/a"))).is_err());
        assert!(format(None, None).is_err());
    }
}
