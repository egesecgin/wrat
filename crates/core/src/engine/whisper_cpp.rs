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
        match lacking() {
            None => Ok(()),
            Some(what) => Err(Missing::new(format!(
                "whisper.cpp needs a processor with {what}, which this one does not have; the cloud engines work."
            ))),
        }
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

/// The first thing whisper.cpp was built to use that this processor does not
/// have. Running it then would end wrat with an illegal instruction. What
/// releases are built for is in `scripts/ci/baseline.sh`; one built from
/// source uses all its own machine has.
#[cfg(feature = "whisper")]
fn lacking() -> Option<&'static str> {
    // Each only returns what the compiler was told, and runs anywhere.
    macro_rules! built_with {
        ($($built:ident, $here:expr, $name:literal;)*) => {{
            extern "C" { $(fn $built() -> std::ffi::c_int;)* }
            // SAFETY: they take nothing and return a constant.
            $(if unsafe { $built() } != 0 && !$here { return Some($name); })*
        }};
    }
    #[cfg(target_arch = "x86_64")]
    built_with! {
        ggml_cpu_has_avx, is_x86_feature_detected!("avx"), "AVX";
        ggml_cpu_has_avx2, is_x86_feature_detected!("avx2"), "AVX2";
        ggml_cpu_has_fma, is_x86_feature_detected!("fma"), "FMA";
        ggml_cpu_has_f16c, is_x86_feature_detected!("f16c"), "F16C";
        ggml_cpu_has_bmi2, is_x86_feature_detected!("bmi2"), "BMI2";
        ggml_cpu_has_avx512, is_x86_feature_detected!("avx512f"), "AVX-512";
        ggml_cpu_has_avx512_vbmi, is_x86_feature_detected!("avx512vbmi"), "AVX-512 VBMI";
        ggml_cpu_has_avx512_vnni, is_x86_feature_detected!("avx512vnni"), "AVX-512 VNNI";
    }
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::is_aarch64_feature_detected as here;
        built_with! {
            ggml_cpu_has_dotprod, here!("dotprod"), "dot product instructions";
            ggml_cpu_has_fp16_va, here!("fp16"), "half precision instructions";
            ggml_cpu_has_matmul_int8, here!("i8mm"), "matrix instructions (i8mm)";
            ggml_cpu_has_sve, here!("sve"), "SVE";
        }
    }
    None
}

pub fn transcribe(job: &Job) -> Result<String, String> {
    available().map_err(|m| m.to_string())?;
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
        return Err(super::NOTHING_HEARD.into());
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
    Ok(text_in(&state))
}

/// The model stays loaded between takes: loading it again cost every take
/// about 50 ms for base.en and 330 to 780 ms for large-v3-turbo-q5_0 (M-series,
/// measured with `model_load_against_transcription`). It is let go after
/// `IDLE` without a take, when another model is asked for, and before the
/// process exits: a model still loaded when ggml's Metal teardown runs at
/// exit aborts the process (see `release_at_exit`).
#[cfg(feature = "whisper")]
fn context(model: &std::path::Path) -> Result<std::sync::Arc<whisper_rs::WhisperContext>, String> {
    use std::sync::Once;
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
    let ctx = load(model)?;
    *kept = Some(Kept {
        path: model.to_path_buf(),
        ctx: ctx.clone(),
        used: std::time::Instant::now(),
    });
    Ok(ctx)
}

#[cfg(feature = "whisper")]
fn load(model: &std::path::Path) -> Result<std::sync::Arc<whisper_rs::WhisperContext>, String> {
    // Quiet: whisper.cpp otherwise prints its whole model card to stderr.
    whisper_rs::install_logging_hooks();
    let ctx = whisper_rs::WhisperContext::new_with_params(
        model,
        whisper_rs::WhisperContextParameters::default(),
    )
    .map_err(|e| format!("Could not load the model {}: {e}", model.display()))?;
    release_at_exit();
    Ok(std::sync::Arc::new(ctx))
}

/// A small model for live words, loaded apart from the take's: the take's own
/// model must still be warm when the talking ends. If it is the same file,
/// the two share it.
#[cfg(feature = "whisper")]
pub(crate) struct Small {
    state: whisper_rs::WhisperState,
    /// Counts this one until `state` is freed: fields go in this order.
    _loaded: Loaded,
}

