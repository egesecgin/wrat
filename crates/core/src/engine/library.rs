//! The model library: every on-device model wrat can fetch, with its size,
//! what it is good at, and whether it is here; and the download that brings
//! one in, with progress, cancel and a checksum.
//!
//! Every file is pinned: its URL names a fixed Hugging Face commit, never a
//! branch, and its sha256 and size are written down here. A download goes to
//! a `.part` file next to where it belongs, is hashed as it arrives, and is
//! moved into place only when both match, so a cancelled, broken or tampered
//! download never leaves a file a model could be loaded from. Executables
//! (the Whistle runner) are made executable only after that.
//!
//! What the terminal app calls: `list(engine)` for the rows, `download(engine,
//! id)` for one (poll `Download::progress` and `finished`, `cancel` to stop),
//! `delete(engine, id)`, `disk_use()`, and `recommended(engine)`.

use super::Download;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// One file of a model, pinned.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub url: String,
    pub sha256: &'static str,
    pub bytes: u64,
    pub dest: PathBuf,
    /// A program to run (made executable once it is verified).
    pub executable: bool,
}

/// What a model is good at, in a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Fastest,
    Fast,
    Balanced,
    MostAccurate,
}

impl Speed {
    pub fn word(self) -> &'static str {
        match self {
            Speed::Fastest => "Fastest",
            Speed::Fast => "Fast",
            Speed::Balanced => "Balanced",
            Speed::MostAccurate => "Most accurate",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Here and usable. `removable`: it lives in wrat's own folder (a model
    /// in the Hugging Face cache is someone else's to delete).
    Ready { on_disk: u64, removable: bool },
    /// Not here; `download` fetches it.
    Missing,
    /// Not here; the engine's own tool fetches it the first time it runs.
    /// Not pinned: that tool decides what it downloads.
    ByTool,
}

#[derive(Clone, Debug)]
pub struct Model {
    pub engine: &'static str,
    pub id: String,
    pub label: String,
    pub speed: Speed,
    pub languages: &'static str,
    /// Download size.
    pub bytes: u64,
    /// Where it comes from: "huggingface.co".
    pub host: &'static str,
    /// In the short list shown before "All models".
    pub featured: bool,
    pub state: State,
}

impl Model {
    pub fn ready(&self) -> bool {
        matches!(self.state, State::Ready { .. })
    }

