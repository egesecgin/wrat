//! whisper.cpp backend, the cross-platform workhorse (Metal on macOS, the CPU
//! elsewhere). Built with the `whisper` feature (the default) it is linked
//! into wrat itself through whisper-rs, so it needs nothing installed: this is
//! the engine a fresh install can use the moment a model is downloaded.
//! Without the feature it shells out to `whisper-cli`. ggml models come from
//! the library (`library::files`), pinned and checked.

use super::Job;
use super::Missing;
#[cfg(not(feature = "whisper"))]
use std::process::Command;

#[cfg(not(feature = "whisper"))]
const BIN_NAMES: [&str; 3] = ["whisper-cli", "whisper-cpp", "whisper-cpp-cli"];

/// Built into wrat: nothing to install.
pub const LINKED: bool = cfg!(feature = "whisper");

pub fn available() -> Result<(), Missing> {
    #[cfg(feature = "whisper")]
    {
        Ok(())
    }
    #[cfg(not(feature = "whisper"))]
    {
        if super::find_bin(&BIN_NAMES).is_some() {
            return Ok(());
        }
        Err(if cfg!(target_os = "macos") {
            Missing::new("whisper.cpp is not installed.").run("brew install whisper-cpp")
        } else if cfg!(target_os = "windows") {
            Missing::new("whisper.cpp is not installed. Download whisper-cli from its releases page and put it on your PATH.")
                .link("https://github.com/ggml-org/whisper.cpp/releases")
        } else {
            Missing::new("whisper.cpp is not installed. Install it with your package manager (on Arch: pacman -S whisper.cpp) or build it from source.")
                .link("https://github.com/ggml-org/whisper.cpp")
        })
    }
}

pub fn transcribe(job: &Job) -> Result<String, String> {
    let model = super::library::whisper_cpp_path(&job.model);
    if !model.is_file() {
        return Err(format!(
            "The model {} is not downloaded yet. Download it under Speech.",
            job.model
        ));
    }
    let text = run(&model, job)?;
    let text = super::one_line(&text);
    if text.is_empty() {
        return Err("No speech was recognised.".into());
    }
    Ok(text)
}

#[cfg(feature = "whisper")]
fn run(model: &std::path::Path, job: &Job) -> Result<String, String> {
    use whisper_rs::{FullParams, SamplingStrategy};
    let samples = read_wav(&job.wav)?;
    let ctx = context(model)?;
    let mut state = ctx
        .create_state()
        .map_err(|e| format!("whisper.cpp could not start: {e}"))?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_special(false);
    params.set_print_timestamps(false);
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().min(8))
        .unwrap_or(4);
    params.set_n_threads(threads as i32);
    params.set_language(Some(job.language.as_deref().unwrap_or("auto")));
    if let Some(hint) = &job.hint {
        params.set_initial_prompt(hint);
    }
    state
        .full(params, &samples)
        .map_err(|e| format!("whisper.cpp failed: {e}"))?;
    let mut out = String::new();
    for i in 0..state.full_n_segments() {
        if let Some(seg) = state.get_segment(i) {
            if let Ok(t) = seg.to_str_lossy() {
                out.push_str(&t);
                out.push(' ');
            }
        }
    }
    Ok(out)
}

