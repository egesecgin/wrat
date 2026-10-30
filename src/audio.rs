use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// How many recent mono samples are kept around for the visualizers.
pub const VIZ_SAMPLES: usize = 8192;

/// Everything is recorded at whisper's native rate: mono, 16 kHz, 16-bit.
pub const RECORD_RATE: u32 = 16_000;

/// State shared between the audio callback thread and the UI thread.
///
/// Audio is streamed straight to a WAV file as it arrives rather than piling
/// up in a Vec, so memory stays flat and a recording can run as long as there
/// is disk (the old in-RAM buffer forced a 30-minute cap). Downmix,
/// resampling to 16 kHz and i16 conversion all happen in the callback, so the
/// file on disk is already in the exact shape every engine wants.
pub struct Shared {
    pub viz: Mutex<VecDeque<f32>>,
    writer: Mutex<Option<hound::WavWriter<std::io::BufWriter<std::fs::File>>>>,
    /// Frames written so far (at RECORD_RATE), drives the elapsed clock.
    frames: AtomicU64,
    pub peak_milli: AtomicU32,
    /// Desktop-audio samples waiting to be mixed into the primary stream
    /// (already at RECORD_RATE, mono). Only used by the "both" source.
    desktop: Mutex<VecDeque<f32>>,
    /// True while a desktop stream is feeding `desktop`.
    mixing: std::sync::atomic::AtomicBool,
    /// Set by a stream's error callback (device unplugged, tap revoked). The
    /// callbacks simply stop when that happens, so without this the clock
    /// just freezes and nobody says why.
    error: Mutex<Option<String>>,
    /// The system-audio half of this take has produced at least one sample
    /// that isn't exactly zero. macOS's tap returns digital silence, never an
    /// error, when the permission is missing, so this is the only tell.
    desktop_heard: std::sync::atomic::AtomicBool,
    /// The primary stream *is* the system audio (desktop-only source).
    primary_is_desktop: bool,
}

/// Which input(s) a recording is made from.
#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Mic,
    Desktop,
    Both,
}

impl Source {
    pub fn from_name(name: &str) -> Source {
        match name {
            "desktop" => Source::Desktop,
            "both" => Source::Both,
            _ => Source::Mic,
        }
    }
}

/// Names that suggest a device is already a loopback/monitor input: a virtual
/// driver the user installed (BlackHole, Loopback, VB-Cable) or, on Linux, a
/// PulseAudio monitor source. Checked before falling back to native capture.
pub const LOOPBACK_HINTS: [&str; 7] = [
    "blackhole",
    "loopback",
    "soundflower",
    "vb-cable",
    "monitor",
    "virtual",
    "aggregate",
];

/// First installed loopback-ish *input*, if any. Users who already route audio
/// through a virtual device keep working exactly as before.
pub fn find_loopback() -> Option<String> {
    let devices = list_devices().ok()?;
    devices.into_iter().find(|d| {
        let lower = d.to_ascii_lowercase();
        LOOPBACK_HINTS.iter().any(|h| lower.contains(h))
    })
}

/// Stream config for capturing from `device`. A tapped output device has no
/// input scope at all, so its format has to be read from the output side;
/// asking for the input config there just fails, which is why the native
/// system-audio path could never actually open before.
fn capture_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, String> {
    if device.supports_input() {
        device.default_input_config()
    } else {
        device.default_output_config()
    }
    .map_err(|e| friendly("could not read the device's audio format", &e.to_string()))
}

/// Human-readable description of where desktop audio would come from, for the
/// settings screen.
pub fn desktop_source_label(explicit: Option<&str>) -> (String, Option<DesktopVia>) {
    match resolve_desktop(&cpal::default_host(), explicit) {
        Ok((device, via)) => {
            let name = device_name(&device).unwrap_or_else(|| "system output".into());
            let text = match via {
                DesktopVia::Tap => format!("{name} (system audio)"),
                DesktopVia::Loopback => format!("{name} (loopback)"),
                DesktopVia::Chosen => name,
            };
            (text, Some(via))
        }
        Err(e) => (e, None),
    }
}

/// cpal 0.17 deprecates `Device::name()` in favour of `description()`, but a
/// plain name is exactly what the settings list and the config file want, so
/// it is wrapped once here instead of sprinkling allow attributes around.
fn device_name(device: &cpal::Device) -> Option<String> {
    #[allow(deprecated)]
    device.name().ok()
}