#[cfg(feature = "whisper")]
struct Loaded;

/// How many `Small`s are loaded, and whether the process is on its way out:
/// one still loaded at exit would abort it, see `release_at_exit`.
#[cfg(feature = "whisper")]
static SMALL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(feature = "whisper")]
static EXITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "whisper")]
impl Loaded {
    fn new() -> Loaded {
        SMALL.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Loaded
    }
}

#[cfg(feature = "whisper")]
impl Drop for Loaded {
    fn drop(&mut self) {
        SMALL.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(feature = "whisper")]
impl Small {
    pub(crate) fn load(id: &str) -> Result<Small, String> {
        let path = super::library::whisper_cpp_path(id);
        let warm = KEPT
            .lock()
            .ok()
            .and_then(|k| k.as_ref().filter(|k| k.path == path).map(|k| k.ctx.clone()));
        let loaded = Loaded::new();
        let ctx = match warm {
            Some(ctx) => ctx,
            None => load(&path)?,
        };
        let state = ctx
            .create_state()
            .map_err(|e| format!("whisper.cpp could not start: {e}"))?;
        Ok(Small {
            state,
            _loaded: loaded,
        })
    }

    pub(crate) fn hear(
        &mut self,
        samples: &[f32],
        language: Option<&str>,
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<String, String> {
        use std::sync::atomic::{AtomicBool, Ordering};
        use whisper_rs::{FullParams, SamplingStrategy};
        // whisper-rs has a safe version of this, but it reads the closure as
        // the wrong type; a pointer to a flag that outlives the call is simpler.
        unsafe extern "C" fn stopped(flag: *mut std::ffi::c_void) -> bool {
            (*(flag as *const AtomicBool)).load(Ordering::Relaxed)
                || EXITING.load(Ordering::Relaxed)
        }
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_special(false);
        params.set_print_timestamps(false);
        params.set_no_timestamps(true);
        params.set_no_context(true);
        params.set_suppress_nst(true);
        // No second and third try at a phrase that did not come out well:
        // another pass is under a second away.
        params.set_temperature_inc(0.0);
        let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4));
        params.set_n_threads(threads as i32);
        params.set_language(Some(language.unwrap_or("auto")));
        // SAFETY: `stop` outlives `full`, the only thing that calls back.
        unsafe {
            params.set_abort_callback(Some(stopped));
            params.set_abort_callback_user_data(stop as *const AtomicBool as *mut _);
        }
        // It refuses clips of under a second.
        let mut padded;
        let mut samples = samples;
        const LEAST: usize = 17_600;
        if samples.len() < LEAST {
            padded = samples.to_vec();
            padded.resize(LEAST, 0.0);
            samples = &padded;
        }
        if let Err(e) = self.state.full(params, samples) {
            return if stop.load(Ordering::Relaxed) {
                Ok(String::new())
            } else {
                Err(format!("whisper.cpp failed: {e}"))
            };
        }
        Ok(text_in(&self.state))
    }
}

#[cfg(feature = "whisper")]
fn text_in(state: &whisper_rs::WhisperState) -> String {
    let mut out = String::new();
    for i in 0..state.full_n_segments() {
        if let Some(seg) = state.get_segment(i) {
            if let Ok(t) = seg.to_str_lossy() {
                out.push_str(&t);
                out.push(' ');
            }
        }
    }
    out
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
    // Live words stop within a few milliseconds of being told.
    if exiting {
        use std::sync::atomic::Ordering;
        EXITING.store(true, Ordering::Relaxed);
        if SMALL.load(Ordering::SeqCst) > 0 {
            for _ in 0..60 {
                std::thread::sleep(std::time::Duration::from_millis(5));
                if SMALL.load(Ordering::SeqCst) == 0 {
                    break;
                }
            }
        }
    }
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
    /// Also run by CI on a processor made to look older than the build needs
    /// (`WRAT_TEST_OLD_CPU`), where it has to say so and not crash.
    #[test]
    fn an_older_processor_is_told_apart() {
        let old = std::env::var_os("WRAT_TEST_OLD_CPU").is_some();
        let answer = super::available().map_err(|m| m.to_string());
        println!("{answer:?}");
        assert_eq!(answer.is_err(), old);
        if let Err(why) = answer {
            assert!(why.contains("needs a processor with AVX"));
        }
    }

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