/// The model stays loaded between takes: loading it again cost every take
/// about 50 ms for base.en and 330 to 780 ms for large-v3-turbo-q5_0 (M-series,
/// measured with `model_load_against_transcription`). It is let go after
/// `IDLE` without a take, when another model is asked for, and before the
/// process exits: a model still loaded when ggml's Metal teardown runs at
/// exit aborts the process (see `release_at_exit`).
#[cfg(feature = "whisper")]
fn context(model: &std::path::Path) -> Result<std::sync::Arc<whisper_rs::WhisperContext>, String> {
    use std::sync::{Arc, Once};
    static IDLE_WATCH: Once = Once::new();
    IDLE_WATCH.call_once(|| {
        std::thread::Builder::new()
            .name("whisper-idle".into())
            .spawn(|| loop {
                std::thread::sleep(std::time::Duration::from_secs(30));
                let idle = KEPT
                    .lock()
                    .ok()
                    .and_then(|k| k.as_ref().map(|k| k.used.elapsed() >= IDLE))
                    .unwrap_or(false);
                if idle {
                    release_now(false);
                }
            })
            .ok();
    });
    let mut kept = KEPT
        .lock()
        .map_err(|_| "whisper.cpp is unavailable".to_string())?;
    if let Some(k) = kept.as_mut().filter(|k| k.path == model) {
        k.used = std::time::Instant::now();
        return Ok(k.ctx.clone());
    }
    // Another model: the old one goes first, so two are never in memory.
    *kept = None;
    // Quiet: whisper.cpp otherwise prints its whole model card to stderr.
    whisper_rs::install_logging_hooks();
    let ctx = whisper_rs::WhisperContext::new_with_params(
        model,
        whisper_rs::WhisperContextParameters::default(),
    )
    .map_err(|e| format!("Could not load the model {}: {e}", model.display()))?;
    let ctx = Arc::new(ctx);
    *kept = Some(Kept {
        path: model.to_path_buf(),
        ctx: ctx.clone(),
        used: std::time::Instant::now(),
    });
    release_at_exit();
    Ok(ctx)
}

/// Register the release with `atexit`, after ggml has set up what it tears
/// down at exit (its Metal device is made on the first load, and registers
/// its teardown then): handlers run last-registered first, so ours runs
/// before ggml's. Once per load; the release does nothing the second time.
#[cfg(feature = "whisper")]
fn release_at_exit() {
    extern "C" fn at_exit() {
        release_now(true);
    }
    extern "C" {
        fn atexit(cb: extern "C" fn()) -> std::ffi::c_int;
    }
    unsafe {
        atexit(at_exit);
    }
}

/// How long a loaded model waits for the next take before it is let go.
#[cfg(feature = "whisper")]
const IDLE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

#[cfg(feature = "whisper")]
struct Kept {
    path: std::path::PathBuf,
    ctx: std::sync::Arc<whisper_rs::WhisperContext>,
    used: std::time::Instant,
}

#[cfg(feature = "whisper")]
static KEPT: std::sync::Mutex<Option<Kept>> = std::sync::Mutex::new(None);

/// Let go of the loaded model, if one is. A take using it keeps it until it
/// is done. Call before exiting by a way that skips `atexit` (none in wrat).
pub fn release() {
    #[cfg(feature = "whisper")]
    release_now(false);
}

#[cfg(feature = "whisper")]
fn release_now(exiting: bool) {
    // At exit, never wait on a lock another thread might hold forever.
    let kept = if exiting {
        KEPT.try_lock().ok()
    } else {
        KEPT.lock().ok()
    };
    if let Some(mut kept) = kept {
        kept.take();
    }
}

/// Whether a model is loaded right now (for tests).
#[cfg(all(test, feature = "whisper"))]
fn loaded() -> bool {
    KEPT.lock().map(|k| k.is_some()).unwrap_or(false)
}

/// 16 kHz mono samples, which every wrat recording is and `media::prepare`
/// converts anything else to.
#[cfg(feature = "whisper")]
fn read_wav(path: &std::path::Path) -> Result<Vec<f32>, String> {
    let mut reader = hound::WavReader::open(path)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let spec = reader.spec();
    if spec.sample_rate != 16_000 {
        return Err(format!(
            "whisper.cpp needs 16 kHz audio, this is {} Hz",
            spec.sample_rate
        ));
    }
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample.max(1) - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<_, _>>()
        }
    }
    .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let channels = spec.channels.max(1) as usize;
    Ok(if channels == 1 {
        raw
    } else {
        raw.chunks(channels)
            .map(|c| c.iter().sum::<f32>() / channels as f32)
            .collect()
    })
}