pub struct Capture {
    _stream: cpal::Stream,
    /// This take includes system audio (desktop, or a working "both").
    has_desktop: bool,
    /// Something the user should know that didn't stop the recording, e.g.
    /// "both" falling back to mic-only.
    pub warning: Option<String>,
    /// Second stream when mixing desktop audio in ("both" source).
    _desktop_stream: Option<cpal::Stream>,
    pub shared: Arc<Shared>,
    /// The device's own rate; the visualizers reason in these units.
    pub sample_rate: u32,
    pub device_name: String,
    path: PathBuf,
}

pub fn list_devices() -> Result<Vec<String>, String> {
    let host = cpal::default_host();
    let devices: Vec<String> = host
        .input_devices()
        .map_err(|e| friendly("could not enumerate input devices", &e.to_string()))?
        .filter_map(|d| device_name(&d))
        .collect();
    if devices.is_empty() {
        return Err("no input devices found".into());
    }
    Ok(devices)
}

/// Turn low-level backend errors into something a human can act on.
/// (Idea borrowed from wgo: microphone permission failures on macOS surface
/// as cryptic "not permitted" errors, call that out explicitly.)
fn friendly(context: &str, details: &str) -> String {
    let lower = details.to_ascii_lowercase();
    let permission = [
        "permission",
        "not permitted",
        "not authorized",
        "access denied",
        "unauthorized",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    if permission {
        format!(
            "microphone access is blocked, allow it for your terminal in \
             system privacy settings, then retry ({context}: {details})"
        )
    } else {
        format!("{context}: {details}")
    }
}

impl Capture {
    /// Open the input device(s) and begin streaming to `path` (a 16 kHz mono
    /// WAV that grows as you talk). Pick the source (mic / desktop / both). "desktop" records
    /// the loopback device instead of the mic; "both" opens two streams and
    /// mixes them into one mono track.
    pub fn start_with(
        preferred: Option<&str>,
        path: &Path,
        source: Source,
        desktop_name: Option<&str>,
    ) -> Result<Capture, String> {
        let host = cpal::default_host();

        // Which device drives the file. Desktop-only goes through the same
        // resolver the "both" source uses, so it gets the native system-audio
        // tap (CoreAudio on macOS 14.2+, WASAPI loopback on Windows) when no
        // virtual driver is installed, instead of insisting on BlackHole.
        //
        // The mic path deliberately keeps its fall back to the default input:
        // a device that was unplugged since the config was written should not
        // stop a recording. The desktop path must NOT fall back that way, it
        // would silently record the microphone when you asked for the system.
        let device = match source {
            Source::Desktop => desktop_device(&host, desktop_name)?,
            _ => match preferred {
                Some(name) => host
                    .input_devices()
                    .ok()
                    .and_then(|mut it| {
                        it.find(|d| device_name(d).map(|n| n == name).unwrap_or(false))
                    })
                    .or_else(|| host.default_input_device()),
                None => host.default_input_device(),
            }
            .ok_or("no input device available")?,
        };

        let supported = capture_config(&device)?;

        // Always the device's own rate. Asking for 16 kHz looked free, but on
        // macOS cpal sets the *device's* nominal rate to match, which re-clocks
        // it for every other app using it (a call, music) and fails the whole
        // recording if the change doesn't settle in time. The streaming
        // resampler in the callback makes 16 kHz out of anything anyway.
        let mut config = supported.config();
        config.buffer_size = cpal::BufferSize::Default;

        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RECORD_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let writer = hound::WavWriter::create(path, spec)
            .map_err(|e| format!("could not create the recording file: {e}"))?;

        let shared = Arc::new(Shared {
            viz: Mutex::new(VecDeque::with_capacity(VIZ_SAMPLES)),
            writer: Mutex::new(Some(writer)),
            frames: AtomicU64::new(0),
            peak_milli: AtomicU32::new(0),
            desktop: Mutex::new(VecDeque::new()),
            mixing: std::sync::atomic::AtomicBool::new(false),
            error: Mutex::new(None),
            desktop_heard: std::sync::atomic::AtomicBool::new(false),
            primary_is_desktop: source == Source::Desktop,
        });

        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => build::<f32>(&device, &config, shared.clone()),
            cpal::SampleFormat::I16 => build::<i16>(&device, &config, shared.clone()),
            cpal::SampleFormat::U16 => build::<u16>(&device, &config, shared.clone()),
            cpal::SampleFormat::I8 => build::<i8>(&device, &config, shared.clone()),
            cpal::SampleFormat::I32 => build::<i32>(&device, &config, shared.clone()),
            cpal::SampleFormat::U8 => build::<u8>(&device, &config, shared.clone()),
            cpal::SampleFormat::U32 => build::<u32>(&device, &config, shared.clone()),
            cpal::SampleFormat::F64 => build::<f64>(&device, &config, shared.clone()),
            other => Err(format!("unsupported sample format: {other:?}")),
        }?;

        stream
            .play()
            .map_err(|e| friendly("could not start microphone stream", &e.to_string()))?;

        // "both": a second stream reads the loopback and parks its samples in
        // `shared.desktop`; the primary callback mixes them in as it writes.
        //
        // Best effort: the mic stream is already running, and throwing away a
        // working mic recording because the desktop half failed (no system
        // audio permission yet, say) is worse than recording mic-only and
        // saying so.
        let (desktop_stream, warning) = if source == Source::Both {
            match desktop_device(&host, desktop_name)
                .and_then(|device| build_desktop_stream(device, shared.clone()))
            {
                Ok(stream) => {
                    // Only now: mixing before the stream exists would have the
                    // primary callback waiting on samples that never come.
                    shared
                        .mixing
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                    (Some(stream), None)
                }
                Err(e) => (None, Some(format!("recording mic only, system audio failed: {e}"))),
            }
        } else {
            (None, None)
        };

        Ok(Capture {
            _stream: stream,
            has_desktop: source == Source::Desktop || desktop_stream.is_some(),
            warning,
            _desktop_stream: desktop_stream,
            shared,
            sample_rate: config.sample_rate,
            device_name: device_name(&device).unwrap_or_else(|| "unknown".into()),
            path: path.to_path_buf(),
        })
    }

    /// Peak level of the most recent callback buffer, 0.0..1.0.
    pub fn level(&self) -> f32 {
        self.shared.peak_milli.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// True while a take that includes system audio has received nothing but
    /// exact digital zeros. Either nothing is playing, or the OS is silently
    /// withholding it (macOS: Screen & System Audio Recording not granted).
    pub fn desktop_silent(&self) -> bool {
        self.has_desktop && !self.shared.desktop_heard.load(Ordering::Relaxed)
    }

    /// Why the stream stopped, if it did.
    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().ok().and_then(|e| e.clone())
    }

    pub fn seconds(&self) -> f32 {
        self.shared.frames.load(Ordering::Relaxed) as f32 / RECORD_RATE as f32
    }

    /// Stop the stream, close the file, and hand back the finished recording
    /// (path plus its duration in seconds).
    pub fn finish(self) -> Result<(PathBuf, f32), String> {
        let shared = self.shared.clone();
        let path = self.path.clone();
        drop(self); // drops the stream first, so no callback can still be writing

        let seconds = shared.frames.load(Ordering::Relaxed) as f32 / RECORD_RATE as f32;
        let writer = shared.writer.lock().ok().and_then(|mut w| w.take());
        if let Some(writer) = writer {
            writer
                .finalize()
                .map_err(|e| format!("could not finalize the recording: {e}"))?;
        }
        Ok((path, seconds))
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample,
    f32: FromSample<T>,
{
    let channels = (config.channels as usize).max(1);
    // Inputs consumed per output sample: 1.0 when the device already runs at
    // 16 kHz (the common case, since `start` asks for it), 3.0 at 48 kHz, …
    let ratio = config.sample_rate as f64 / RECORD_RATE as f64;
    // Resampler carry, kept across callbacks so chunk boundaries don't click:
    // `prev` is the last input sample, `acc` how far the next output sample
    // sits into the current input interval.
    let mut prev = 0.0f32;
    let mut acc = 0.0f64;
    let mut primed = false;
    let shared_err = shared.clone();

    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                let mut peak = 0.0f32;
                let (Ok(mut viz), Ok(mut writer)) = (shared.viz.lock(), shared.writer.lock())
                else {
                    return;
                };
                let mut written = 0u64;
                for frame in data.chunks(channels) {
                    let mut sum = 0.0f32;
                    for &s in frame {
                        sum += f32::from_sample(s);
                    }
                    let mono = sum / frame.len() as f32;
                    peak = peak.max(mono.abs());
                    if shared.primary_is_desktop && mono != 0.0 {
                        shared.desktop_heard.store(true, Ordering::Relaxed);
                    }

                    if viz.len() >= VIZ_SAMPLES {
                        viz.pop_front();
                    }
                    viz.push_back(mono);

                    if !primed {
                        prev = mono;
                        primed = true;
                    }
                    // Emit however many output samples fall inside this input
                    // interval (none when downsampling, several when up).
                    let mixing = shared.mixing.load(std::sync::atomic::Ordering::Relaxed);
                    if let Some(w) = writer.as_mut() {
                        while acc <= 1.0 {
                            let mut out = prev + (mono - prev) * acc as f32;
                            // "both": pull one desktop sample per written
                            // sample and sum, each at half so the mix can never
                            // clip (0.75 + 0.75 used to, on any loud overlap).
                            if mixing {
                                if let Ok(mut q) = shared.desktop.lock() {
                                    if let Some(d) = q.pop_front() {
                                        out = out * 0.5 + d * 0.5;
                                    }
                                }
                            }
                            let v = (out.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                            if w.write_sample(v).is_err() {
                                break; // disk trouble: keep the UI alive, stop writing
                            }
                            written += 1;
                            acc += ratio;
                        }
                        acc -= 1.0;
                    }
                    prev = mono;
                }
                if written > 0 {
                    shared.frames.fetch_add(written, Ordering::Relaxed);
                }
                shared
                    .peak_milli
                    .store((peak.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
            },
            {
                let shared = shared_err.clone();
                move |err| {
                    if let Ok(mut slot) = shared.error.lock() {
                        slot.get_or_insert_with(|| format!("the input stopped: {err}"));
                    }
                }
            },
            None,
        )
        .map_err(|e| friendly("could not open microphone stream", &e.to_string()))
}

/// Write mono 16-bit WAV at 16 kHz, the one format every engine accepts.
pub fn write_wav(path: &std::path::Path, samples: &[f32]) -> Result<(), String> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer =
        hound::WavWriter::create(path, spec).map_err(|e| format!("could not create wav: {e}"))?;
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        writer
            .write_sample(v)
            .map_err(|e| format!("could not write wav: {e}"))?;
    }
    writer
        .finalize()
        .map_err(|e| format!("could not finalize wav: {e}"))
}

/// Open the loopback device and push its (mono, 16 kHz) samples into
/// `shared.desktop` for the primary callback to mix in. Same streaming
/// resampler idea as the main stream, kept separate so the two devices can run
/// at different rates.
fn build_desktop_stream(
    device: cpal::Device,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String> {
    let supported = capture_config(&device)?;
    let mut config = supported.config();
    config.buffer_size = cpal::BufferSize::Default;

    // Same format coverage as the primary stream: a loopback device is just
    // another device and may well hand back i8/u8 frames.
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => desktop_stream::<f32>(&device, &config, shared),
        cpal::SampleFormat::I16 => desktop_stream::<i16>(&device, &config, shared),
        cpal::SampleFormat::U16 => desktop_stream::<u16>(&device, &config, shared),
        cpal::SampleFormat::I8 => desktop_stream::<i8>(&device, &config, shared),
        cpal::SampleFormat::U8 => desktop_stream::<u8>(&device, &config, shared),
        cpal::SampleFormat::I32 => desktop_stream::<i32>(&device, &config, shared),
        cpal::SampleFormat::U32 => desktop_stream::<u32>(&device, &config, shared),
        cpal::SampleFormat::F64 => desktop_stream::<f64>(&device, &config, shared),
        other => Err(format!("unsupported loopback sample format: {other:?}")),
    }?;
    stream
        .play()
        .map_err(|e| friendly("could not start the loopback stream", &e.to_string()))?;
    Ok(stream)
}

fn desktop_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample,
    f32: FromSample<T>,
{
    let channels = (config.channels as usize).max(1);
    let ratio = config.sample_rate as f64 / RECORD_RATE as f64;
    let mut prev = 0.0f32;
    let mut acc = 0.0f64;
    let mut primed = false;
    let shared_err = shared.clone();

    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                let Ok(mut q) = shared.desktop.lock() else {
                    return;
                };
                for frame in data.chunks(channels) {
                    let mut sum = 0.0f32;
                    for &s in frame {
                        sum += f32::from_sample(s);
                    }
                    let mono = sum / frame.len() as f32;
                    if mono != 0.0 {
                        shared.desktop_heard.store(true, Ordering::Relaxed);
                    }
                    if !primed {
                        prev = mono;
                        primed = true;
                    }
                    while acc <= 1.0 {
                        q.push_back(prev + (mono - prev) * acc as f32);
                        acc += ratio;
                    }
                    acc -= 1.0;
                    prev = mono;
                }
                // Don't let the queue grow without bound if the mic stalls.
                while q.len() > RECORD_RATE as usize * 2 {
                    q.pop_front();
                }
            },
            move |err| {
                if let Ok(mut slot) = shared_err.error.lock() {
                    slot.get_or_insert_with(|| format!("system audio stopped: {err}"));
                }
            },
            None,
        )
        .map_err(|e| friendly("could not open the loopback stream", &e.to_string()))
}

