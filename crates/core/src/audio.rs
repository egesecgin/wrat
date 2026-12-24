//! Recording. Up to two tracks at once: track 0 drives the file and the clock,
//! track 1 (system audio in "mic + system") is mixed into it. Each track has
//! its own visualizer buffer and level, which is what lets the UI draw them as
//! two separate graphs.
//!
//! System audio comes from wherever this machine can actually get it, see
//! `resolve_system`. Every backend ends up in the same `Feeder`, whether its
//! samples arrive through a cpal callback or a pipe.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample};
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

/// How many recent mono samples are kept around for the visualizers.
pub const VIZ_SAMPLES: usize = 8192;

/// Everything is recorded at whisper's native rate: mono, 16 kHz, 16-bit.
pub const RECORD_RATE: u32 = 16_000;

/// One signal's live view for the UI.
pub struct Track {
    pub viz: Mutex<VecDeque<f32>>,
    peak_milli: AtomicU32,
}

impl Track {
    fn new() -> Track {
        Track {
            viz: Mutex::new(VecDeque::with_capacity(VIZ_SAMPLES)),
            peak_milli: AtomicU32::new(0),
        }
    }

    /// Peak level of the most recent buffer, 0.0..1.0.
    pub fn level(&self) -> f32 {
        self.peak_milli.load(Ordering::Relaxed) as f32 / 1000.0
    }
}

/// What the system-audio side of a take is doing right now.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SystemState {
    /// This take has no system audio.
    None,
    /// Started, nothing delivered yet (on macOS: the permission dialog).
    Waiting,
    /// Delivering, but so far only exact digital zeros. Either nothing is
    /// playing, or the OS is withholding it without any error.
    Silent,
    /// Real audio has arrived.
    Live,
}

/// State shared between the audio threads and the UI thread.
///
/// Audio is streamed straight to a WAV file as it arrives rather than piling
/// up in a Vec, so memory stays flat and a recording can run as long as there
/// is disk. Downmix, resampling to 16 kHz and i16 conversion all happen on the
/// way in, so the file on disk is already what every engine wants.
pub struct Shared {
    pub tracks: [Track; 2],
    writer: Mutex<Option<WavFile>>,
    /// Frames written so far (at RECORD_RATE), drives the elapsed clock.
    frames: AtomicU64,
    /// Track-1 samples waiting to be mixed in (at RECORD_RATE, mono).
    mix: Mutex<VecDeque<f32>>,
    mixing: AtomicBool,
    /// Set by a stream's error path (device unplugged, helper died). The
    /// callbacks simply stop when that happens, so without this the clock just
    /// freezes and nobody says why.
    /// One for each track, and one for what is about neither (the disk).
    errors: Mutex<[Option<String>; 3]>,
    /// Which tracks that happened to.
    failed: [AtomicBool; 2],
    /// A meeting's two files, instead of `writer`.
    apart: Option<Apart>,
    /// Which track carries system audio, if any.
    system_track: Option<usize>,
    /// 0 waiting, 1 delivering. See `SystemState`.
    system_started: AtomicU8,
    system_heard: AtomicBool,
    /// Whoever listens along while a track is written, see `Tap`. A take that
    /// mixes both has the mix on the first.
    taps: [Mutex<Option<Tap>>; 2],
}

type WavFile = hound::WavWriter<std::io::BufWriter<std::fs::File>>;

impl Shared {
    /// Hold a meeting, or go on with it. Nothing is written while it is held.
    pub(crate) fn pause(&self, on: bool) {
        if let Some(apart) = &self.apart {
            apart.pause(on);
        }
    }

    /// How long a meeting has been recorded, pauses left out.
    pub(crate) fn recorded(&self) -> std::time::Duration {
        let clock = self.apart.as_ref().and_then(|a| a.clock.lock().ok());
        clock.map_or(Default::default(), |c| c.elapsed())
    }

    /// Listen along with a track from here on, see `Tap`. One at a time: a
    /// second call takes over from the first.
    pub(crate) fn listen(&self, track: usize) -> Tap {
        let tap = Tap::default();
        if let Ok(mut slot) = self.taps[track].lock() {
            *slot = Some(tap.clone());
        }
        tap
    }

    /// An input could not be started again.
    pub(crate) fn stopped(&self, track: usize) {
        let what = match track {
            0 => "the microphone stopped",
            _ => "system audio stopped",
        };
        fail(self, Some(track), what);
    }

    fn tap(&self, track: usize) -> Option<Tap> {
        self.taps[track].lock().ok()?.clone()
    }

    fn new(writer: Option<WavFile>, system_track: Option<usize>, apart: Option<Apart>) -> Shared {
        Shared {
            tracks: [Track::new(), Track::new()],
            writer: Mutex::new(writer),
            frames: AtomicU64::new(0),
            mix: Mutex::new(VecDeque::new()),
            mixing: AtomicBool::new(false),
            errors: Default::default(),
            failed: [AtomicBool::new(false), AtomicBool::new(false)],
            apart,
            system_track,
            system_started: AtomicU8::new(0),
            system_heard: AtomicBool::new(false),
            taps: Default::default(),
        }
    }
}

/// Two tracks in two files on one timeline. Neither input's own count of
/// samples is trusted for that: a microphone can be unplugged and system
/// audio can start late, so each file is held to the clock.
struct Apart {
    files: [Mutex<(Option<WavFile>, u64)>; 2],
    clock: Mutex<Clock>,
}

/// Runs while the meeting is recorded and stands still while it is paused.
struct Clock {
    since: Option<std::time::Instant>,
    before: std::time::Duration,
}

impl Clock {
    fn elapsed(&self) -> std::time::Duration {
        self.before + self.since.map_or(Default::default(), |s| s.elapsed())
    }
}

impl Apart {
    fn new(paths: [&Path; 2]) -> Result<Apart, String> {
        let open = |path: &Path| {
            crate::private::create(path)
                .map_err(hound::Error::IoError)
                .and_then(|f| hound::WavWriter::new(std::io::BufWriter::new(f), WAV))
                .map(|w| Mutex::new((Some(w), 0)))
                .map_err(|e| format!("could not create the recording file: {e}"))
        };
        Ok(Apart {
            files: [open(paths[0])?, open(paths[1])?],
            clock: Mutex::new(Clock {
                since: Some(std::time::Instant::now()),
                before: Default::default(),
            }),
        })
    }