#[cfg(not(feature = "whisper"))]
fn run(model: &std::path::Path, job: &Job) -> Result<String, String> {
    let bin = super::find_bin(&BIN_NAMES).ok_or("whisper-cli not found")?;
    let mut cmd = Command::new(bin);
    cmd.arg("-m")
        .arg(model)
        .arg("-f")
        .arg(&job.wav)
        .arg("-nt") // no timestamps
        .arg("-np") // no progress prints
        .arg("-l")
        .arg(job.language.as_deref().unwrap_or("auto"));
    if let Some(hint) = &job.hint {
        cmd.arg("--prompt").arg(hint);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("could not run whisper-cli: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("whisper-cli failed: {}", super::tail(&stderr)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(all(test, feature = "whisper"))]
mod tests {
    /// `WRAT_TEST_MODEL=<ggml file> WRAT_TEST_WAV=<16 kHz wav> cargo test -- --ignored`:
    /// the linked whisper.cpp transcribes a real file.
    #[test]
    #[ignore]
    fn a_real_file_is_transcribed() {
        let (Some(model), Some(wav)) = (
            std::env::var_os("WRAT_TEST_MODEL"),
            std::env::var_os("WRAT_TEST_WAV"),
        ) else {
            return;
        };
        let job = super::Job {
            wav: wav.into(),
            model: String::new(),
            language: Some("en".into()),
            api_key: None,
            hint: None,
        };
        let started = std::time::Instant::now();
        let text = super::run(std::path::Path::new(&model), &job).unwrap();
        eprintln!("{:?} in {:?}", text.trim(), started.elapsed());
        assert!(text.to_lowercase().contains("meeting"));
    }

    /// What loading the model costs a take, against the transcription itself,
    /// loaded afresh each time and kept loaded. `--nocapture` for the numbers.
    #[test]
    #[ignore]
    fn model_load_against_transcription() {
        let (Some(model), Some(wav)) = (
            std::env::var_os("WRAT_TEST_MODEL"),
            std::env::var_os("WRAT_TEST_WAV"),
        ) else {
            return;
        };
        let model = std::path::Path::new(&model);
        let samples = super::read_wav(std::path::Path::new(&wav)).unwrap();
        for kept in [false, true] {
            for round in 0..4 {
                if !kept {
                    super::release();
                }
                let t = std::time::Instant::now();
                let ctx = super::context(model).unwrap();
                let loaded = t.elapsed();
                let t = std::time::Instant::now();
                let mut state = ctx.create_state().unwrap();
                let mut params =
                    whisper_rs::FullParams::new(whisper_rs::SamplingStrategy::Greedy {
                        best_of: 1,
                    });
                params.set_language(Some("en"));
                state.full(params, &samples).unwrap();
                eprintln!(
                    "{} round {round}: load {loaded:?}, transcribe {:?}",
                    if kept { "kept" } else { "fresh" },
                    t.elapsed()
                );
            }
        }
    }

    /// A model kept loaded to the very end must not take the process down
    /// with it on the way out (ggml's Metal teardown aborts if one is still
    /// loaded). Run on its own: the check is that this test process exits 0.
    #[test]
    #[ignore]
    fn a_model_kept_loaded_does_not_crash_the_exit() {
        let (Some(model), Some(wav)) = (
            std::env::var_os("WRAT_TEST_MODEL"),
            std::env::var_os("WRAT_TEST_WAV"),
        ) else {
            return;
        };
        let samples = super::read_wav(std::path::Path::new(&wav)).unwrap();
        let ctx = super::context(std::path::Path::new(&model)).unwrap();
        let mut state = ctx.create_state().unwrap();
        state
            .full(
                whisper_rs::FullParams::new(whisper_rs::SamplingStrategy::Greedy { best_of: 1 }),
                &samples,
            )
            .unwrap();
        drop((state, ctx));
        assert!(super::loaded());
        // Let go by hand, then loaded again and left for the exit.
        super::release();
        assert!(!super::loaded());
        super::context(std::path::Path::new(&model)).unwrap();
        assert!(super::loaded());
    }
}
