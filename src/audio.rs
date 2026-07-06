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
    /// Frames written so far (at RECORD_RATE) — drives the elapsed clock.
    frames: AtomicU64,
    pub peak_milli: AtomicU32,
    /// Desktop-audio samples waiting to be mixed into the primary stream
    /// (already at RECORD_RATE, mono). Only used by the "both" source.
    desktop: Mutex<VecDeque<f32>>,
    /// True while a desktop stream is feeding `desktop`.
    mixing: std::sync::atomic::AtomicBool,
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

/// Loopback devices that carry system output. macOS gives apps no way to grab
/// desktop audio directly, so one of these virtual drivers has to be
/// installed; we just look for its input side by name.
pub const LOOPBACK_HINTS: [&str; 6] = [
    "blackhole",
    "loopback",
    "soundflower",
    "vb-cable",
    "virtual",
    "aggregate",
];

/// First installed loopback input, if any — used as the desktop source
/// default and to tell the user whether desktop capture is possible.
pub fn find_loopback() -> Option<String> {
    let devices = list_devices().ok()?;
    devices.into_iter().find(|d| {
        let lower = d.to_ascii_lowercase();
        LOOPBACK_HINTS.iter().any(|h| lower.contains(h))
    })
}

pub struct Capture {
    _stream: cpal::Stream,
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
        .filter_map(|d| d.name().ok())
        .collect();
    if devices.is_empty() {
        return Err("no input devices found".into());
    }
    Ok(devices)
}

/// Turn low-level backend errors into something a human can act on.
/// (Idea borrowed from wgo: microphone permission failures on macOS surface
/// as cryptic "not permitted" errors — call that out explicitly.)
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
            "microphone access is blocked — allow it for your terminal in \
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

        // Which device drives the file: the loopback for desktop-only,
        // otherwise the mic.
        let loopback = desktop_name
            .map(|s| s.to_string())
            .or_else(find_loopback);
        let primary_name: Option<String> = match source {
            Source::Desktop => Some(loopback.clone().ok_or(
                "no loopback device found — install BlackHole (brew install blackhole-2ch) \
                 and route your output through it to record desktop audio",
            )?),
            _ => preferred.map(|s| s.to_string()),
        };
        let preferred = primary_name.as_deref();

        let device = match preferred {
            Some(name) => host
                .input_devices()
                .ok()
                .and_then(|mut it| it.find(|d| d.name().map(|n| n == name).unwrap_or(false)))
                .or_else(|| host.default_input_device()),
            None => host.default_input_device(),
        }
        .ok_or("no input device available")?;

        let supported = device
            .default_input_config()
            .map_err(|e| friendly("could not read microphone config", &e.to_string()))?;

        // Prefer 16 kHz (whisper's native rate) when the device offers it —
        // avoids resampling entirely. Otherwise take the default rate and
        // resample on save.
        let mut config = supported.config();
        if let Ok(ranges) = device.supported_input_configs() {
            let target = cpal::SampleRate(16_000);
            for range in ranges {
                if range.sample_format() == supported.sample_format()
                    && range.min_sample_rate() <= target
                    && range.max_sample_rate() >= target
                    && range.channels() <= 2
                {
                    config = range.with_sample_rate(target).config();
                    break;
                }
            }
        }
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
        let desktop_stream = if source == Source::Both {
            let name = loopback.ok_or(
                "no loopback device found — install BlackHole (brew install blackhole-2ch) \
                 to mix desktop audio with your mic",
            )?;
            shared
                .mixing
                .store(true, std::sync::atomic::Ordering::Relaxed);
            Some(build_desktop_stream(&host, &name, shared.clone())?)
        } else {
            None
        };

        Ok(Capture {
            _stream: stream,
            _desktop_stream: desktop_stream,
            shared,
            sample_rate: config.sample_rate.0,
            device_name: device.name().unwrap_or_else(|_| "unknown".into()),
            path: path.to_path_buf(),
        })
    }

    /// Peak level of the most recent callback buffer, 0.0..1.0.
    pub fn level(&self) -> f32 {
        self.shared.peak_milli.load(Ordering::Relaxed) as f32 / 1000.0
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
    let ratio = config.sample_rate.0 as f64 / RECORD_RATE as f64;
    // Resampler carry, kept across callbacks so chunk boundaries don't click:
    // `prev` is the last input sample, `acc` how far the next output sample
    // sits into the current input interval.
    let mut prev = 0.0f32;
    let mut acc = 0.0f64;
    let mut primed = false;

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
                            // sample and sum. Halved so a loud desktop can't
                            // clip the voice out of the mix.
                            if mixing {
                                if let Ok(mut q) = shared.desktop.lock() {
                                    if let Some(d) = q.pop_front() {
                                        out = (out * 0.75 + d * 0.75).clamp(-1.0, 1.0);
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
            |_err| {}, // stream errors surface as silence; the UI stays intact
            None,
        )
        .map_err(|e| friendly("could not open microphone stream", &e.to_string()))
}

/// Write mono 16-bit WAV at 16 kHz — the one format every engine accepts.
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
    host: &cpal::Host,
    name: &str,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String> {
    let device = host
        .input_devices()
        .ok()
        .and_then(|mut it| it.find(|d| d.name().map(|n| n == name).unwrap_or(false)))
        .ok_or_else(|| format!("loopback device '{name}' disappeared"))?;
    let supported = device
        .default_input_config()
        .map_err(|e| friendly("could not read loopback config", &e.to_string()))?;
    let mut config = supported.config();
    config.buffer_size = cpal::BufferSize::Default;

    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => desktop_stream::<f32>(&device, &config, shared),
        cpal::SampleFormat::I16 => desktop_stream::<i16>(&device, &config, shared),
        cpal::SampleFormat::U16 => desktop_stream::<u16>(&device, &config, shared),
        cpal::SampleFormat::I32 => desktop_stream::<i32>(&device, &config, shared),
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
    let ratio = config.sample_rate.0 as f64 / RECORD_RATE as f64;
    let mut prev = 0.0f32;
    let mut acc = 0.0f64;
    let mut primed = false;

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
            |_err| {},
            None,
        )
        .map_err(|e| friendly("could not open the loopback stream", &e.to_string()))
}