    /// Samples since the start, by the clock. None while paused.
    fn due(&self) -> Option<u64> {
        let clock = self.clock.lock().ok()?;
        clock.since?;
        Some((clock.elapsed().as_secs_f64() * RECORD_RATE as f64) as u64)
    }

    /// Add to a track, after the silence it missed. False: the disk said no.
    fn write(&self, track: usize, samples: &[f32], tap: Option<Tap>) -> bool {
        /// Buffers come late by less than this all the time.
        const SLACK: u64 = RECORD_RATE as u64 * 3 / 10;
        let (Some(due), Ok(mut file)) = (self.due(), self.files[track].lock()) else {
            return true;
        };
        let (Some(w), written) = &mut *file else {
            return true;
        };
        let behind = due.saturating_sub(*written + samples.len() as u64);
        let missed = if behind > SLACK { behind } else { 0 };
        let all = (0..missed).map(|_| 0.0).chain(samples.iter().copied());
        for s in all {
            let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            if w.write_sample(v).is_err() {
                return false;
            }
            *written += 1;
        }
        if let Some(mut tap) = tap.as_ref().and_then(|t| t.lock().ok()) {
            // Enough of the silence for a phrase to end in it.
            tap.extend((0..missed.min(RECORD_RATE as u64)).map(|_| 0.0));
            tap.extend(samples.iter().copied());
            tap.end = *written;
        }
        true
    }

    fn pause(&self, on: bool) {
        if let Ok(mut clock) = self.clock.lock() {
            if on {
                clock.before = clock.elapsed();
                clock.since = None;
            } else if clock.since.is_none() {
                clock.since = Some(std::time::Instant::now());
            }
        }
    }
}

/// Make a wav whose process was killed readable to its last whole sample:
/// the length in its header is only as new as the last checkpoint.
pub(crate) fn mend(path: &Path) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    const HEADER: u64 = 44;
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let len = f.metadata()?.len();
    let mut head = [0u8; HEADER as usize];
    f.read_exact(&mut head)?;
    if &head[..4] != b"RIFF" || &head[36..40] != b"data" {
        return Ok(()); // not one of ours, leave it
    }
    let data = (len - HEADER) & !1;
    f.set_len(HEADER + data)?;
    f.seek(SeekFrom::Start(4))?;
    f.write_all(&((HEADER - 8 + data) as u32).to_le_bytes())?;
    f.seek(SeekFrom::Start(40))?;
    f.write_all(&(data as u32).to_le_bytes())
}

/// The samples of a take as they are written to its file (16 kHz mono, the
/// mix when it records both), for something that wants them live. Whoever
/// holds it takes what is there; what nobody takes is dropped, oldest first.
pub(crate) type Tap = Arc<Mutex<Tapped>>;

#[derive(Default)]
pub(crate) struct Tapped {
    samples: VecDeque<f32>,
    /// Samples in the file up to the last one here.
    end: u64,
}

impl Tapped {
    fn push(&mut self, sample: f32) {
        if self.samples.len() >= RECORD_RATE as usize * TAP_SECS {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        self.end += 1;
    }

    pub fn extend(&mut self, samples: impl IntoIterator<Item = f32>) {
        samples.into_iter().for_each(|s| self.push(s));
    }

    /// What is there, and where in the file it starts.
    pub fn take(&mut self) -> (u64, Vec<f32>) {
        let start = self.end.saturating_sub(self.samples.len() as u64);
        (start, self.samples.drain(..).collect())
    }
}

/// How much a `Tap` keeps for a reader that has fallen behind.
const TAP_SECS: usize = 30;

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
/// PulseAudio monitor source.
pub const LOOPBACK_HINTS: [&str; 7] = [
    "blackhole",
    "loopback",
    "soundflower",
    "vb-cable",
    "monitor",
    "virtual",
    "aggregate",
];

fn is_loopback_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    LOOPBACK_HINTS.iter().any(|h| lower.contains(h))
}

/// First installed loopback-ish *input*, if any.
pub fn find_loopback() -> Option<String> {
    list_devices()
        .ok()?
        .into_iter()
        .find(|d| is_loopback_name(d))
}

/// cpal 0.17 deprecates `Device::name()` in favour of `description()`, but a
/// plain name is exactly what the settings list and the config file want, so
/// it is wrapped once here instead of sprinkling allow attributes around.
fn device_name(device: &cpal::Device) -> Option<String> {
    #[allow(deprecated)]
    device.name().ok()
}

/// Stream config for capturing from `device`. A tapped output device has no
/// input scope at all, so its format has to be read from the output side.
fn capture_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, String> {
    if device.supports_input() {
        device.default_input_config()
    } else {
        device.default_output_config()
    }
    .map_err(|e| friendly("could not read the device's audio format", &e.to_string()))
}

// ── where system audio comes from ───────────────────────────────────────────

/// A system-audio backend chosen for this machine.
pub enum SystemInput {
    /// An ordinary cpal device: a loopback driver, or (Windows) the default
    /// output, which WASAPI loops back.
    Device(cpal::Device, String),
    /// A child process writing f32le mono 16 kHz to stdout.
    Command(Vec<String>),
    /// The macOS helper app (see `systap`).
    #[cfg(target_os = "macos")]
    MacHelper,
}