/// How desktop audio is reached, for the settings label.
#[derive(Clone, Copy, PartialEq)]
pub enum DesktopVia {
    /// The device named in the config.
    Chosen,
    /// The OS taps the default output: CoreAudio on macOS 14.2+, WASAPI
    /// loopback on Windows. Nothing installed, asks for permission once.
    Tap,
    /// A loopback driver's input (BlackHole, a PulseAudio monitor).
    Loopback,
}

/// Resolve where desktop audio comes from.
///
/// Order matters, and it used to be wrong. An installed loopback driver was
/// taken first, but BlackHole only carries what you route into it: with the
/// output still on the speakers, every "desktop" take was silence. So:
///
/// 1. the device the config names, if it still exists;
/// 2. the default output, when it can be tapped (no input side of its own),
///    or when it *is* the loopback (BlackHole selected as the output, whose
///    input then carries exactly what plays);
/// 3. any loopback input, which on Linux is the PulseAudio/PipeWire monitor;
/// 4. a reason it can't work.
fn resolve_desktop(
    host: &cpal::Host,
    explicit: Option<&str>,
) -> Result<(cpal::Device, DesktopVia), String> {
    fn named(name: &str, devices: Option<impl Iterator<Item = cpal::Device>>) -> Option<cpal::Device> {
        devices.and_then(|mut it| it.find(|d| device_name(d).map(|n| n == name).unwrap_or(false)))
    }
    if let Some(name) = explicit {
        if let Some(found) = named(name, host.devices().ok()) {
            return Ok((found, DesktopVia::Chosen));
        }
    }
    let mut headset: Option<String> = None;
    if let Some(out) = host.default_output_device() {
        if !out.supports_input() {
            return Ok((out, DesktopVia::Tap));
        }
        let name = device_name(&out).unwrap_or_default();
        let lower = name.to_ascii_lowercase();
        if LOOPBACK_HINTS.iter().any(|h| lower.contains(h)) {
            return Ok((out, DesktopVia::Loopback));
        }
        headset = Some(name);
    }
    if let Some(name) = find_loopback() {
        if let Some(found) = named(&name, host.input_devices().ok()) {
            return Ok((found, DesktopVia::Loopback));
        }
    }
    Err(match headset {
        Some(name) => format!(
            "{name} has a microphone of its own, so it can't be tapped for system audio \
             (it would record that mic instead). Switch the output to your speakers, or \
             install a loopback driver: brew install --cask blackhole-2ch"
        ),
        None if cfg!(target_os = "linux") => "no monitor source found. On PulseAudio/PipeWire \
             pick the \"Monitor of ...\" input, or install a loopback device"
            .to_string(),
        None => "no output device to capture. Recording system audio needs macOS 14.2+ \
             or Windows; on older macOS install a loopback driver \
             (brew install --cask blackhole-2ch) and route your output through it"
            .to_string(),
    })
}

fn desktop_device(host: &cpal::Host, explicit: Option<&str>) -> Result<cpal::Device, String> {
    resolve_desktop(host, explicit).map(|(device, _)| device)
}
