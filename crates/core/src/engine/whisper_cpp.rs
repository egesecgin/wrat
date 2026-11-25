//! whisper.cpp backend, the cross-platform workhorse (Metal on macOS, the CPU
//! elsewhere). Built with the `whisper` feature (the default) it is linked
//! into wrat itself through whisper-rs, so it needs nothing installed: this is
//! the engine a fresh install can use the moment a model is downloaded.
//! Without the feature it shells out to `whisper-cli`. ggml models come from
//! the library (`library::files`), pinned and checked.

use super::Missing;
use super::Job;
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
        return Err(format!("The model {} is not downloaded yet. Download it under Speech.", job.model));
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
    let mut state = ctx.create_state().map_err(|e| format!("whisper.cpp could not start: {e}"))?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_special(false);
    params.set_print_timestamps(false);
    let threads = std::thread::available_parallelism().map(|n| n.get().min(8)).unwrap_or(4);
    params.set_n_threads(threads as i32);
    params.set_language(Some(job.language.as_deref().unwrap_or("auto")));
    if let Some(hint) = &job.hint {
        params.set_initial_prompt(hint);
    }
    state.full(params, &samples).map_err(|e| format!("whisper.cpp failed: {e}"))?;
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

/// Loaded for each transcription and freed after it. Keeping it loaded would
/// save a fraction of a second, but a model still loaded when the app quits
/// makes ggml's Metal teardown abort the process on the way out.
#[cfg(feature = "whisper")]
fn context(model: &std::path::Path) -> Result<whisper_rs::WhisperContext, String> {
    // Quiet: whisper.cpp otherwise prints its whole model card to stderr.
    whisper_rs::install_logging_hooks();
    whisper_rs::WhisperContext::new_with_params(model, whisper_rs::WhisperContextParameters::default())
        .map_err(|e| format!("Could not load the model {}: {e}", model.display()))
}

/// 16 kHz mono samples, which every wrat recording is and `media::prepare`
/// converts anything else to.
#[cfg(feature = "whisper")]
fn read_wav(path: &std::path::Path) -> Result<Vec<f32>, String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let spec = reader.spec();
    if spec.sample_rate != 16_000 {
        return Err(format!("whisper.cpp needs 16 kHz audio, this is {} Hz", spec.sample_rate));
    }
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample.max(1) - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 / scale)).collect::<Result<_, _>>()
        }
    }
    .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let channels = spec.channels.max(1) as usize;
    Ok(if channels == 1 { raw } else { raw.chunks(channels).map(|c| c.iter().sum::<f32>() / channels as f32).collect() })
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
    let output = cmd.output().map_err(|e| format!("could not run whisper-cli: {e}"))?;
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
        let (Some(model), Some(wav)) = (std::env::var_os("WRAT_TEST_MODEL"), std::env::var_os("WRAT_TEST_WAV")) else { return };
        let job = super::Job { wav: wav.into(), model: String::new(), language: Some("en".into()), api_key: None, hint: None };
        let started = std::time::Instant::now();
        let text = super::run(std::path::Path::new(&model), &job).unwrap();
        eprintln!("{:?} in {:?}", text.trim(), started.elapsed());
        assert!(text.to_lowercase().contains("meeting"));
    }
}