/// Decide how to reach system audio. The rule, on every platform: use what
/// hears everything without the user having to re-route anything, and only
/// then a driver that needs routing.
///
/// 1. `WRAT_SYSTEM_CMD`, for anyone with an unusual setup: any command that
///    writes f32le mono 16 kHz to stdout.
/// 2. The device named in the config, if it still exists.
/// 3. The default output when it *is* a loopback (BlackHole selected as the
///    output): its input carries exactly what is playing.
/// 4. The native route. macOS 14.2+: a global tap in a helper app. It covers
///    every output including Bluetooth headsets, which a per-device tap can't.
///    Windows: WASAPI loopback. Linux: the PulseAudio/PipeWire monitor.
/// 5. Any loopback input, which only hears what was routed into it.
pub fn resolve_system(explicit: Option<&str>) -> Result<SystemInput, String> {
    if let Ok(cmd) = std::env::var("WRAT_SYSTEM_CMD") {
        let parts: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        if !parts.is_empty() {
            return Ok(SystemInput::Command(parts));
        }
    }
    let host = cpal::default_host();
    let named = |name: &str, devices: Option<Box<dyn Iterator<Item = cpal::Device>>>| {
        devices.and_then(|mut it| it.find(|d| device_name(d).as_deref() == Some(name)))
    };
    let all = || -> Option<Box<dyn Iterator<Item = cpal::Device>>> {
        host.devices()
            .ok()
            .map(|d| Box::new(d) as Box<dyn Iterator<Item = cpal::Device>>)
    };
    if let Some(name) = explicit {
        if let Some(found) = named(name, all()) {
            return Ok(SystemInput::Device(found, name.to_string()));
        }
    }
    let output = host.default_output_device();
    if let Some(out) = &output {
        let name = device_name(out).unwrap_or_default();
        if out.supports_input() && is_loopback_name(&name) {
            return Ok(SystemInput::Device(
                out.clone(),
                format!("{name} (loopback)"),
            ));
        }
    }

    #[cfg(target_os = "macos")]
    if crate::systap::supported() {
        return Ok(SystemInput::MacHelper);
    }
    #[cfg(target_os = "windows")]
    if let Some(out) = output {
        if !out.supports_input() {
            let name = device_name(&out).unwrap_or_else(|| "system output".into());
            return Ok(SystemInput::Device(out, format!("{name} (system audio)")));
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(cmd) = linux_monitor_command() {
        return Ok(SystemInput::Command(cmd));
    }

    if let Some(name) = find_loopback() {
        if let Some(found) = named(&name, all()) {
            return Ok(SystemInput::Device(found, format!("{name} (loopback)")));
        }
    }
    Err(if cfg!(target_os = "linux") {
        "no way to hear system audio: install pulseaudio-utils (parec) or pipewire (pw-cat)".into()
    } else if cfg!(target_os = "macos") {
        "system audio needs macOS 14.2+; on older macOS install a loopback driver \
         (brew install --cask blackhole-2ch) and route your output through it"
            .into()
    } else {
        "no output device to capture".into()
    })
}

/// A stand-in for the microphone: `WRAT_MIC_CMD`, a command that writes
/// f32le mono 16 kHz to stdout, as `WRAT_SYSTEM_CMD` does for system audio.
/// With both set a whole run of wrat opens no device.
fn mic_command() -> Option<Vec<String>> {
    let cmd = std::env::var("WRAT_MIC_CMD").ok()?;
    let parts: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
    (!parts.is_empty()).then_some(parts)
}

/// Whatever is installed that can record the default sink's monitor. These
/// all speak to both PulseAudio and PipeWire's Pulse layer, and unlike ALSA
/// (cpal's Linux backend) they can name the monitor without any configuration.
#[cfg(target_os = "linux")]
fn linux_monitor_command() -> Option<Vec<String>> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    if crate::engine::find_bin(&["parec"]).is_some() {
        return Some(v(&[
            "parec",
            "-d",
            "@DEFAULT_MONITOR@",
            "--raw",
            "--format=float32le",
            "--rate=16000",
            "--channels=1",
            "--latency-msec=50",
        ]));
    }
    if crate::engine::find_bin(&["pw-cat"]).is_some() {
        return Some(v(&[
            "pw-cat",
            "--record",
            "--raw",
            "-P",
            "{ stream.capture.sink=true }",
            "--rate",
            "16000",
            "--channels",
            "1",
            "--format",
            "f32",
            "-",
        ]));
    }
    if crate::engine::find_bin(&["ffmpeg"]).is_some() {
        return Some(v(&[
            "ffmpeg",
            "-loglevel",
            "quiet",
            "-f",
            "pulse",
            "-i",
            "@DEFAULT_MONITOR@",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-f",
            "f32le",
            "-",
        ]));
    }
    None
}

/// Human-readable answer to "where would system audio come from", for the
/// settings line. Ok(label) or Err(why it can't work).
pub fn system_label(explicit: Option<&str>) -> Result<String, String> {
    Ok(match resolve_system(explicit)? {
        SystemInput::Device(_, label) => label,
        SystemInput::Command(cmd) => format!("{} (monitor)", cmd[0]),
        #[cfg(target_os = "macos")]
        SystemInput::MacHelper => "everything your Mac plays".to_string(),
    })
}

// ── capture ─────────────────────────────────────────────────────────────────

pub struct Capture {
    /// With the track each one feeds.
    streams: Vec<(usize, cpal::Stream)>,
    /// Pipe-fed audio: the producers and their reader threads' stop flag.
    children: Vec<(usize, std::process::Child)>,
    stop: Arc<AtomicBool>,
    #[cfg(unix)]
    fifo: Option<PathBuf>,
    /// Something the user should know that didn't stop the recording, e.g.
    /// "both" falling back to mic-only.
    pub warning: Option<String>,
    pub shared: Arc<Shared>,
    /// Sample rate of each track's visualizer buffer.
    pub rates: [u32; 2],
    /// Display labels, one per live track.
    pub labels: Vec<&'static str>,
    pub device_name: String,
    path: PathBuf,
    /// `finish` ran: the file is a recording someone wants. Otherwise it is
    /// dropped along with the capture.
    finished: bool,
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
        "access is denied",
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

/// The streaming resampler: linear, with its carry kept across buffers so
/// chunk boundaries don't click. `prev` is the last input sample, `acc` how far
/// the next output sample sits into the current input interval.
pub struct Resampler {
    ratio: f64,
    prev: f32,
    acc: f64,
    primed: bool,
}

impl Resampler {
    pub fn new(input_rate: u32) -> Resampler {
        Resampler {
            ratio: input_rate as f64 / RECORD_RATE as f64,
            prev: 0.0,
            acc: 0.0,
            primed: false,
        }
    }

    /// Feed one input sample; `out` runs for each output sample it produces
    /// (none when downsampling mid-interval, several when upsampling).
    pub fn push(&mut self, mono: f32, mut out: impl FnMut(f32)) {
        if !self.primed {
            self.prev = mono;
            self.primed = true;
        }
        while self.acc <= 1.0 {
            out(self.prev + (mono - self.prev) * self.acc as f32);
            self.acc += self.ratio;
        }
        self.acc -= 1.0;
        self.prev = mono;
    }
}

/// Everything between "a buffer of mono samples arrived" and the file: level,
/// visualizer ring, resampling, and either writing (track 0) or queueing for
/// the mix (track 1).
struct Feeder {
    shared: Arc<Shared>,
    track: usize,
    resampler: Resampler,
    /// Resampled, on the way to a meeting's file.
    chunk: Vec<f32>,
}

impl Feeder {
    fn new(shared: Arc<Shared>, track: usize, rate: u32) -> Feeder {
        Feeder {
            shared,
            track,
            resampler: Resampler::new(rate),
            chunk: Vec::new(),
        }
    }

    fn push(&mut self, samples: impl Iterator<Item = f32>) {
        let shared = self.shared.clone();
        let track = &shared.tracks[self.track];
        let is_system = shared.system_track == Some(self.track);
        let Ok(mut viz) = track.viz.lock() else {
            return;
        };
        let mut peak = 0.0f32;
        let mut heard = false;
        if let Some(apart) = &shared.apart {
            self.chunk.clear();
            for mono in samples {
                peak = peak.max(mono.abs());
                heard |= mono != 0.0;
                if viz.len() >= VIZ_SAMPLES {
                    viz.pop_front();
                }
                viz.push_back(mono);
                self.resampler.push(mono, |out| self.chunk.push(out));
            }
            if !apart.write(self.track, &self.chunk, shared.tap(self.track)) {
                fail(
                    &shared,
                    None,
                    "could not write the recording, is the disk full?",
                );
            }
        } else if self.track == 0 {
            let Ok(mut writer) = shared.writer.lock() else {
                return;
            };
            let mixing = shared.mixing.load(Ordering::Relaxed);
            let tap = shared.tap(0);
            let mut tap = tap.as_ref().and_then(|t| t.lock().ok());
            let mut written = 0u64;
            for mono in samples {
                peak = peak.max(mono.abs());
                heard |= mono != 0.0;
                if viz.len() >= VIZ_SAMPLES {
                    viz.pop_front();
                }
                viz.push_back(mono);
                let Some(w) = writer.as_mut() else { continue };
                self.resampler.push(mono, |mut out| {
                    // "both": one queued sample per written sample, each side
                    // at half gain so the sum can never clip.
                    if mixing {
                        if let Ok(mut q) = shared.mix.lock() {
                            if let Some(d) = q.pop_front() {
                                out = out * 0.5 + d * 0.5;
                            }
                        }
                    }
                    let v = (out.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                    if w.write_sample(v).is_ok() {
                        written += 1;
                    }
                    if let Some(tap) = tap.as_mut() {
                        tap.push(out);
                    }
                });
            }
            if written > 0 {
                shared.frames.fetch_add(written, Ordering::Relaxed);
            }
        } else {
            let Ok(mut q) = shared.mix.lock() else { return };
            for mono in samples {
                peak = peak.max(mono.abs());
                heard |= mono != 0.0;
                if viz.len() >= VIZ_SAMPLES {
                    viz.pop_front();
                }
                viz.push_back(mono);
                self.resampler.push(mono, |out| q.push_back(out));
            }
            // Don't let the queue grow without bound if the mic stalls.
            while q.len() > RECORD_RATE as usize * 2 {
                q.pop_front();
            }
        }
        track
            .peak_milli
            .store((peak.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
        if is_system {
            shared.system_started.store(1, Ordering::Relaxed);
            if heard {
                shared.system_heard.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// `track` is the one that stopped, when that is what happened.
fn fail(shared: &Shared, track: Option<usize>, what: &str) {
    if let Some(track) = track {
        shared.failed[track].store(true, Ordering::Relaxed);
    }
    if let Ok(mut errors) = shared.errors.lock() {
        errors[track.unwrap_or(2)].get_or_insert_with(|| what.to_string());
    }
}

/// Open a cpal stream on `device` feeding `track`. Returns the stream and the
/// rate its visualizer buffer runs at.
fn open_stream(
    device: &cpal::Device,
    shared: Arc<Shared>,
    track: usize,
) -> Result<(cpal::Stream, u32), String> {
    // Always the device's own rate. Asking for 16 kHz looked free, but on macOS
    // cpal sets the *device's* nominal rate to match, which re-clocks it for
    // every other app using it and fails the recording if it doesn't settle.
    let supported = capture_config(device)?;
    let mut config = supported.config();
    config.buffer_size = cpal::BufferSize::Default;
    let rate = config.sample_rate;
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => build::<f32>(device, &config, shared, track),
        cpal::SampleFormat::I16 => build::<i16>(device, &config, shared, track),
        cpal::SampleFormat::U16 => build::<u16>(device, &config, shared, track),
        cpal::SampleFormat::I8 => build::<i8>(device, &config, shared, track),
        cpal::SampleFormat::I32 => build::<i32>(device, &config, shared, track),
        cpal::SampleFormat::U8 => build::<u8>(device, &config, shared, track),
        cpal::SampleFormat::U32 => build::<u32>(device, &config, shared, track),
        cpal::SampleFormat::F64 => build::<f64>(device, &config, shared, track),
        other => Err(format!("unsupported sample format: {other:?}")),
    }?;
    stream
        .play()
        .map_err(|e| friendly("could not start the audio stream", &e.to_string()))?;
    Ok((stream, rate))
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: Arc<Shared>,
    track: usize,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample,
    f32: FromSample<T>,
{
    let channels = (config.channels as usize).max(1);
    let errors = shared.clone();
    let mut feeder = Feeder::new(shared, track, config.sample_rate);
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                feeder.push(data.chunks(channels).map(|frame| {
                    frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / frame.len() as f32
                }));
            },
            move |err| fail(&errors, Some(track), &format!("the input stopped: {err}")),
            None,
        )
        .map_err(|e| friendly("could not open the audio stream", &e.to_string()))
}

/// Play silence on an output that is being looped back. WASAPI hands over
/// nothing at all while nothing plays: a take of system audio lost its pauses
/// and its clock stood still until the first sound. Without it the take still
/// works, so a failure is not worth a word.
#[cfg(windows)]
fn play_silence(device: &cpal::Device) -> Option<cpal::Stream> {
    if device.supports_input() {
        return None;
    }
    let supported = device.default_output_config().ok()?;
    // What the Windows mixer always runs in; zero bytes are silence in it.
    if supported.sample_format() != cpal::SampleFormat::F32 {
        return None;
    }
    let stream = device
        .build_output_stream(
            &supported.config(),
            |out: &mut [f32], _| out.fill(0.0),
            |_| {},
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some(stream)
}

/// Pump f32le mono 16 kHz from `pipe` into a track until EOF or `stop`.
fn pump(
    mut pipe: impl Read + Send + 'static,
    shared: Arc<Shared>,
    track: usize,
    stop: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let mut feeder = Feeder::new(shared.clone(), track, RECORD_RATE);
        let mut buf = [0u8; 4096];
        let mut held = 0usize;
        // Producers can be slow to start, so nothing having arrived yet isn't
        // a failure; only an EOF after real data is.
        let mut any = false;
        let what = if shared.system_track == Some(track) {
            "system audio"
        } else {
            "the microphone"
        };
        while !stop.load(Ordering::Relaxed) {
            match pipe.read(&mut buf[held..]) {
                Ok(0) if any => {
                    if !stop.load(Ordering::Relaxed) {
                        fail(&shared, Some(track), &format!("{what} stopped"));
                    }
                    return;
                }
                Ok(0) => std::thread::sleep(std::time::Duration::from_millis(20)),
                Ok(n) => {
                    any = true;
                    let total = held + n;
                    let whole = total - total % 4;
                    feeder.push(
                        buf[..whole]
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|b| f32::from_le_bytes(*b)),
                    );
                    buf.copy_within(whole..total, 0);
                    held = total - whole;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => {
                    fail(&shared, Some(track), &format!("{what} stopped: {e}"));
                    return;
                }
            }
        }
    });
}

/// A started system-audio backend.
#[derive(Default)]
struct SystemRunning {
    stream: Option<cpal::Stream>,
    #[cfg(windows)]
    silence: Option<cpal::Stream>,
    child: Option<std::process::Child>,
    #[cfg(unix)]
    fifo: Option<PathBuf>,
    rate: u32,
    label: String,
}

fn start_system(
    input: SystemInput,
    shared: Arc<Shared>,
    track: usize,
    stop: Arc<AtomicBool>,
) -> Result<SystemRunning, String> {
    let mut running = SystemRunning {
        rate: RECORD_RATE,
        ..Default::default()
    };
    match input {
        SystemInput::Device(device, label) => {
            let (stream, rate) = open_stream(&device, shared, track)?;
            running.stream = Some(stream);
            #[cfg(windows)]
            {
                running.silence = play_silence(&device);
            }
            running.rate = rate;
            running.label = label;
        }
        SystemInput::Command(cmd) => {
            let mut child = crate::child::quiet(&mut std::process::Command::new(&cmd[0]))
                .args(&cmd[1..])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| format!("could not run {}: {e}", cmd[0]))?;
            let out = child
                .stdout
                .take()
                .ok_or("no stdout from the capture command")?;
            pump(out, shared, track, stop);
            running.child = Some(child);
            running.label = format!("{} (monitor)", cmd[0]);
        }
        #[cfg(target_os = "macos")]
        SystemInput::MacHelper => {
            let fifo = crate::systap::spawn_helper()?;
            let pipe = crate::systap::open_reader(&fifo)?;
            pump(pipe, shared, track, stop);
            running.fifo = Some(fifo);
            running.label = "everything your Mac plays".to_string();
        }
    }
    Ok(running)
}

impl Capture {
    /// Begin recording to `path` (a 16 kHz mono WAV that grows as you talk).
    pub fn start_with(
        preferred: Option<&str>,
        path: &Path,
        source: Source,
        desktop_name: Option<&str>,
    ) -> Result<Capture, String> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Owner-only from the first sample: the temp folder is shared on Linux.
        let writer = crate::private::create(path)
            .map_err(hound::Error::IoError)
            .and_then(|f| hound::WavWriter::new(std::io::BufWriter::new(f), WAV))
            .map_err(|e| format!("could not create the recording file: {e}"))?;
        let shared = Arc::new(Shared::new(
            Some(writer),
            match source {
                Source::Mic => None,
                Source::Desktop => Some(0),
                Source::Both => Some(1),
            },
            None,
        ));
        Capture::open(shared, path, preferred, source, desktop_name)
    }

    /// Record the microphone and the system audio to a file each, on one
    /// timeline, until `close_apart`. Unlike a take it is never deleted here.
    pub(crate) fn start_apart(
        preferred: Option<&str>,
        paths: [&Path; 2],
        desktop_name: Option<&str>,
    ) -> Result<Capture, String> {
        let apart = Apart::new(paths)?;
        let shared = Arc::new(Shared::new(None, Some(1), Some(apart)));
        let mut capture = Capture::open(shared, paths[0], preferred, Source::Both, desktop_name)?;
        capture.finished = true;
        Ok(capture)
    }

    /// Start the inputs of `source` on `shared`.
    fn open(
        shared: Arc<Shared>,
        path: &Path,
        preferred: Option<&str>,
        source: Source,
        desktop_name: Option<&str>,
    ) -> Result<Capture, String> {
        let stop = Arc::new(AtomicBool::new(false));

        let mut capture = Capture {
            streams: Vec::new(),
            children: Vec::new(),
            stop: stop.clone(),
            #[cfg(unix)]
            fifo: None,
            warning: None,
            shared: shared.clone(),
            rates: [RECORD_RATE; 2],
            labels: Vec::new(),
            device_name: String::new(),
            path: path.to_path_buf(),
            finished: false,
        };

        if source == Source::Desktop {
            let input = resolve_system(desktop_name)?;
            let running = start_system(input, shared, 0, stop)?;
            capture.adopt(running, 0);
            capture.labels = vec!["system"];
            return Ok(capture);
        }

        if let Some(cmd) = mic_command() {
            let input = SystemInput::Command(cmd);
            let running = start_system(input, shared.clone(), 0, stop.clone())?;
            capture.adopt(running, 0);
            capture.device_name = "WRAT_MIC_CMD".into();
            capture.labels = vec!["mic"];
        } else {
            capture.open_mic(preferred)?;
        }

        // Best effort: the mic is already running, and throwing away a working
        // recording because the system half failed is worse than recording
        // mic-only and saying so.
        if source == Source::Both {
            let started = resolve_system(desktop_name)
                .and_then(|input| start_system(input, shared.clone(), 1, stop));
            match started {
                Ok(running) => {
                    capture.adopt(running, 1);
                    shared.mixing.store(true, Ordering::Relaxed);
                    capture.labels.push("system");
                }
                Err(e) => {
                    capture.warning = Some(format!("recording mic only, system audio failed: {e}"));
                }
            }
        }
        Ok(capture)
    }

    fn open_mic(&mut self, preferred: Option<&str>) -> Result<(), String> {
        let host = cpal::default_host();
        // The mic keeps its fall back to the default input: a device unplugged
        // since the config was written should not stop a recording.
        let chosen = preferred.and_then(|name| {
            host.input_devices()
                .ok()
                .and_then(|mut it| it.find(|d| device_name(d).as_deref() == Some(name)))
        });
        let device = chosen
            .or_else(|| host.default_input_device())
            .ok_or("no input device available")?;
        let (stream, rate) = open_stream(&device, self.shared.clone(), 0)?;
        self.streams.push((0, stream));
        self.rates[0] = rate;
        self.device_name = device_name(&device).unwrap_or_else(|| "unknown".into());
        self.labels = vec!["mic"];
        // Recording from another microphone than the one chosen is worth a
        // word: otherwise it looks as if the choice did nothing.
        if let Some(name) = preferred.filter(|name| *name != self.device_name) {
            self.warning = Some(format!(
                "{name} is not connected, recording from {}",
                self.device_name
            ));
        }
        Ok(())
    }

    /// A recording with no device behind it: `voice` (16 kHz mono) is fed
    /// in as if it were being said, in real time and over again, until the
    /// take ends. It opens no microphone and asks for no permission: for
    /// scripted runs of a front-end, and its tests.
    pub fn stand_in(path: &Path, voice: Vec<f32>) -> Result<Capture, String> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let writer = hound::WavWriter::create(path, WAV)
            .map_err(|e| format!("could not create the recording file: {e}"))?;
        let shared = Arc::new(Shared::new(Some(writer), None, None));
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (shared, stop) = (shared.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut feeder = Feeder::new(shared, 0, RECORD_RATE);
                // 20 ms at a time, as a device would.
                const CHUNK: usize = RECORD_RATE as usize / 50;
                let mut at = 0usize;
                let mut next = std::time::Instant::now();
                while !stop.load(Ordering::Relaxed) {
                    if !voice.is_empty() {
                        feeder.push((0..CHUNK).map(|i| voice[(at + i) % voice.len()]));
                        at = (at + CHUNK) % voice.len();
                    }
                    // By the clock, not by a fixed sleep: those run long, and
                    // the voice came out a fifth slower than it was said.
                    next += std::time::Duration::from_millis(20);
                    std::thread::sleep(next.saturating_duration_since(std::time::Instant::now()));
                }
            });
        }
        Ok(Capture {
            streams: Vec::new(),
            children: Vec::new(),
            stop,
            #[cfg(unix)]
            fifo: None,
            warning: None,
            shared,
            rates: [RECORD_RATE; 2],
            labels: vec!["mic"],
            device_name: "Stand-in".into(),
            path: path.to_path_buf(),
            finished: false,
        })
    }

    fn adopt(&mut self, running: SystemRunning, track: usize) {
        self.streams.extend(running.stream.map(|s| (track, s)));
        self.children.extend(running.child.map(|c| (track, c)));
        #[cfg(windows)]
        self.streams.extend(running.silence.map(|s| (track, s)));
        #[cfg(unix)]
        if running.fifo.is_some() {
            self.fifo = running.fifo;
        }
        self.rates[track] = running.rate;
        if track == 0 {
            self.device_name = running.label;
        }
    }

    /// Start a meeting's track again after its input stopped, on whatever
    /// device is there now.
    pub(crate) fn revive(
        &mut self,
        track: usize,
        preferred: Option<&str>,
        desktop_name: Option<&str>,
    ) -> Result<(), String> {
        self.streams.retain(|(t, _)| *t != track);
        self.children.retain_mut(|(t, child)| {
            if *t == track {
                let _ = child.kill();
                let _ = child.wait();
            }
            *t != track
        });
        let command = if track == 0 { mic_command() } else { None };
        if let (0, None) = (track, &command) {
            self.open_mic(preferred)?;
        } else {
            let input = match command {
                Some(cmd) => SystemInput::Command(cmd),
                None => resolve_system(desktop_name)?,
            };
            return self.restart(track, input);
        }
        self.works_again(track);
        Ok(())
    }

    fn restart(&mut self, track: usize, input: SystemInput) -> Result<(), String> {
        let running = start_system(input, self.shared.clone(), track, self.stop.clone())?;
        self.adopt(running, track);
        self.works_again(track);
        Ok(())
    }

    fn works_again(&self, track: usize) {
        self.shared.failed[track].store(false, Ordering::Relaxed);
        if let Ok(mut errors) = self.shared.errors.lock() {
            errors[track] = None;
        }
    }

    /// The tracks of a meeting that need `revive`: their input said it
    /// stopped, or the microphone has been quiet about it for five seconds.
    /// Even a silent room is samples.
    pub(crate) fn stopped_tracks(&self) -> Vec<usize> {
        let failed = |t: usize| self.shared.failed[t].load(Ordering::Relaxed);
        let mute = |t: usize| t == 0 && self.behind(t) > std::time::Duration::from_secs(5);
        (0..2).filter(|t| failed(*t) || mute(*t)).collect()
    }

    /// How long nothing at all has come in on a meeting's track, silence
    /// included. Zero while it is paused.
    pub(crate) fn behind(&self, track: usize) -> std::time::Duration {
        let samples = self.shared.apart.as_ref().and_then(|apart| {
            let written = apart.files[track].lock().ok()?.1;
            Some(apart.due()?.saturating_sub(written))
        });
        std::time::Duration::from_secs(samples.unwrap_or(0) / RECORD_RATE as u64)
    }

    /// Close a meeting's two files.
    pub(crate) fn close_apart(self) -> Result<(), String> {
        let shared = self.shared.clone();
        drop(self); // the inputs stop first
        let mut done = Ok(());
        for file in shared.apart.iter().flat_map(|a| &a.files) {
            let writer = file.lock().ok().and_then(|mut f| f.0.take());
            if let Some(Err(e)) = writer.map(|w| w.finalize()) {
                done = Err(format!("could not finalize the recording: {e}"));
            }
        }
        done
    }

    /// Level of the primary track, 0.0..1.0.
    pub fn level(&self) -> f32 {
        self.shared.tracks[0].level()
    }

    pub fn seconds(&self) -> f32 {
        self.shared.frames.load(Ordering::Relaxed) as f32 / RECORD_RATE as f32
    }

    pub fn system_state(&self) -> SystemState {
        if self.shared.system_track.is_none() {
            SystemState::None
        } else if self.shared.system_heard.load(Ordering::Relaxed) {
            SystemState::Live
        } else if self.shared.system_started.load(Ordering::Relaxed) == 0 {
            SystemState::Waiting
        } else {
            SystemState::Silent
        }
    }

    /// Bring the file on disk up to date, header included. A WAV's length is
    /// only written when the file is closed, so a recording whose process was
    /// killed (the window closed, a crash) read as zero seconds however long
    /// it had run. Call this every few seconds and at most those seconds are
    /// lost.
    pub fn checkpoint(&self) {
        if let Ok(mut writer) = self.shared.writer.lock() {
            if let Some(w) = writer.as_mut() {
                let _ = w.flush();
            }
        }
        for file in self.shared.apart.iter().flat_map(|a| &a.files) {
            if let Ok(mut file) = file.lock() {
                if let Some(w) = file.0.as_mut() {
                    let _ = w.flush();
                }
            }
        }
    }

    /// Why a stream stopped, if one did.
    pub fn error(&self) -> Option<String> {
        self.shared
            .errors
            .lock()
            .ok()?
            .iter()
            .flatten()
            .next()
            .cloned()
    }

    /// Stop everything, close the file, and hand back the finished recording
    /// (path plus its duration in seconds).
    pub fn finish(mut self) -> Result<(PathBuf, f32), String> {
        self.finished = true;
        let shared = self.shared.clone();
        let path = self.path.clone();
        drop(self); // stops the streams first, so nothing can still be writing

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

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.streams.clear();
        for (_, child) in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(unix)]
        if let Some(fifo) = self.fifo.take() {
            // The reader thread closes its end when it sees `stop`, which is
            // what tells the helper to exit.
            let _ = std::fs::remove_file(fifo);
        }
        // A take that was cancelled, restarted or never got its device: its
        // audio is something you chose not to keep. It used to stay in the
        // temp folder (megabytes of unwanted recordings) until the OS got
        // around to it, which on Windows is never.
        if !self.finished {
            if let Ok(mut writer) = self.shared.writer.lock() {
                writer.take();
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// What every file wrat records is: 16 kHz, mono, 16 bits.
pub(crate) const WAV: hound::WavSpec = hound::WavSpec {
    channels: 1,
    sample_rate: RECORD_RATE,
    bits_per_sample: 16,
    sample_format: hound::SampleFormat::Int,
};

/// Write mono 16-bit WAV at 16 kHz, the one format every engine accepts.
pub fn write_wav(path: &std::path::Path, samples: &[f32]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("could not create wav: {e}"))?;
    write_wav_into(file, samples)
}

/// `write_wav`, readable by the owner only: the temp folder is shared on Linux.
pub(crate) fn write_private_wav(path: &std::path::Path, samples: &[f32]) -> Result<(), String> {
    let file = crate::private::create(path).map_err(|e| format!("could not create wav: {e}"))?;
    write_wav_into(file, samples)
}

fn write_wav_into(file: std::fs::File, samples: &[f32]) -> Result<(), String> {
    let mut writer = hound::WavWriter::new(std::io::BufWriter::new(file), WAV)
        .map_err(|e| format!("could not create wav: {e}"))?;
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

/// `wrat audio-check`: listen to the system for a few seconds and say plainly
/// what came through. The first thing to run when desktop recording misbehaves.
pub fn check_system(seconds: u32) -> Result<(), String> {
    println!("where it comes from: {}", system_label(None)?);
    println!("play something now. listening for {seconds}s...\n");
    let path = std::env::temp_dir().join(format!("wrat-check-{}.wav", std::process::id()));
    let cap = Capture::start_with(None, &path, Source::Desktop, None)?;
    let mut loudest = 0.0f32;
    for second in 1..=seconds {
        let mut peak = 0.0f32;
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            peak = peak.max(cap.level());
        }
        loudest = loudest.max(peak);
        let bars = "#".repeat((peak * 40.0) as usize);
        println!(
            "{second:>3}s  {:<8} {bars}",
            format!("{:?}", cap.system_state()).to_lowercase()
        );
    }
    let state = cap.system_state();
    let error = cap.error();
    let _ = cap.finish();
    let _ = std::fs::remove_file(&path);
    println!();
    match (state, error) {
        (_, Some(e)) => println!("problem: {e}"),
        (SystemState::Live, _) => {
            println!("working: heard audio, peak level {:.0}%.", loudest * 100.0)
        }
        (SystemState::Waiting, _) if cfg!(target_os = "macos") => {
            println!("still waiting: macOS is asking for permission, click Allow for Wrat Audio, then run this again.")
        }
        (SystemState::Waiting, _) => println!("nothing arrived from the capture command."),
        _ if cfg!(target_os = "macos") => println!(
            "only silence. Either nothing was playing, or Wrat Audio isn't allowed:\n\
             System Settings > Privacy & Security > System Audio Recording > Wrat Audio."
        ),
        _ => println!("only silence: was anything playing?"),
    }
    Ok(())
}

/// Bring a quiet recording up to a level speech models like, so dictating at a
/// whisper works. Only ever raises, and leaves a take that is already loud
/// enough untouched.
pub fn lift_quiet_take(path: &Path) {
    const TARGET: f32 = 0.7;
    const MAX_GAIN: f32 = 12.0;
    let Ok(mut reader) = hound::WavReader::open(path) else {
        return;
    };
    let spec = reader.spec();
    let samples: Vec<i16> = reader.samples::<i16>().filter_map(Result::ok).collect();
    drop(reader);
    let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0) as f32 / i16::MAX as f32;
    // Below this it's room noise: amplifying nothing helps nobody.
    if !(0.003..TARGET / 1.5).contains(&peak) {
        return;
    }
    let gain = (TARGET / peak).min(MAX_GAIN);
    let Ok(mut writer) = hound::WavWriter::create(path, spec) else {
        return;
    };
    for s in samples {
        let _ = writer.write_sample((s as f32 * gain).clamp(-32768.0, 32767.0) as i16);
    }
    let _ = writer.finalize();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in take records its voice in real time with no device: the
    /// graph hears it, the clock runs, the file is a WAV of that length; one
    /// thrown away leaves no file.
    #[test]
    fn a_stand_in_take_records_without_a_device() {
        let path = std::env::temp_dir().join(format!("wrat-stand-in-{}.wav", std::process::id()));
        let voice: Vec<f32> = (0..1600).map(|i| (i as f32 * 0.07).sin() * 0.4).collect();
        let cap = Capture::stand_in(&path, voice.clone()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            cap.seconds() > 0.1 && cap.level() > 0.1,
            "{} s at {}",
            cap.seconds(),
            cap.level()
        );
        assert_eq!(cap.labels, ["mic"]);
        let (wav, seconds) = cap.finish().unwrap();
        let r = hound::WavReader::open(&wav).unwrap();
        assert!((r.duration() as f32 / RECORD_RATE as f32 - seconds).abs() < 0.05);
        let _ = std::fs::remove_file(&wav);
        let dropped = Capture::stand_in(&path, voice).unwrap();
        drop(dropped);
        assert!(!path.exists());
    }

    #[test]
    fn quiet_takes_get_lifted_and_loud_ones_left_alone() {
        let path = std::env::temp_dir().join(format!("wrat-lift-{}.wav", std::process::id()));
        let peak_after = |amp: f32| {
            write_wav(
                &path,
                &(0..8000)
                    .map(|i| (i as f32 * 0.1).sin() * amp)
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            lift_quiet_take(&path);
            let mut r = hound::WavReader::open(&path).unwrap();
            r.samples::<i16>()
                .map(|s| s.unwrap().unsigned_abs())
                .max()
                .unwrap() as f32
                / 32767.0
        };
        assert!((peak_after(0.1) - 0.7).abs() < 0.02);
        assert!((peak_after(0.9) - 0.9).abs() < 0.02);
        assert!(peak_after(0.001) < 0.002);
        let _ = std::fs::remove_file(&path);
    }

    /// The whole pipe route end to end, the same one Linux monitors and the
    /// macOS helper use: a real process, real f32le, a real file at the end.
    #[test]
    fn piped_system_audio_reaches_the_file_and_the_graph() {
        if crate::engine::find_bin(&["ffmpeg"]).is_none() {
            return;
        }
        // ffmpeg takes seconds to start on a busy machine. After that, enough
        // time for something to be in the file.
        let live = |cap: &Capture| {
            let live = (0..1500).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                cap.system_state() == SystemState::Live
            });
            std::thread::sleep(std::time::Duration::from_millis(1000));
            live
        };
        std::env::set_var(
            "WRAT_SYSTEM_CMD",
            "ffmpeg -loglevel quiet -re -f lavfi -i sine=frequency=440:sample_rate=16000 -ac 1 -ar 16000 -f f32le -",
        );
        let path = std::env::temp_dir().join(format!("wrat-pipe-test-{}.wav", std::process::id()));
        let cap = Capture::start_with(None, &path, Source::Desktop, None).unwrap();
        assert_eq!(cap.labels, vec!["system"]);
        assert!(live(&cap), "{:?}", cap.system_state());
        assert!(cap.shared.tracks[0].level() > 0.01, "the graph got nothing");
        assert!(cap.error().is_none());
        let (out, seconds) = cap.finish().unwrap();
        assert!(seconds > 0.5, "only {seconds}s recorded");
        let mut reader = hound::WavReader::open(&out).unwrap();
        let peak = reader
            .samples::<i16>()
            .map(|s| s.unwrap().unsigned_abs())
            .max()
            .unwrap();
        assert!(peak > 500, "the file is silent (peak {peak})");
        let _ = std::fs::remove_file(&out);

        // Mic + system: two tracks, two levels, one file. The microphone is a
        // stand-in: tests open no device.
        std::env::set_var(
            "WRAT_MIC_CMD",
            "ffmpeg -loglevel quiet -re -f lavfi -i anullsrc=r=16000:cl=mono -f f32le -",
        );
        std::env::set_var(
            "WRAT_SYSTEM_CMD",
            "ffmpeg -loglevel quiet -re -f lavfi -i sine=frequency=880:sample_rate=16000 -ac 1 -ar 16000 -f f32le -",
        );
        {
            let cap = Capture::start_with(None, &path, Source::Both, None).unwrap();
            assert_eq!(cap.labels, vec!["mic", "system"]);
            assert!(live(&cap), "{:?}", cap.system_state());
            assert!(
                cap.shared.tracks[1].level() > 0.01,
                "the system graph got nothing"
            );
            let (out, _) = cap.finish().unwrap();
            let mut reader = hound::WavReader::open(&out).unwrap();
            let peak = reader
                .samples::<i16>()
                .map(|s| s.unwrap().unsigned_abs())
                .max()
                .unwrap();
            assert!(
                peak > 300,
                "system audio didn't reach the mix (peak {peak})"
            );
            let _ = std::fs::remove_file(out);
        }
        std::env::remove_var("WRAT_SYSTEM_CMD");
        std::env::remove_var("WRAT_MIC_CMD");
    }

    /// A microphone that is gone for good does not keep the system audio from
    /// coming back, and what is wrong with it is still said.
    #[cfg(unix)]
    #[test]
    fn system_audio_comes_back_without_a_microphone() {
        let dir = std::env::temp_dir().join(format!("wrat-no-mic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (mic, others) = (dir.join("you.wav"), dir.join("others.wav"));
        let clock = Apart::new([&mic, &others]).unwrap();
        let mut capture = Capture {
            streams: Vec::new(),
            children: Vec::new(),
            stop: Arc::new(AtomicBool::new(false)),
            fifo: None,
            warning: None,
            shared: Arc::new(Shared::new(None, Some(1), Some(clock))),
            rates: [RECORD_RATE; 2],
            labels: Vec::new(),
            device_name: String::new(),
            path: mic.clone(),
            finished: true,
        };
        fail(&capture.shared, Some(0), "the microphone stopped");
        fail(&capture.shared, Some(1), "system audio stopped");
        assert_eq!(capture.stopped_tracks(), [0, 1]);
        // One of them is started again.
        let tone = ["sh", "-c", "yes 0123456 | head -c 320000; sleep 5"];
        let input = SystemInput::Command(tone.map(String::from).to_vec());
        capture.restart(1, input).unwrap();
        assert_eq!(capture.stopped_tracks(), [0]);
        assert_eq!(capture.error().as_deref(), Some("the microphone stopped"));
        let written = || {
            capture.shared.apart.as_ref().unwrap().files[1]
                .lock()
                .unwrap()
                .1
        };
        assert!(
            (0..400).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                written() >= 80_000
            }),
            "only {} samples",
            written()
        );
        capture.close_apart().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resampler_keeps_time() {
        for rate in [8_000u32, 16_000, 44_100, 48_000] {
            let mut r = Resampler::new(rate);
            let mut n = 0u32;
            for i in 0..rate * 2 {
                r.push((i as f32 * 0.01).sin(), |_| n += 1);
            }
            assert!(
                n.abs_diff(RECORD_RATE * 2) <= 2,
                "{rate} Hz gave {n} samples"
            );
        }
    }
}