    /// "32 MB · English · Fastest".
    pub fn summary(&self) -> String {
        format!(
            "{} · {} · {}",
            size(self.bytes),
            self.languages,
            self.speed.word()
        )
    }
}

const HOST: &str = "huggingface.co";

// ── the catalog ─────────────────────────────────────────────────────────────

const WHISPER_CPP_REPO: &str = "ggerganov/whisper.cpp";
const WHISPER_CPP_REV: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

/// (id, speed, languages, featured, bytes, sha256). Sizes and hashes are the
/// files at `WHISPER_CPP_REV`, read from the Hugging Face API.
const WHISPER_CPP: [(&str, Speed, &str, bool, u64, &str); 15] = [
    (
        "tiny.en-q5_1",
        Speed::Fastest,
        "English",
        false,
        32_166_155,
        "c77c5766f1cef09b6b7d47f21b546cbddd4157886b3b5d6d4f709e91e66c7c2b",
    ),
    (
        "tiny-q5_1",
        Speed::Fastest,
        "99 languages",
        true,
        32_152_673,
        "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7",
    ),
    (
        "tiny.en",
        Speed::Fastest,
        "English",
        false,
        77_704_715,
        "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f",
    ),
    (
        "tiny",
        Speed::Fastest,
        "99 languages",
        false,
        77_691_713,
        "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
    ),
    (
        "base.en-q5_1",
        Speed::Fast,
        "English",
        false,
        59_721_011,
        "4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f",
    ),
    (
        "base.en",
        Speed::Fast,
        "English",
        false,
        147_964_211,
        "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
    ),
    (
        "base",
        Speed::Fast,
        "99 languages",
        true,
        147_951_465,
        "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    ),
    (
        "small.en-q5_1",
        Speed::Balanced,
        "English",
        false,
        190_098_681,
        "bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30",
    ),
    (
        "small.en",
        Speed::Balanced,
        "English",
        false,
        487_614_201,
        "c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d",
    ),
    (
        "small",
        Speed::Balanced,
        "99 languages",
        true,
        487_601_967,
        "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
    ),
    (
        "medium.en",
        Speed::Balanced,
        "English",
        false,
        1_533_774_781,
        "cc37e93478338ec7700281a7ac30a10128929eb8f427dda2e865faa8f6da4356",
    ),
    (
        "medium",
        Speed::Balanced,
        "99 languages",
        false,
        1_533_763_059,
        "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
    ),
    (
        "large-v3-turbo-q5_0",
        Speed::Balanced,
        "99 languages",
        true,
        574_041_195,
        "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    ),
    (
        "large-v3-turbo",
        Speed::MostAccurate,
        "99 languages",
        false,
        1_624_555_275,
        "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
    ),
    (
        "large-v3",
        Speed::MostAccurate,
        "99 languages",
        true,
        3_095_033_483,
        "64d182b440b98d5203c4f9bd541544d84c605196c4f7b845dfa11fb23594d1e2",
    ),
];

/// (repo, commit, label, speed, languages, featured, config sha256, config
/// bytes, weights file, weights sha256, weights bytes).
type MlxRow = (
    &'static str,
    &'static str,
    &'static str,
    Speed,
    &'static str,
    bool,
    &'static str,
    u64,
    &'static str,
    &'static str,
    u64,
);
const MLX: [MlxRow; 9] = [
    (
        "mlx-community/whisper-large-v3-turbo",
        "a4aaeec0636e6fef84abdcbe3544cb2bf7e9f6fb",
        "large-v3-turbo",
        Speed::Balanced,
        "99 languages",
        true,
        "b34fc29e4e11e0a25e812775dd67f4dd16fc2c8eb43d28ae25ff7d660ecb6379",
        268,
        "weights.safetensors",
        "951ed3fc1203e6a62467abb2144a96ce7eafca8fa77e3704fdb8635ff3e7f8a6",
        1_613_977_612,
    ),
    (
        "mlx-community/whisper-large-v3-mlx",
        "49e6aa286ad60c14352c404340ded53710378a11",
        "large-v3",
        Speed::MostAccurate,
        "99 languages",
        true,
        "34982ce6ae286095000f82ae9583b3431639e8b092bf60c961f203745e6500e3",
        269,
        "weights.npz",
        "05ff791ce3630fae47e7c51004e9666204d786246ec07cac6110af768099b40d",
        3_083_520_416,
    ),
    (
        "mlx-community/distil-whisper-large-v3",
        "e1c3c155644be59f8b477c0186719442f7e3fbb0",
        "distil-large-v3",
        Speed::Fast,
        "English",
        false,
        "ee36db379cd5a9aec87c890dc87199e48affac2a5d8f077e1f2b98068a95afd7",
        268,
        "weights.npz",
        "dacfaf0b80d75c8b217a77a1e1da49d935a17a7581618f4811bd1e94aa7a92d5",
        1_509_130_112,
    ),
    (
        "mlx-community/whisper-medium-mlx",
        "7fc08c4eac4c316526498f147dfdee6f6303f975",
        "medium",
        Speed::Balanced,
        "99 languages",
        false,
        "3ff0b3f17a5a3a614327ffd835a3c8f6c78f39cbd39e84dbff4b0ae267c4d2e4",
        268,
        "weights.npz",
        "10b597c2bcb1bcc38b2d3d24cd4f0885f461a7cd70e8444d6ad5a763ece549ea",
        1_524_924_912,
    ),
    (
        "mlx-community/whisper-small.en-mlx",
        "52a88bf6e98b114a210c21bb83e22d6e1505cb73",
        "small.en",
        Speed::Balanced,
        "English",
        false,
        "40028e43687458e79ba89cc16bf14184c5414a5cbc00fd511f8f78d138647afd",
        266,
        "weights.npz",
        "1bb29b030aca711a035f7a084a0eefac6251ecc2bdd356fa748858fbad082f5a",
        481_306_200,
    ),
    (
        "mlx-community/whisper-small-mlx",
        "45f3915923c7a79a5a5b5a7d909d39aeb0e5630e",
        "small",
        Speed::Balanced,
        "99 languages",
        true,
        "e8f58e638208af66d5d5d67801259dc7a12d199e971967a9f9d33a8e3635668e",
        266,
        "weights.npz",
        "55b6674c9b339702d486e2b1573839a66f8ec8f821ed2886993ef717a86b09f5",
        481_307_592,
    ),
    (
        "mlx-community/whisper-base.en-mlx",
        "aa0678c3466ed62c5c6114ec600a0e1f96820089",
        "base.en",
        Speed::Fast,
        "English",
        false,
        "b0f55e86f8092c1188306dc346742253f759aecea0da7b00ae526e566fd53b14",
        262,
        "weights.npz",
        "b6c8ee500656e04e8e57c2949a5253f0dda002ba36cd1561846574dbcf01132e",
        143_723_132,
    ),
    (
        "mlx-community/whisper-base-mlx",
        "1e3e249fb8d01c655324bd6841b1deadffd6d04c",
        "base",
        Speed::Fast,
        "99 languages",
        true,
        "737220a6d958b3ad48e78f840fa991556266983c84ea2ca40e413389c62e4c2f",
        262,
        "weights.npz",
        "2f57d5f3ef473054c638961f90716f4ee415e8108de81313eccb2c5fd62eff0b",
        143_724_204,
    ),
    (
        "mlx-community/whisper-tiny-mlx",
        "6caf9c55601caafbe6508a8b0d216bdf4783c4e8",
        "tiny",
        Speed::Fastest,
        "99 languages",
        true,
        "aaff20ce8f69beddee3fe0cc1e08f4e92f58586cb9f12ba00a6f73cbfec1cb1c",
        262,
        "weights.npz",
        "0e03a5993d6eea43b07ee2dcc772b0e4cef5bb227257dacc24bf289387d49186",
        74_418_540,
    ),
];

/// Parakeet models come through parakeet-mlx's own downloader, which takes
/// no revision, so they are listed here but not pinned. Sizes are the
/// weights as published. (repo, label, speed, languages, featured, bytes)
const PARAKEET: [(&str, &str, Speed, &str, bool, u64); 5] = [
    (
        "mlx-community/parakeet-tdt-0.6b-v3",
        "tdt-0.6b-v3",
        Speed::Balanced,
        "25 European languages",
        true,
        2_510_000_000,
    ),
    (
        "mlx-community/parakeet-tdt-0.6b-v2",
        "tdt-0.6b-v2",
        Speed::Fast,
        "English",
        true,
        2_470_000_000,
    ),
    (
        "mlx-community/parakeet-tdt_ctc-110m",
        "tdt_ctc-110m",
        Speed::Fastest,
        "English",
        true,
        459_000_000,
    ),
    (
        "mlx-community/parakeet-tdt-1.1b",
        "tdt-1.1b",
        Speed::MostAccurate,
        "Multilingual",
        false,
        4_280_000_000,
    ),
    (
        "mlx-community/parakeet-rnnt-0.6b",
        "rnnt-0.6b",
        Speed::Balanced,
        "English",
        false,
        2_470_000_000,
    ),
];

pub(super) const WHISTLE_WEIGHTS: (&str, &str, &str, u64) = (
    "https://huggingface.co/Cactus-Compute/whistle/resolve/88cb00eeb8928ddbcd410b491584f938ba030b07/whistle.cact",
    "b6e02f048568ac5d01a2042556c658061e699acbc0aa2a1439f52f3d461dffeb",
    "whistle.cact",
    16_919_407,
);
/// The runner, release 4.1.1, macOS arm64.
pub(super) const WHISTLE_RUNNER: (&str, &str, &str, u64) = (
    "https://huggingface.co/Cactus-Compute/cactus/resolve/f4ab2741203a282c6e7b89983de2b5e5b2e805a8/releases/4.1.1/macos-arm64/cactus",
    "4624dbbdf0e81ad61f4824cd708382313431a4419fd780f834d12bf8e4e723c2",
    "cactus",
    1_139_768,
);

fn pinned(repo: &str, rev: &str, path: &str) -> String {
    format!("https://{HOST}/{repo}/resolve/{rev}/{path}")
}

/// Where in-app downloaded models live (see `super::models_dir`).
pub fn root() -> PathBuf {
    super::models_dir()
}

/// The ggml file a whisper.cpp model is read from.
pub fn whisper_cpp_path(id: &str) -> PathBuf {
    root().join(format!("ggml-{id}.bin"))
}

/// The folder an MLX Whisper model is downloaded into (handed to
/// mlx_whisper as a local path).
pub fn mlx_dir(label: &str) -> PathBuf {
    root().join("mlx").join(label)
}

pub fn whistle_dir() -> PathBuf {
    root().join("whistle")
}

/// The folder where a bundled copy of Whistle lives inside a macOS `.app`
/// (`Wrat.app/Contents/Resources/whistle`), when both the runner and weights
/// are present there.
pub fn bundled_whistle_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    bundled_whistle_dir_from(&exe)
}

fn bundled_whistle_dir_from(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?.parent()?.join("Resources").join("whistle");
    let runner = dir.join(WHISTLE_RUNNER.2);
    let weights = dir.join(WHISTLE_WEIGHTS.2);
    (runner.is_file() && weights.is_file()).then_some(dir)
}

fn whistle_bundled_bytes(dir: &Path) -> u64 {
    [WHISTLE_RUNNER.2, WHISTLE_WEIGHTS.2]
        .iter()
        .filter_map(|name| std::fs::metadata(dir.join(name)).ok())
        .map(|m| m.len())
        .sum()
}

/// The files `id` is made of, when it is a model wrat downloads itself.
pub fn files(engine: &str, id: &str) -> Option<Vec<File>> {
    match engine {
        "whispercpp" => WHISPER_CPP
            .iter()
            .find(|m| m.0 == id)
            .map(|&(id, _, _, _, bytes, sha)| {
                vec![File {
                    url: pinned(WHISPER_CPP_REPO, WHISPER_CPP_REV, &format!("ggml-{id}.bin")),
                    sha256: sha,
                    bytes,
                    dest: whisper_cpp_path(id),
                    executable: false,
                }]
            }),
        "mlx" => MLX.iter().find(|m| m.0 == id).map(
            |&(repo, rev, label, _, _, _, csha, cbytes, wname, wsha, wbytes)| {
                let dir = mlx_dir(label);
                vec![
                    File {
                        url: pinned(repo, rev, "config.json"),
                        sha256: csha,
                        bytes: cbytes,
                        dest: dir.join("config.json"),
                        executable: false,
                    },
                    File {
                        url: pinned(repo, rev, wname),
                        sha256: wsha,
                        bytes: wbytes,
                        dest: dir.join(wname),
                        executable: false,
                    },
                ]
            },
        ),
        "whistle" if id == "whistle" && cfg!(all(target_os = "macos", target_arch = "aarch64")) => {
            let dir = whistle_dir();
            // The weights last: the model counts as here once they are.
            Some(vec![
                File {
                    url: WHISTLE_RUNNER.0.into(),
                    sha256: WHISTLE_RUNNER.1,
                    bytes: WHISTLE_RUNNER.3,
                    dest: dir.join(WHISTLE_RUNNER.2),
                    executable: true,
                },
                File {
                    url: WHISTLE_WEIGHTS.0.into(),
                    sha256: WHISTLE_WEIGHTS.1,
                    bytes: WHISTLE_WEIGHTS.3,
                    dest: dir.join(WHISTLE_WEIGHTS.2),
                    executable: false,
                },
            ])
        }
        _ => None,
    }
}

/// The folder a downloaded model sits in, once all of it is here (what the
/// MLX tools are handed instead of a repo name). For Whistle, falls back to a
/// bundled copy inside the app bundle when not downloaded.
pub fn local_dir(engine: &str, id: &str) -> Option<PathBuf> {
    let files = files(engine, id)?;
    if on_disk(&files).is_some() {
        return files.last()?.dest.parent().map(Path::to_path_buf);
    }
    if engine == "whistle" && id == "whistle" {
        return bundled_whistle_dir();
    }
    None
}

fn on_disk(files: &[File]) -> Option<u64> {
    let mut total = 0;
    for f in files {
        let meta = std::fs::metadata(&f.dest).ok()?;
        if !meta.is_file() {
            return None;
        }
        total += meta.len();
    }
    Some(total)
}

fn state_of(files: &[File]) -> State {
    match on_disk(files) {
        Some(on_disk) => State::Ready {
            on_disk,
            removable: true,
        },
        None => State::Missing,
    }
}

/// Every model `engine` can use on this device, in catalog order (smallest
/// first). Empty for a cloud engine.
pub fn list(engine: &str) -> Vec<Model> {
    match engine {
        "whispercpp" => WHISPER_CPP
            .iter()
            .map(|&(id, speed, languages, featured, bytes, _)| Model {
                engine: "whispercpp",
                id: id.into(),
                label: id.into(),
                speed,
                languages,
                bytes,
                host: HOST,
                featured,
                state: state_of(&files("whispercpp", id).unwrap_or_default()),
            })
            .collect(),
        "mlx" => MLX
            .iter()
            .rev()
            .map(
                |&(repo, _, label, speed, languages, featured, _, cbytes, _, _, wbytes)| {
                    let mut state = state_of(&files("mlx", repo).unwrap_or_default());
                    // Fetched before by mlx_whisper itself: usable, not ours to delete.
                    if state == State::Missing && super::hf_cached(repo) {
                        state = State::Ready {
                            on_disk: 0,
                            removable: false,
                        };
                    }
                    Model {
                        engine: "mlx",
                        id: repo.into(),
                        label: label.into(),
                        speed,
                        languages,
                        bytes: cbytes + wbytes,
                        host: HOST,
                        featured,
                        state,
                    }
                },
            )
            .collect(),
        "parakeet" => PARAKEET
            .iter()
            .map(|&(repo, label, speed, languages, featured, bytes)| Model {
                engine: "parakeet",
                id: repo.into(),
                label: label.into(),
                speed,
                languages,
                bytes,
                host: HOST,
                featured,
                state: if super::hf_cached(repo) {
                    State::Ready {
                        on_disk: 0,
                        removable: false,
                    }
                } else {
                    State::ByTool
                },
            })
            .collect(),
        "whistle" => match files("whistle", "whistle") {
            Some(f) => {
                let mut state = state_of(&f);
                if state == State::Missing {
                    if let Some(dir) = bundled_whistle_dir() {
                        state = State::Ready {
                            on_disk: whistle_bundled_bytes(&dir),
                            removable: false,
                        };
                    }
                }
                vec![Model {
                    engine: "whistle",
                    id: "whistle".into(),
                    label: "whistle".into(),
                    speed: Speed::Fastest,
                    languages: "7 languages",
                    bytes: f.iter().map(|f| f.bytes).sum(),
                    host: HOST,
                    featured: true,
                    state,
                }]
            }
            None => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The model to start with on this machine, by its chip and memory.
pub fn recommended(engine: &str) -> &'static str {
    let ram = super::total_ram_gb().unwrap_or(8);
    match engine {
        "whispercpp" if ram >= 16 => "large-v3-turbo-q5_0",
        "whispercpp" if ram >= 8 => "small",
        "whispercpp" => "base",
        "mlx" if ram >= 16 => "mlx-community/whisper-large-v3-turbo",
        "mlx" => "mlx-community/whisper-small-mlx",
        "parakeet" if ram >= 16 => "mlx-community/parakeet-tdt-0.6b-v3",
        "parakeet" => "mlx-community/parakeet-tdt_ctc-110m",
        "whistle" => "whistle",
        _ => super::default_model(engine),
    }
}

/// Start fetching `id`. Returns at once; the download runs on its own thread.
pub fn download(engine: &str, id: &str) -> Result<Arc<Download>, String> {
    let files =
        files(engine, id).ok_or_else(|| format!("{id} is not a model wrat can download"))?;
    Ok(Download::spawn(engine, id, files))
}

/// Remove a downloaded model. Only ever touches wrat's own folder.
pub fn delete(engine: &str, id: &str) -> Result<(), String> {
    let files = files(engine, id).ok_or_else(|| format!("{id} is not a model wrat downloaded"))?;
    for f in &files {
        // The Whistle runner stays only if the weights do; one goes, both go.
        match std::fs::remove_file(&f.dest) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Could not delete {}: {e}", f.dest.display())),
        }
    }
    if engine == "mlx" {
        if let Some(dir) = files.first().and_then(|f| f.dest.parent()) {
            let _ = std::fs::remove_dir(dir);
        }
    }
    Ok(())
}

/// Bytes everything in wrat's model folder takes.
pub fn disk_use() -> u64 {
    fn walk(dir: &Path) -> u64 {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        entries
            .flatten()
            .map(|e| match e.file_type() {
                Ok(t) if t.is_dir() => walk(&e.path()),
                Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
                _ => 0,
            })
            .sum()
    }
    walk(&root())
}

/// "32 MB", "1.6 GB".
pub fn size(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    let mb = bytes as f64 / MB;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else if mb >= 1.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{:.0} KB", bytes as f64 / 1000.0)
    }
}

// ── fetching, verified ──────────────────────────────────────────────────────

/// Fetch every file in turn into place, each checked against its sha256 and
/// size. On any failure or a cancel, nothing this run fetched stays behind.
pub(super) fn fetch_all(files: &[File], dl: &Download) -> Result<(), String> {
    dl.total
        .store(files.iter().map(|f| f.bytes).sum(), Ordering::Relaxed);
    let mut placed = Vec::new();
    let result = (|| {
        for f in files {
            // Already here and intact (the Whistle runner, say): keep it.
            if f.dest.is_file() && sha256_of(&f.dest).as_deref() == Some(f.sha256) {
                dl.received.fetch_add(f.bytes, Ordering::Relaxed);
                continue;
            }
            fetch_one(f, dl)?;
            placed.push(f.dest.clone());
        }
        Ok(())
    })();
    if result.is_err() {
        for p in placed {
            let _ = std::fs::remove_file(p);
        }
    }
    result
}

fn part_of(dest: &Path) -> PathBuf {
    let mut name = dest
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".part");
    dest.with_file_name(name)
}

/// The sha256 of a file, in hex.
pub fn sha256_of(path: &Path) -> Option<String> {
    use sha2::Digest;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = sha2::Sha256::new();
    std::io::copy(&mut file, &mut hasher).ok()?;
    Some(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn fetch_one(f: &File, dl: &Download) -> Result<(), String> {
    use sha2::Digest;
    let name = f
        .dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(parent) = f.dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(20))
        .timeout_read(std::time::Duration::from_secs(60))
        .build();
    let response = agent.get(&f.url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("The server answered {code} for {name}."),
        other => format!(
            "Could not reach {}: {}",
            host_of(&f.url),
            short(&other.to_string())
        ),
    })?;
    let part = part_of(&f.dest);
    let result = (|| {
        let mut out =
            std::fs::File::create(&part).map_err(|e| format!("Could not write {name}: {e}"))?;
        let mut reader = response.into_reader();
        let mut hasher = sha2::Sha256::new();
        let mut buf = vec![0u8; 1 << 16];
        let mut got = 0u64;
        loop {
            if dl.cancelled() {
                return Err(CANCELLED.to_string());
            }
            let n = std::io::Read::read(&mut reader, &mut buf).map_err(|e| {
                format!(
                    "The download of {name} broke off: {}",
                    short(&e.to_string())
                )
            })?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > f.bytes {
                return Err(format!(
                    "{name} is larger than it should be and was deleted."
                ));
            }
            hasher.update(&buf[..n]);
            std::io::Write::write_all(&mut out, &buf[..n])
                .map_err(|e| format!("Could not write {name}: {e}"))?;
            dl.received.fetch_add(n as u64, Ordering::Relaxed);
        }
        std::io::Write::flush(&mut out).map_err(|e| format!("Could not write {name}: {e}"))?;
        drop(out);
        if got != f.bytes {
            return Err(format!(
                "The download of {name} stopped early ({} of {}).",
                size(got),
                size(f.bytes)
            ));
        }
        if hex(&hasher.finalize()) != f.sha256 {
            return Err(format!(
                "{name} did not match its checksum and was deleted."
            ));
        }
        // Verified: only now may it run.
        #[cfg(unix)]
        if f.executable {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("Could not make {name} runnable: {e}"))?;
        }
        std::fs::rename(&part, &f.dest)
            .map_err(|e| format!("Could not move {name} into place: {e}"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// What a cancelled download finishes with.
pub const CANCELLED: &str = "Download cancelled.";

fn host_of(url: &str) -> &str {
    url.split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or(url)
}

fn short(why: &str) -> String {
    why.lines()
        .next()
        .unwrap_or(why)
        .chars()
        .take(120)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A stand-in server: answers each request with `body`, sending it in
    /// small pieces, slowly when `slow`, and cut short after `cut` bytes.
    fn serve(body: Vec<u8>, slow: bool, cut: Option<usize>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let body = body.clone();
                std::thread::spawn(move || {
                    let mut req = [0u8; 2048];
                    let _ = s.read(&mut req);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(head.as_bytes());
                    let send = cut.unwrap_or(body.len());
                    for chunk in body[..send].chunks(4096) {
                        if s.write_all(chunk).is_err() {
                            return;
                        }
                        if slow {
                            std::thread::sleep(std::time::Duration::from_millis(5));
                        }
                    }
                });
            }
        });
        format!("http://{addr}/model.bin")
    }

    fn sha(body: &[u8]) -> &'static str {
        use sha2::Digest;
        Box::leak(hex(&sha2::Sha256::digest(body)).into_boxed_str())
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("wrat-library-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait(dl: &Download) -> Result<(), String> {
        for _ in 0..2000 {
            if let Some(r) = dl.finished() {
                return r;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the download never finished");
    }

    fn body(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 % 251) as u8).collect()
    }

    #[test]
    fn a_download_lands_verified_and_reports_progress() {
        let data = body(200_000);
        let dir = scratch("ok");
        let f = File {
            url: serve(data.clone(), false, None),
            sha256: sha(&data),
            bytes: data.len() as u64,
            dest: dir.join("m.bin"),
            executable: true,
        };
        let dl = Download::spawn("whispercpp", "m", vec![f.clone()]);
        assert_eq!(wait(&dl), Ok(()));
        assert_eq!(std::fs::read(&f.dest).unwrap(), data);
        assert_eq!(dl.progress(), Some(1.0));
        assert!(!part_of(&f.dest).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&f.dest).unwrap().permissions().mode() & 0o111,
                0o111
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_checksum_mismatch_is_deleted_and_said_in_one_line() {
        let data = body(50_000);
        let dir = scratch("bad");
        let wrong = sha(b"something else");
        let f = File {
            url: serve(data.clone(), false, None),
            sha256: wrong,
            bytes: data.len() as u64,
            dest: dir.join("cactus"),
            executable: true,
        };
        let dl = Download::spawn("whistle", "whistle", vec![f.clone()]);
        let err = wait(&dl).unwrap_err();
        assert!(err.contains("checksum") && !err.contains('\n'), "{err}");
        assert!(!f.dest.exists() && !part_of(&f.dest).exists());
        // Nothing selectable is left: the model reads as missing.
        assert_eq!(state_of(&[f]), State::Missing);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_short_download_is_deleted() {
        let data = body(80_000);
        let dir = scratch("short");
        let f = File {
            url: serve(data.clone(), false, Some(30_000)),
            sha256: sha(&data),
            bytes: data.len() as u64,
            dest: dir.join("m.bin"),
            executable: false,
        };
        let dl = Download::spawn("whispercpp", "m", vec![f.clone()]);
        assert!(wait(&dl).is_err());
        assert!(!f.dest.exists() && !part_of(&f.dest).exists());
    }

    #[test]
    fn cancel_midway_leaves_nothing_selectable() {
        let data = body(2_000_000);
        let dir = scratch("cancel");
        let first = body(10_000);
        let files = vec![
            File {
                url: serve(first.clone(), false, None),
                sha256: sha(&first),
                bytes: first.len() as u64,
                dest: dir.join("config.json"),
                executable: false,
            },
            File {
                url: serve(data.clone(), true, None),
                sha256: sha(&data),
                bytes: data.len() as u64,
                dest: dir.join("weights.npz"),
                executable: false,
            },
        ];
        let dl = Download::spawn("mlx", "m", files.clone());
        while dl.progress().unwrap_or(0.0) < 0.05 {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        dl.cancel();
        assert_eq!(wait(&dl), Err(CANCELLED.to_string()));
        assert_eq!(state_of(&files), State::Missing);
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(left.is_empty(), "left behind: {left:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn every_download_is_pinned_to_a_commit_with_a_checksum() {
        for engine in super::super::ENGINES {
            for m in list(engine) {
                let Some(files) = files(engine, &m.id) else {
                    assert_eq!(engine, "parakeet", "{engine} {} has no pinned files", m.id);
                    continue;
                };
                assert_eq!(files.iter().map(|f| f.bytes).sum::<u64>(), m.bytes);
                for f in files {
                    assert!(f.url.starts_with("https://huggingface.co/"), "{}", f.url);
                    assert!(
                        !f.url.contains("/resolve/main/"),
                        "{} follows a branch",
                        f.url
                    );
                    let rev = f
                        .url
                        .split("/resolve/")
                        .nth(1)
                        .unwrap()
                        .split('/')
                        .next()
                        .unwrap();
                    assert!(
                        rev.len() == 40 && rev.chars().all(|c| c.is_ascii_hexdigit()),
                        "{}",
                        f.url
                    );
                    assert!(
                        f.sha256.len() == 64 && f.sha256.chars().all(|c| c.is_ascii_hexdigit())
                    );
                }
            }
        }
    }

    #[test]
    fn sizes_read_plainly() {
        assert_eq!(size(32_166_155), "32 MB");
        assert_eq!(size(1_624_555_275), "1.6 GB");
        assert!(list("whispercpp")
            .iter()
            .any(|m| m.id == recommended("whispercpp")));
    }

    #[test]
    fn bundled_whistle_resolves_relative_to_app_bundle_exe() {
        let root = scratch("whistle-bundle");
        let exe = root.join("Wrat.app/Contents/MacOS/wrat-app");
        let res = root.join("Wrat.app/Contents/Resources/whistle");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&res).unwrap();

        // Missing both files -> None.
        assert_eq!(bundled_whistle_dir_from(&exe), None);

        // Only one file present -> still None.
        std::fs::write(res.join(WHISTLE_RUNNER.2), b"runner").unwrap();
        assert_eq!(bundled_whistle_dir_from(&exe), None);

        // Both files present -> resolves to Resources/whistle and counts bytes.
        std::fs::write(res.join(WHISTLE_WEIGHTS.2), b"weights-data").unwrap();
        assert_eq!(bundled_whistle_dir_from(&exe), Some(res.clone()));
        assert_eq!(whistle_bundled_bytes(&res), 6 + 12);

        let _ = std::fs::remove_dir_all(root);
    }
}
