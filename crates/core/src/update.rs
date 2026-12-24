//! Updates: is there a newer wrat, and putting it in place.
//!
//! Each repository's GitHub release carries a small `latest.json` next to its
//! files. GitHub serves the newest release's copy at a fixed address, so the
//! check is one unauthenticated GET:
//!
//! ```text
//! https://github.com/egesecgin/<repo>/releases/latest/download/latest.json
//! {
//!   "version": "0.3.0",
//!   "notes": "What changed, in plain lines.",
//!   "date": "2026-12-01",
//!   "page": "https://github.com/egesecgin/wrat-app/releases/tag/v0.3.0",
//!   "minimum_os": { "macos": "12.0" },
//!   "platforms": {
//!     "macos-aarch64": { "url": "https://github.com/…/Wrat-macos.zip", "sha256": "…", "size": 123 }
//!   }
//! }
//! ```
//!
//! A 404 (nothing released yet, or a private repository) means "no update".
//! No answer or a bad one means "could not check": the day does not count as
//! checked, and a newer version found earlier is still known.
//!
//! What is downloaded must match the feed's sha256 before anything else
//! happens to it. The Mac app goes further: the new bundle must carry a valid
//! signature from the same team as the running one, or it is not installed
//! (the release page is offered instead). It is then swapped in with one
//! atomic rename, and swapped back if anything about the result is off.
//!
//! Addresses: only HTTPS, only GitHub (`github.com` and its download hosts),
//! only this project's own release files. Debug builds take
//! `WRAT_UPDATE_ORIGIN=http://127.0.0.1:<port>` instead, for tests against a
//! local server; release builds ignore it.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The GitHub account both repositories live under.
pub const OWNER: &str = "egesecgin";

/// The feed is small; anything bigger is not one.
const FEED_LIMIT: usize = 256 * 1024;
/// No release file of ours comes near this.
const DOWNLOAD_LIMIT: u64 = 1 << 30;
/// Release notes beyond this are cut.
const NOTES_LIMIT: usize = 8000;
/// How often a check is due.
pub const DAILY: Duration = Duration::from_secs(24 * 60 * 60);
/// How long after a check that failed the next one is due.
pub const RETRY: Duration = Duration::from_secs(60 * 60);

/// Which wrat: each has its own repository, releases and feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Product {
    /// The Mac app, `Wrat.app`.
    App,
    /// The terminal tool, `wrat`.
    Terminal,
}

impl Product {
    pub fn repo(self) -> &'static str {
        match self {
            Product::App => "wrat-app",
            Product::Terminal => "wrat",
        }
    }

    /// The repository's page.
    pub fn repo_url(self) -> String {
        format!("https://github.com/{OWNER}/{}", self.repo())
    }

    /// Where a person downloads it by hand.
    pub fn releases_page(self) -> String {
        format!("{}/releases/latest", self.repo_url())
    }

    fn feed_url(self, rules: &Rules) -> String {
        format!(
            "{}/{OWNER}/{}/releases/latest/download/latest.json",
            rules.origin,
            self.repo()
        )
    }

    /// Every release file of this product's starts with this.
    fn assets_prefix(self, rules: &Rules) -> String {
        format!(
            "{}/{OWNER}/{}/releases/download/",
            rules.origin,
            self.repo()
        )
    }
}

// ── versions ────────────────────────────────────────────────────────────────

/// A semantic version: 1.2.3, 1.2.3-beta.2, with or without a leading v.
/// Build metadata (+…) is read and ignored, as semver says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre: Vec<Ident>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Ident {
    // Numeric identifiers sort before alphanumeric ones.
    Num(u64),
    Text(String),
}

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim();
        let s = s.strip_prefix('v').unwrap_or(s);
        if s.is_empty() || s.len() > 64 {
            return None;
        }
        let s = match s.split_once('+') {
            Some((v, build)) if !build.is_empty() && build.split('.').all(ident_ok) => v,
            Some(_) => return None,
            None => s,
        };
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let nums: Vec<&str> = core.split('.').collect();
        if nums.len() != 3 {
            return None;
        }
        let num = |n: &str| -> Option<u64> {
            if n.is_empty()
                || !n.bytes().all(|b| b.is_ascii_digit())
                || (n.len() > 1 && n.starts_with('0'))
            {
                return None;
            }
            n.parse().ok()
        };
        let mut v = Version {
            major: num(nums[0])?,
            minor: num(nums[1])?,
            patch: num(nums[2])?,
            pre: Vec::new(),
        };
        if let Some(pre) = pre {
            for part in pre.split('.') {
                if !ident_ok(part) {
                    return None;
                }
                v.pre.push(if part.bytes().all(|b| b.is_ascii_digit()) {
                    if part.len() > 1 && part.starts_with('0') {
                        return None;
                    }
                    Ident::Num(part.parse().ok()?)
                } else {
                    Ident::Text(part.to_string())
                });
            }
        }
        Some(v)
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

fn ident_ok(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| {
                // A release outranks its own pre-releases.
                match (self.pre.is_empty(), other.pre.is_empty()) {
                    (true, true) => std::cmp::Ordering::Equal,
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    (false, false) => self.pre.cmp(&other.pre),
                }
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        for (i, p) in self.pre.iter().enumerate() {
            f.write_str(if i == 0 { "-" } else { "." })?;
            match p {
                Ident::Num(n) => write!(f, "{n}")?,
                Ident::Text(t) => f.write_str(t)?,
            }
        }
        Ok(())
    }
}

/// `candidate` is newer than `current`. Anything that doesn't parse is not.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (Version::parse(candidate), Version::parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// "macos-aarch64", "linux-x86_64": the feed's key for this machine.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

// ── addresses ───────────────────────────────────────────────────────────────

/// Where the feed and the files may come from.
#[derive(Clone, Debug)]
struct Rules {
    /// "https://github.com", or a local test server's origin.
    origin: String,
    /// A local test server: everything must stay on it.
    test: bool,
}

impl Rules {
    fn real() -> Rules {
        Rules {
            origin: "https://github.com".into(),
            test: false,
        }
    }

    /// The real rules, or in a debug build a local test server if one is
    /// named. Only loopback addresses are accepted there.
    fn current() -> Rules {
        if cfg!(debug_assertions) {
            if let Ok(origin) = std::env::var("WRAT_UPDATE_ORIGIN") {
                let origin = origin.trim_end_matches('/').to_string();
                let loopback = ["http://127.0.0.1:", "http://localhost:"].iter().any(|p| {
                    origin.strip_prefix(p).is_some_and(|port| {
                        !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
                    })
                });
                if loopback {
                    return Rules { origin, test: true };
                }
            }
        }
        Rules::real()
    }

    /// A request may go here (the first one, or a redirect).
    fn allows(&self, url: &str) -> bool {
        if !clean_url(url) {
            return false;
        }
        if self.test {
            return url.starts_with(&format!("{}/", self.origin));
        }
        match https_host(url) {
            Some(host) => {
                host == "github.com"
                    || host == "objects.githubusercontent.com"
                    || host == "release-assets.githubusercontent.com"
                    || host.ends_with(".githubusercontent.com")
            }
            None => false,
        }
    }
}

/// No spaces, control characters, backslashes or user names: nothing a
/// parser could read two ways.
fn clean_url(url: &str) -> bool {
    url.len() <= 4096 && url.bytes().all(|b| b.is_ascii_graphic()) && !url.contains('\\')
}

/// The host of an https:// address, lowercased; None for anything else
/// (another scheme, a user name, a port other than 443).
fn https_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = match authority.rsplit_once(':') {
        Some((h, "443")) => h,
        Some(_) => return None,
        None => authority,
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// A redirect's target, made absolute.
fn join(base: &str, location: &str) -> String {
    if location.starts_with('/') && !location.starts_with("//") {
        let scheme_end = base.find("://").map(|i| i + 3).unwrap_or(0);
        let origin_end = base[scheme_end..]
            .find('/')
            .map(|i| scheme_end + i)
            .unwrap_or(base.len());
        format!("{}{location}", &base[..origin_end])
    } else {
        location.to_string()
    }
}

#[derive(Debug)]
enum Fetch {
    /// 404: nothing there, or nothing we may see.
    Missing,
    /// No answer, or one that isn't usable.
    Failed(String),
}

/// GET, following redirects by hand so each hop is checked against `rules`.
fn get(url: &str, rules: &Rules, read_timeout: Duration) -> Result<ureq::Response, Fetch> {
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(read_timeout)
        .user_agent(&format!("wrat-updater/{}", env!("CARGO_PKG_VERSION")))
        .build();
    let mut url = url.to_string();
    for _ in 0..6 {
        if !rules.allows(&url) {
            return Err(Fetch::Failed(format!(
                "refused to fetch from {}",
                https_host(&url).unwrap_or_else(|| "an unexpected address".into())
            )));
        }
        let resp = match agent.get(&url).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(404 | 410, _)) => return Err(Fetch::Missing),
            Err(ureq::Error::Status(code, _)) => {
                return Err(Fetch::Failed(format!("GitHub answered {code}")))
            }
            Err(e) => return Err(Fetch::Failed(e.kind().to_string())),
        };
        if (300..400).contains(&resp.status()) {
            let Some(location) = resp.header("location") else {
                return Err(Fetch::Failed("a redirect with nowhere to go".into()));
            };
            url = join(&url, location);
            continue;
        }
        return Ok(resp);
    }
    Err(Fetch::Failed("too many redirects".into()))
}

// ── the feed ────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct RawFeed {
    version: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    page: String,
    #[serde(default)]
    minimum_os: HashMap<String, String>,
    platforms: HashMap<String, RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    url: String,
    sha256: String,
    #[serde(default)]
    size: u64,
}

/// A newer version, for this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub product: Product,
    pub version: String,
    /// Plain text, cut to a sane length, control characters removed.
    pub notes: String,
    pub date: String,
    /// The release's page on GitHub.
    pub page: String,
    /// The file for this machine and its checksum (lowercase hex).
    pub url: String,
    pub sha256: String,
    /// Bytes, when the feed says (0 if not).
    pub size: u64,
    /// This machine's system is older than the release needs: the version
    /// it needs, e.g. "13.0". Then it can only be looked at.
    pub needs_os: Option<String>,
}

/// Read a feed. Anything off about it (too big, not JSON, a version that is
/// not one, a file outside this project's releases, a checksum that is not
/// one) makes it no feed at all.
fn parse_feed(
    body: &[u8],
    product: Product,
    platform: &str,
    os_version: Option<&str>,
    rules: &Rules,
) -> Result<Release, String> {
    if body.len() > FEED_LIMIT {
        return Err("the update feed is too big".into());
    }
    let raw: RawFeed =
        serde_json::from_slice(body).map_err(|e| format!("the update feed does not read: {e}"))?;
    let version = Version::parse(&raw.version)
        .ok_or("the update feed's version is not a version")?
        .to_string();
    let asset = raw
        .platforms
        .get(platform)
        .ok_or_else(|| format!("this release has nothing for {platform}"))?;
    let prefix = product.assets_prefix(rules);
    let file = asset
        .url
        .strip_prefix(&prefix)
        .ok_or("the update feed points outside this project's releases")?;
    // <tag>/<file name>, nothing more: no "..", no query, no fragment.
    let mut parts = file.split('/');
    let (tag, name) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let plain = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
    };
    if parts.next().is_some() || !plain(tag) || !plain(name) || !clean_url(&asset.url) {
        return Err("the update feed's download address is not a release file".into());
    }
    let sha256 = asset.sha256.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("the update feed's checksum is not a sha256".into());
    }
    if asset.size > DOWNLOAD_LIMIT {
        return Err("the update is implausibly big".into());
    }
    let page_ok = raw.page.starts_with(&format!("{}/", product.repo_url())) && clean_url(&raw.page);
    let page = if page_ok {
        raw.page
    } else {
        product.releases_page()
    };
    let os = platform.split('-').next().unwrap_or("");
    let needs = raw.minimum_os.get(os).filter(|v| {
        !v.is_empty() && v.len() <= 16 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    });
    let needs_os = match (needs, os_version) {
        (Some(need), Some(have)) if os_older(have, need) => Some(need.clone()),
        _ => None,
    };
    Ok(Release {
        product,
        version,
        notes: clean_notes(&raw.notes),
        date: raw
            .date
            .chars()
            .filter(|c| !c.is_control())
            .take(32)
            .collect(),
        page,
        url: asset.url.clone(),
        sha256,
        size: asset.size,
        needs_os,
    })
}

/// Text fit to show: no control characters but line breaks, no more than
/// `NOTES_LIMIT` characters.
fn clean_notes(notes: &str) -> String {
    let mut out: String = notes
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .take(NOTES_LIMIT)
        .collect();
    out.truncate(out.trim_end().len());
    out
}

/// "12.6" is older than "13.0". Missing parts count as 0.
fn os_older(have: &str, need: &str) -> bool {
    let parts = |s: &str| -> Vec<u64> { s.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    let (mut a, mut b) = (parts(have), parts(need));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a < b
}

/// This system's version ("15.1"), where it matters (macOS).
pub fn os_version() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.osproductversion"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// What a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    UpToDate,
    Newer(Release),
}

/// A check that got no usable answer: offline, a server error, a broken feed.
/// Whether there is a newer version is not known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unchecked {
    /// One short line, without "could not check" in it.
    pub why: String,
    /// A newer version that an earlier check found.
    pub known: Option<String>,
}

impl std::fmt::Display for Unchecked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Could not check: {}", self.why)
    }
}

/// Ask GitHub whether there is a newer `product` than `current`. Nothing
/// released and a private repository are both `UpToDate`. After an
/// `Unchecked` the next check is due in an hour, and what the last good one
/// found is kept.
pub fn check(product: Product, current: &str) -> Result<Found, Unchecked> {
    check_at(product, current, &Rules::current(), stamp_path(product))
}

fn check_at(
    product: Product,
    current: &str,
    rules: &Rules,
    stamp_at: Option<PathBuf>,
) -> Result<Found, Unchecked> {
    let found = look(product, current, rules);
    let before = stamp_at.as_deref().and_then(stamp_in).unwrap_or_default();
    let stamp = match &found {
        Ok(found) => Stamp {
            checked: now(),
            failed: 0,
            latest: match found {
                Found::Newer(r) => Some(r.version.clone()),
                Found::UpToDate => None,
            },
        },
        Err(_) => Stamp {
            failed: now(),
            ..before
        },
    };
    if let Some(path) = &stamp_at {
        write_stamp(path, &stamp);
    }
    found.map_err(|why| Unchecked {
        why,
        known: stamp.latest.filter(|v| is_newer(v, current)),
    })
}

fn look(product: Product, current: &str, rules: &Rules) -> Result<Found, String> {
    let resp = match get(&product.feed_url(rules), rules, Duration::from_secs(20)) {
        Ok(resp) => resp,
        Err(Fetch::Missing) => return Ok(Found::UpToDate),
        Err(Fetch::Failed(why)) => return Err(why),
    };
    let mut body = Vec::new();
    resp.into_reader()
        .take(FEED_LIMIT as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    let release = parse_feed(&body, product, &platform(), os_version().as_deref(), rules)?;
    Ok(if is_newer(&release.version, current) {
        Found::Newer(release)
    } else {
        Found::UpToDate
    })
}

// ── the daily stamp ─────────────────────────────────────────────────────────

/// When the last good check ran and what it found newer, if anything.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    /// Seconds since the epoch.
    pub checked: u64,
    /// When a check failed since then, 0 if none did.
    #[serde(default)]
    pub failed: u64,
    pub latest: Option<String>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn cache_dir() -> Option<PathBuf> {
    crate::folders::cache_dir().map(|d| d.join("wrat"))
}

fn stamp_path(product: Product) -> Option<PathBuf> {
    cache_dir().map(|d| d.join(format!("update-{}.json", product.repo())))
}

pub fn read_stamp(product: Product) -> Option<Stamp> {
    stamp_in(&stamp_path(product)?)
}

fn stamp_in(path: &Path) -> Option<Stamp> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn write_stamp(path: &Path, stamp: &Stamp) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(body) = serde_json::to_vec(stamp) {
        let tmp = path.with_extension("json.part");
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

/// A day or more since the last good check (or never checked), and an hour or
/// more since one that failed.
pub fn due(stamp: Option<&Stamp>, at: u64) -> bool {
    let past = |then: u64, gap: Duration| then > at || at - then >= gap.as_secs();
    stamp.is_none_or(|s| past(s.checked, DAILY) && (s.failed == 0 || past(s.failed, RETRY)))
}

/// The newer version the last check found, if it is still newer than
/// `current`. Reads one small file; no network.
pub fn known_newer(product: Product, current: &str) -> Option<String> {
    read_stamp(product)?.latest.filter(|v| is_newer(v, current))
}

/// `WRAT_NO_UPDATE_CHECK` is set (to anything but "0" or empty).
pub fn disabled_by_env() -> bool {
    std::env::var("WRAT_NO_UPDATE_CHECK").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// Check in the background if one is `due`.
/// Returns at once; the result lands in the stamp.
pub fn refresh_if_due(product: Product, current: &str) {
    if !due(read_stamp(product).as_ref(), now()) {
        return;
    }
    let current = current.to_string();
    std::thread::spawn(move || {
        let _ = check(product, &current);
    });
}

// ── downloading ─────────────────────────────────────────────────────────────

/// Fetch the release's file into the cache and check its sha256. The path
/// returned is to a file that matched. `progress(done, total)` is called as
/// bytes arrive (total 0 when unknown).
pub fn download(release: &Release, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, String> {
    let dir = cache_dir()
        .ok_or("no cache folder to download into")?
        .join("updates");
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
    let name = release.url.rsplit('/').next().unwrap_or("update");
    let dest = dir.join(format!("{}-{name}", release.version));
    // Downloaded before and still intact: no need to fetch it again.
    if dest.is_file() && sha256_file(&dest).ok().as_deref() == Some(release.sha256.as_str()) {
        let size = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
        progress(size, size);
        return Ok(dest);
    }
    // Whatever else is there is an older update's leftovers.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let rules = Rules::current();
    // The feed was read under the same rules, but check again: the release
    // could have been built by hand.
    if !release
        .url
        .starts_with(&release.product.assets_prefix(&rules))
    {
        return Err("the download address is not one of this project's releases".into());
    }
    let resp = get(&release.url, &rules, Duration::from_secs(60)).map_err(|e| match e {
        Fetch::Missing => "the update's file is missing from the release".to_string(),
        Fetch::Failed(why) => format!("download failed: {why}"),
    })?;
    let total = resp
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(release.size);
    if release.size > 0 && total != release.size {
        return Err("the download is not the size the release says".into());
    }
    let limit = if release.size > 0 {
        release.size
    } else {
        DOWNLOAD_LIMIT
    };
    save_verified(
        resp.into_reader(),
        &dest,
        &release.sha256,
        limit,
        total,
        progress,
    )?;
    Ok(dest)
}

/// Copy `from` into `dest` (through a .part file), hashing on the way, and
/// keep it only if the sha256 matches. More than `limit` bytes is refused.
fn save_verified(
    mut from: impl Read,
    dest: &Path,
    sha256: &str,
    limit: u64,
    total: u64,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    let part = dest.with_extension("part");
    let mut out = std::fs::File::create(&part)
        .map_err(|e| format!("could not write {}: {e}", part.display()))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    let result = (|| {
        loop {
            let n = from
                .read(&mut buf)
                .map_err(|e| format!("download failed: {e}"))?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > limit {
                return Err("the download is bigger than the release says".to_string());
            }
            hash.update(&buf[..n]);
            out.write_all(&buf[..n])
                .map_err(|e| format!("could not write the download: {e}"))?;
            progress(done, total);
        }
        out.sync_all().map_err(|e| e.to_string())?;
        let got = hex(&hash.finalize_reset());
        if !got.eq_ignore_ascii_case(sha256) {
            return Err("the download does not match its checksum".to_string());
        }
        Ok(())
    })();
    drop(out);
    match result {
        Ok(()) => std::fs::rename(&part, dest).map_err(|e| e.to_string()),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    std::io::copy(&mut f, &mut hash).map_err(|e| e.to_string())?;
    Ok(hex(&hash.finalize()))
}

// ── putting it in place ─────────────────────────────────────────────────────

/// A folder next to `target`, on the same volume, for unpacking into.
fn staging_beside(target: &Path) -> Result<PathBuf, String> {
    let parent = target.parent().ok_or("nowhere to unpack the update")?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let dir = parent.join(format!(".wrat-update-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&dir).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            format!("no permission to write in {}", parent.display())
        }
        _ => format!("could not unpack next to {}: {e}", target.display()),
    })?;
    Ok(dir)
}

/// Removes the staging folder however the update ends.
struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Exchange two paths. On APFS one atomic call; elsewhere two renames, the
/// second undone if it fails.
fn exchange(a: &Path, b: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let (ca, cb) = (
            CString::new(a.as_os_str().as_bytes()).map_err(|e| e.to_string())?,
            CString::new(b.as_os_str().as_bytes()).map_err(|e| e.to_string())?,
        );
        // SAFETY: two valid NUL-terminated paths; the call only reads them.
        if unsafe { libc::renamex_np(ca.as_ptr(), cb.as_ptr(), libc::RENAME_SWAP) } == 0 {
            return Ok(());
        }
    }
    exchange_by_renames(a, b)
}

/// `exchange` where the file system has no atomic swap.
fn exchange_by_renames(a: &Path, b: &Path) -> Result<(), String> {
    let aside = b.with_file_name(format!(
        ".{}.wrat-swap",
        b.file_name().and_then(|n| n.to_str()).unwrap_or("old")
    ));
    std::fs::rename(b, &aside).map_err(|e| format!("could not move the old version aside: {e}"))?;
    if let Err(e) = std::fs::rename(a, b) {
        let _ = std::fs::rename(&aside, b);
        return Err(format!("could not move the new version in: {e}"));
    }
    std::fs::rename(&aside, a).map_err(|e| format!("could not keep the old version: {e}"))
}

/// Put `new` where `target` is, run `check` on the result, and put the old
/// one back if `check` fails. On success the old version ends up at `new`'s
/// path (the caller removes it).
pub fn swap_in(
    new: &Path,
    target: &Path,
    check: impl Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    if std::fs::symlink_metadata(new).is_err() {
        return Err("the new version is missing".into());
    }
    if std::fs::symlink_metadata(target).is_err() {
        return Err(format!("{} is missing", target.display()));
    }
    exchange(new, target)?;
    if let Err(why) = check(target) {
        // Back as it was, or say plainly that it is not.
        return match exchange(new, target) {
            Ok(()) => Err(why),
            Err(e) => Err(format!(
                "{why}; putting the old version back failed too: {e}"
            )),
        };
    }
    Ok(())
}

/// How the terminal tool got onto this machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installed {
    Homebrew,
    Cargo,
    /// Windows.
    Scoop,
    /// The installer script, a release archive, or a copy by hand: it can
    /// replace itself.
    Direct,
}

impl Installed {
    /// What to run instead, for a package manager's install.
    pub fn upgrade_command(self) -> Option<String> {
        match self {
            Installed::Homebrew => Some("brew upgrade wrat".into()),
            Installed::Scoop => Some("scoop update wrat".into()),
            Installed::Cargo => Some(format!(
                "cargo install --locked --force --git https://github.com/{OWNER}/wrat wrat"
            )),
            Installed::Direct => None,
        }
    }
}

/// Who installed the executable at `exe` (its real path). `cargo_home` is
/// `$CARGO_HOME`, if set.
pub fn installed_by(exe: &Path, cargo_home: Option<&Path>, home: Option<&Path>) -> Installed {
    let s = exe.to_string_lossy();
    if s.contains("/Cellar/")
        || s.contains("/Caskroom/")
        || s.contains("/.linuxbrew/")
        || s.starts_with("/home/linuxbrew/")
    {
        return Installed::Homebrew;
    }
    if s.contains(r"\scoop\apps\") {
        return Installed::Scoop;
    }
    let cargo_bins: Vec<PathBuf> = cargo_home
        .map(|c| c.join("bin"))
        .into_iter()
        .chain(home.map(|h| h.join(".cargo/bin")))
        .collect();
    if exe
        .parent()
        .is_some_and(|dir| cargo_bins.iter().any(|b| b == dir))
    {
        return Installed::Cargo;
    }
    Installed::Direct
}

/// `installed_by` for the running executable.
pub fn this_install() -> (PathBuf, Installed) {
    let exe = std::env::current_exe()
        .ok()
        .map(|e| crate::folders::plain(e.canonicalize().unwrap_or(e)))
        .unwrap_or_default();
    let cargo_home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let by = installed_by(&exe, cargo_home.as_deref(), dirs::home_dir().as_deref());
    (exe, by)
}

/// The program's file name, in a release archive too.
const BINARY: &str = if cfg!(windows) { "wrat.exe" } else { "wrat" };

/// The `tar` that unpacks a release. Windows has carried one since 2018 that
/// reads zip files as well; it is asked for by its full path, because the one
/// Git puts on the PATH does not, and takes `C:` for the name of a server.
fn tar() -> Command {
    if !cfg!(windows) {
        return Command::new("tar");
    }
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut cmd = Command::new(Path::new(&root).join("System32").join("tar.exe"));
    crate::child::quiet(&mut cmd);
    cmd
}

/// Put `new` in the place of `exe`, which may be running. One rename; Windows
/// does not let a running program be replaced or deleted, only renamed, so
/// there the old one steps aside first (and comes back if that was no use).
/// `sweep_replaced` deletes it later.
fn replace_binary(new: &Path, exe: &Path) -> std::io::Result<()> {
    if !cfg!(windows) {
        return std::fs::rename(new, exe);
    }
    let mut aside = exe.as_os_str().to_owned();
    aside.push(format!(".{}{REPLACED}", now()));
    std::fs::rename(exe, &aside)?;
    std::fs::rename(new, exe).inspect_err(|_| {
        let _ = std::fs::rename(&aside, exe);
    })?;
    // Works when nothing was running from it.
    let _ = std::fs::remove_file(&aside);
    Ok(())
}

/// What a replaced program's name ends in on Windows, after a number.
const REPLACED: &str = ".replaced";

/// Delete the old programs an update left beside this one, once nothing runs
/// from them any more. Only Windows leaves any.
pub fn sweep_replaced() {
    if !cfg!(windows) {
        return;
    }
    if let Some(exe) = crate::folders::own_exe() {
        sweep_replaced_beside(&exe);
    }
}

fn sweep_replaced_beside(exe: &Path) {
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name().and_then(|n| n.to_str())) else {
        return;
    };
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = e.file_name();
        let old = file.to_str().is_some_and(|f| {
            f.strip_prefix(name)
                .and_then(|r| r.strip_prefix('.'))
                .and_then(|r| r.strip_suffix(REPLACED))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Replace the executable at `exe` with the `wrat` in `archive` (a verified
/// .tar.gz, or .zip on Windows). The new file gets the old one's permissions
/// and takes its place by renaming, so a failure leaves the old one untouched.
pub fn install_binary(archive: &Path, exe: &Path) -> Result<(), String> {
    let stage = staging_beside(exe)?;
    let _cleanup = Cleanup(stage.clone());
    // Only the one member, whatever else the archive holds.
    let status = tar()
        .arg(if cfg!(windows) { "-xf" } else { "-xzf" })
        .arg(archive)
        .arg("-C")
        .arg(&stage)
        .arg(BINARY)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("could not run tar: {e}"))?;
    let new = stage.join(BINARY);
    if !status.success() {
        return Err("the update's archive does not hold wrat".into());
    }
    let meta = std::fs::symlink_metadata(&new)
        .map_err(|_| "the update's archive does not hold wrat".to_string())?;
    if !meta.file_type().is_file() || meta.len() == 0 {
        return Err("the update's wrat is not a program".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The old file's permissions, and never less than owner read + run.
        let mode = (std::fs::metadata(exe)
            .map(|m| m.permissions().mode())
            .unwrap_or(0o755)
            & 0o777)
            | 0o500;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(mode))
            .map_err(|e| e.to_string())?;
    }
    replace_binary(&new, exe).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            format!("no permission to replace {}", exe.display())
        }
        _ => format!("could not replace {}: {e}", exe.display()),
    })
}

/// Open a release or project page in the browser. Only GitHub pages of
/// this project's are opened.
pub fn open_page(url: &str) {
    let ours = url.starts_with(&format!("https://github.com/{OWNER}/")) && clean_url(url);
    if !ours {
        return;
    }
    let mut cmd = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/open")
    } else if cfg!(windows) {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        Command::new("xdg-open")
    };
    let _ = cmd
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

// ── the Mac app ─────────────────────────────────────────────────────────────

/// Who signed a bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signer {
    /// The bundle identifier sealed into the signature.
    pub identifier: String,
    /// The Apple team; None for an ad-hoc signature.
    pub team: Option<String>,
}

/// Read `codesign -dv` output.
fn parse_signer(out: &str) -> Option<Signer> {
    let field = |name: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(name).map(|v| v.trim().to_string()))
    };
    let identifier = field("Identifier=")?;
    let adhoc = field("Signature=").is_some_and(|s| s == "adhoc");
    let team = field("TeamIdentifier=").filter(|t| {
        !adhoc && t != "not set" && !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric())
    });
    Some(Signer { identifier, team })
}

/// Who signed `bundle`, if it is validly signed at all.
pub fn signer(bundle: &Path) -> Result<Signer, String> {
    let verified = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("could not run codesign: {e}"))?;
    if !verified.success() {
        return Err("its signature is not valid".into());
    }
    let out = Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=2"])
        .arg(bundle)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run codesign: {e}"))?;
    // codesign writes this on stderr.
    let text = String::from_utf8_lossy(&out.stderr);
    parse_signer(&text).ok_or_else(|| "its signature could not be read".into())
}

/// `CFBundleShortVersionString` from an XML Info.plist.
fn plist_version(plist: &str) -> Option<String> {
    let after = &plist[plist.find("<key>CFBundleShortVersionString</key>")?
        + "<key>CFBundleShortVersionString</key>".len()..];
    let after = after.trim_start();
    let rest = after.strip_prefix("<string>")?;
    Some(rest[..rest.find("</string>")?].trim().to_string())
}

/// The version an app bundle says it is.
pub fn bundle_version(bundle: &Path) -> Option<String> {
    plist_version(&std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?)
}

/// Why the app at `bundle` cannot replace itself, if it can't: then the
/// most it can do is say there is an update and open the release page.
pub fn app_blocker(bundle: Option<&Path>) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return Some("Updates itself on macOS only".into());
    }
    let Some(bundle) = bundle else {
        return Some("Not running as an app".into());
    };
    match signer(bundle) {
        Ok(Signer { team: Some(_), .. }) => {}
        Ok(_) => return Some("This copy is not signed by a developer".into()),
        Err(_) => return Some("This copy's signature is not valid".into()),
    }
    if !writable(bundle.parent().unwrap_or(Path::new("/"))) {
        return Some(format!(
            "No permission to write in {}",
            bundle.parent().unwrap_or(Path::new("/")).display()
        ));
    }
    None
}

fn writable(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: a valid NUL-terminated path; access only reads it.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        false
    }
}

/// Install the app in `archive` (a verified .zip holding one .app) over
/// `target`, the running app's bundle.
///
/// The new bundle must be validly signed, by the same team, under the same
/// identifier as `target`, and say it is `version`. It is then exchanged
/// with `target` in one step and checked again in place; if that fails the
/// old bundle goes back. Nothing in the download is run.
pub fn install_app(archive: &Path, target: &Path, version: &str) -> Result<(), String> {
    let running = signer(target).map_err(|e| format!("this copy cannot update itself: {e}"))?;
    let Some(team) = running.team.clone() else {
        return Err(
            "this copy is not signed by a developer, so it cannot check who signed the update"
                .into(),
        );
    };
    let stage = staging_beside(target)?;
    let _cleanup = Cleanup(stage.clone());
    let unpacked = stage.join("unpacked");
    // ditto keeps what a signature covers: modes, symlinks, extended attributes.
    let status = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(archive)
        .arg(&unpacked)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("could not run ditto: {e}"))?;
    if !status.success() {
        return Err("the update could not be unpacked".into());
    }
    let apps: Vec<PathBuf> = std::fs::read_dir(&unpacked)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| {
            e.file_type().is_ok_and(|t| t.is_dir())
                && e.path().extension().is_some_and(|x| x == "app")
        })
        .map(|e| e.path())
        .collect();
    let [new] = apps.as_slice() else {
        return Err("the update does not hold exactly one app".into());
    };
    let verify = |bundle: &Path| -> Result<(), String> {
        let got = signer(bundle).map_err(|e| format!("the update was refused: {e}"))?;
        if got.team.as_deref() != Some(team.as_str()) {
            return Err(
                "the update was refused: it is not signed by the developer of this copy".into(),
            );
        }
        if got.identifier != running.identifier {
            return Err(format!(
                "the update was refused: it is {}, not {}",
                got.identifier, running.identifier
            ));
        }
        if bundle_version(bundle).as_deref() != Some(version) {
            return Err(format!(
                "the update was refused: it is not version {version}"
            ));
        }
        Ok(())
    };
    verify(new)?;
    swap_in(new, target, verify)?;
    Ok(())
}

/// Open `bundle` again once this process has quit. Returns at once; the
/// caller then quits.
pub fn relaunch_after_exit(bundle: &Path) -> Result<(), String> {
    let pid = std::process::id().to_string();
    // The pid and the path are arguments ($1, $2), never part of the script.
    Command::new("/bin/sh")
        .args(["-c", "while /bin/kill -0 \"$1\" 2>/dev/null; do /bin/sleep 0.2; done; exec /usr/bin/open \"$2\"", "wrat-relaunch", &pid])
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not relaunch: {e}"))
}

// ── tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("wrat-update-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn versions_compare_as_semver_says() {
        let v = |s| Version::parse(s).unwrap_or_else(|| panic!("{s} should parse"));
        assert!(v("0.2.1") > v("0.2.0"));
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("v1.2.3") == v("1.2.3"));
        assert!(v("1.0.0") > v("1.0.0-rc.1"));
        assert!(v("1.0.0-rc.2") > v("1.0.0-rc.1"));
        assert!(v("1.0.0-rc.10") > v("1.0.0-rc.9"));
        assert!(v("1.0.0-beta") > v("1.0.0-alpha.9"));
        assert!(v("1.0.0-alpha.1") > v("1.0.0-alpha"));
        assert!(v("1.0.0-alpha.beta") > v("1.0.0-alpha.1"));
        assert_eq!(v("1.0.0+build.5"), v("1.0.0"));
        assert_eq!(v("1.2.3-rc.1").to_string(), "1.2.3-rc.1");
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.2.x",
            "1.2.3-",
            "1.2.3-a..b",
            "1.2.3+",
            "-1.2.3",
            "1.2.3-01",
            "v",
            "١.٢.٣",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad:?} should not parse");
        }
        assert!(is_newer("0.3.0", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("garbage", "0.2.0"));
    }

    fn feed(url: &str, sha: &str) -> String {
        serde_json::json!({
            "version": "0.3.0",
            "notes": "Faster.\nFixes.",
            "date": "2026-12-01",
            "page": "https://github.com/egesecgin/wrat-app/releases/tag/v0.3.0",
            "minimum_os": {"macos": "13.0"},
            "platforms": {"macos-aarch64": {"url": url, "sha256": sha, "size": 10}}
        })
        .to_string()
    }

    const URL: &str =
        "https://github.com/egesecgin/wrat-app/releases/download/v0.3.0/Wrat-macos.zip";
    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn a_good_feed_reads() {
        let r = parse_feed(
            feed(URL, SHA).as_bytes(),
            Product::App,
            "macos-aarch64",
            Some("14.2"),
            &Rules::real(),
        )
        .unwrap();
        assert_eq!(r.version, "0.3.0");
        assert_eq!(r.notes, "Faster.\nFixes.");
        assert_eq!(r.url, URL);
        assert_eq!(r.size, 10);
        assert_eq!(r.needs_os, None);
        let old_os = parse_feed(
            feed(URL, SHA).as_bytes(),
            Product::App,
            "macos-aarch64",
            Some("12.7.1"),
            &Rules::real(),
        )
        .unwrap();
        assert_eq!(old_os.needs_os.as_deref(), Some("13.0"));
    }

    #[test]
    fn malformed_and_hostile_feeds_are_refused() {
        let rules = Rules::real();
        let read = |body: &str, product| {
            parse_feed(body.as_bytes(), product, "macos-aarch64", None, &rules)
        };
        // Not JSON, empty, the wrong shape.
        for body in [
            "",
            "{",
            "null",
            "[]",
            "{\"version\": 3}",
            "{\"version\": \"0.3.0\"}",
            "\u{0}\u{1}",
        ] {
            assert!(read(body, Product::App).is_err(), "{body:?}");
        }
        // Too big.
        let huge = format!(
            "{{\"version\":\"0.3.0\",\"notes\":\"{}\",\"platforms\":{{}}}}",
            "x".repeat(FEED_LIMIT)
        );
        assert!(read(&huge, Product::App).is_err());
        // Not a version.
        assert!(read(&feed(URL, SHA).replace("0.3.0\"", "latest\""), Product::App).is_err());
        // Files from anywhere but this project's releases.
        for url in [
            "http://github.com/egesecgin/wrat-app/releases/download/v0.3.0/Wrat-macos.zip",
            "https://github.com.evil.example/egesecgin/wrat-app/releases/download/v0.3.0/Wrat-macos.zip",
            "https://evil.example/egesecgin/wrat-app/releases/download/v0.3.0/Wrat-macos.zip",
            "https://github.com/someone/wrat-app/releases/download/v0.3.0/Wrat-macos.zip",
            "https://github.com/egesecgin/wrat-app/releases/download/../../../evil/Wrat.zip",
            "https://github.com/egesecgin/wrat-app/releases/download/v0.3.0/../x.zip",
            "https://github.com/egesecgin/wrat-app/releases/download/v0.3.0/Wrat.zip?x=https://evil",
            "https://github.com/egesecgin/wrat-app/releases/download/v0.3.0/a/b.zip",
            "https://github.com/egesecgin/wrat-app/releases/download/v0.3.0/Wrat macos.zip",
            "https://user@github.com/egesecgin/wrat-app/releases/download/v0.3.0/Wrat-macos.zip",
        ] {
            assert!(read(&feed(url, SHA), Product::App).is_err(), "{url}");
        }
        // The terminal tool's feed may not point at the app's files.
        assert!(read(&feed(URL, SHA), Product::Terminal).is_err());
        // Checksums that are not one.
        for sha in ["", "abc", &"g".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
            assert!(read(&feed(URL, sha), Product::App).is_err(), "{sha}");
        }
        // Nothing for this machine.
        assert!(parse_feed(
            feed(URL, SHA).as_bytes(),
            Product::App,
            "linux-x86_64",
            None,
            &rules
        )
        .is_err());
        // An absurd size.
        assert!(read(
            &feed(URL, SHA).replace("\"size\":10", "\"size\":99999999999"),
            Product::App
        )
        .is_err());
        // A page elsewhere is replaced with the project's own; control
        // characters in the notes are dropped and long notes cut.
        let odd = feed(URL, SHA)
            .replace(
                "https://github.com/egesecgin/wrat-app/releases/tag/v0.3.0",
                "https://evil.example/",
            )
            .replace(
                "Faster.",
                &format!("\\u001b[31mred{}", "y".repeat(NOTES_LIMIT * 2)),
            );
        let r = read(&odd, Product::App).unwrap();
        assert_eq!(r.page, Product::App.releases_page());
        assert!(!r.notes.contains('\u{1b}'));
        assert!(r.notes.chars().count() <= NOTES_LIMIT);
    }

    #[test]
    fn only_github_and_its_download_hosts_are_reached() {
        let rules = Rules::real();
        assert!(
            rules.allows("https://github.com/egesecgin/wrat/releases/latest/download/latest.json")
        );
        assert!(rules
            .allows("https://objects.githubusercontent.com/github-production-release-asset/1?x=y"));
        assert!(rules.allows("https://release-assets.githubusercontent.com/a/b"));
        for bad in [
            "http://github.com/x",
            "https://github.com:8443/x",
            "https://evilgithub.com/x",
            "https://github.com.evil.example/x",
            "https://user@github.com/x",
            "https://githubusercontent.com.evil.example/x",
            "ftp://github.com/x",
            "https://github.com/x y",
            "https://github.com\\@evil.example/x",
        ] {
            assert!(!rules.allows(bad), "{bad}");
        }
        assert_eq!(
            join("https://github.com/a/b", "/c/d"),
            "https://github.com/c/d"
        );
        assert_eq!(
            join(
                "https://github.com/a/b",
                "https://x.githubusercontent.com/c"
            ),
            "https://x.githubusercontent.com/c"
        );
        // A test server is only ever a loopback address, and then the only
        // place allowed.
        let local = Rules {
            origin: "http://127.0.0.1:8000".into(),
            test: true,
        };
        assert!(local.allows("http://127.0.0.1:8000/egesecgin/wrat/latest.json"));
        assert!(!local.allows("http://127.0.0.1:8001/egesecgin/wrat/latest.json"));
        assert!(!local.allows("https://github.com/egesecgin/wrat"));
    }

    #[test]
    fn a_download_is_kept_only_if_its_checksum_matches() {
        let dir = scratch("sha");
        let body = b"the new wrat".to_vec();
        let good = hex(&Sha256::digest(&body));
        let dest = dir.join("update.zip");
        let mut seen = 0;
        save_verified(
            &body[..],
            &dest,
            &good,
            1000,
            body.len() as u64,
            &mut |done, _| seen = done,
        )
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(seen, body.len() as u64);
        assert_eq!(sha256_file(&dest).unwrap(), good);

        let other = dir.join("other.zip");
        let err = save_verified(
            &b"something else"[..],
            &other,
            &good,
            1000,
            0,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(err.contains("checksum"), "{err}");
        assert!(
            !other.exists() && !other.with_extension("part").exists(),
            "a bad download is not left behind"
        );

        let err = save_verified(&body[..], &other, &good, 4, 0, &mut |_, _| {}).unwrap_err();
        assert!(err.contains("bigger"), "{err}");
        assert!(!other.exists());
        // The known sha256 of "abc".
        assert_eq!(
            hex(&Sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pretend app: a folder with an Info.plist saying its version and an
    /// executable.
    fn fake_bundle(at: &Path, version: &str) {
        std::fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
        std::fs::write(at.join("Contents/Info.plist"), format!("<plist><dict>\n<key>CFBundleShortVersionString</key>\n  <string>{version}</string></dict></plist>")).unwrap();
        let exe = at.join("Contents/MacOS/wrat-app");
        std::fs::write(&exe, format!("#!/bin/sh\necho {version}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn a_swap_puts_the_new_bundle_in_place_and_rolls_back_on_failure() {
        let dir = scratch("swap");
        let (target, new) = (dir.join("Wrat.app"), dir.join("stage/Wrat.app"));
        fake_bundle(&target, "0.2.0");
        fake_bundle(&new, "0.3.0");

        // A check that fails: the old one is back, untouched.
        let err = swap_in(&new, &target, |at| {
            assert_eq!(
                bundle_version(at).as_deref(),
                Some("0.3.0"),
                "the check sees the new bundle in place"
            );
            Err("refused".into())
        })
        .unwrap_err();
        assert_eq!(err, "refused");
        assert_eq!(bundle_version(&target).as_deref(), Some("0.2.0"));
        assert_eq!(bundle_version(&new).as_deref(), Some("0.3.0"));

        // A check that passes: the new one is in place, the old one aside,
        // and the executable is still executable.
        swap_in(&new, &target, |_| Ok(())).unwrap();
        assert_eq!(bundle_version(&target).as_deref(), Some("0.3.0"));
        assert_eq!(bundle_version(&new).as_deref(), Some("0.2.0"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(target.join("Contents/MacOS/wrat-app"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
        }

        // Nothing to swap in: nothing changes.
        assert!(swap_in(&dir.join("missing.app"), &target, |_| Ok(())).is_err());
        assert_eq!(bundle_version(&target).as_deref(), Some("0.3.0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_fallback_exchange_works_where_there_is_no_atomic_one() {
        let dir = scratch("exchange");
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, "new").unwrap();
        std::fs::write(&b, "old").unwrap();
        exchange_by_renames(&a, &b).unwrap();
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "old");
        exchange(&a, &b).unwrap();
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn homebrew_and_cargo_installs_are_told_apart() {
        let home = Path::new("/Users/someone");
        let by = |p: &str, cargo: Option<&str>| {
            installed_by(Path::new(p), cargo.map(Path::new), Some(home))
        };
        assert_eq!(
            by("/opt/homebrew/Cellar/wrat/0.2.0/bin/wrat", None),
            Installed::Homebrew
        );
        assert_eq!(
            by("/usr/local/Cellar/wrat/0.2.0/bin/wrat", None),
            Installed::Homebrew
        );
        assert_eq!(
            by(
                "/home/linuxbrew/.linuxbrew/Cellar/wrat/0.2.0/bin/wrat",
                None
            ),
            Installed::Homebrew
        );
        assert_eq!(by("/Users/someone/.cargo/bin/wrat", None), Installed::Cargo);
        assert_eq!(
            by("/opt/rust/cargo/bin/wrat", Some("/opt/rust/cargo")),
            Installed::Cargo
        );
        assert_eq!(
            by("/Users/someone/.local/bin/wrat", None),
            Installed::Direct
        );
        assert_eq!(by("/usr/local/bin/wrat", None), Installed::Direct);
        assert_eq!(
            by(r"C:\Users\a b\scoop\apps\wrat\0.5.0\wrat.exe", None),
            Installed::Scoop
        );
        assert_eq!(
            by(r"C:\Users\a b\AppData\Local\Programs\wrat\wrat.exe", None),
            Installed::Direct
        );
        assert!(Installed::Homebrew
            .upgrade_command()
            .unwrap()
            .starts_with("brew upgrade"));
        assert!(Installed::Cargo
            .upgrade_command()
            .unwrap()
            .starts_with("cargo install"));
        assert!(Installed::Direct.upgrade_command().is_none());
    }

    #[test]
    fn a_binary_is_replaced_from_its_archive_keeping_its_mode() {
        let dir = scratch("binary");
        let exe = dir.join("bin").join(BINARY);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join(BINARY), "#!/bin/sh\necho new\n").unwrap();
        // -a: a zip or a .tar.gz, by the name.
        let ending = if cfg!(windows) { "zip" } else { "tar.gz" };
        let archive = dir.join(format!("wrat.{ending}"));
        assert!(tar()
            .arg("-acf")
            .arg(&archive)
            .arg("-C")
            .arg(&src)
            .arg(BINARY)
            .status()
            .unwrap()
            .success());
        install_binary(&archive, &exe).unwrap();
        assert_eq!(
            std::fs::read_to_string(&exe).unwrap(),
            "#!/bin/sh\necho new\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
        // An archive without wrat in it changes nothing.
        let empty = dir.join(format!("empty.{ending}"));
        std::fs::write(src.join("other"), "x").unwrap();
        assert!(tar()
            .arg("-acf")
            .arg(&empty)
            .arg("-C")
            .arg(&src)
            .arg("other")
            .status()
            .unwrap()
            .success());
        assert!(install_binary(&empty, &exe).is_err());
        assert_eq!(
            std::fs::read_to_string(&exe).unwrap(),
            "#!/bin/sh\necho new\n"
        );
        // No staging folders left behind.
        assert_eq!(std::fs::read_dir(exe.parent().unwrap()).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_replaced_programs_are_swept() {
        let dir = scratch("sweep");
        let exe = dir.join("wrat.exe");
        let names = [
            "wrat.exe",
            "wrat.exe.1700000000.replaced",
            "wrat.exe.mine.replaced",
            "other.exe.1700000000.replaced",
        ];
        for n in names {
            std::fs::write(dir.join(n), "x").unwrap();
        }
        sweep_replaced_beside(&exe);
        assert!(!dir.join(names[1]).exists());
        assert!([0, 2, 3].iter().all(|i| dir.join(names[*i]).exists()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The case an update always is: the program being replaced is running.
    #[cfg(windows)]
    #[test]
    fn a_running_program_is_replaced_and_the_old_one_swept_later() {
        let dir = scratch("running");
        let (exe, new) = (dir.join("wrat.exe"), dir.join("new.exe"));
        let root = std::env::var_os("SystemRoot").unwrap();
        std::fs::copy(Path::new(&root).join("System32/ping.exe"), &exe).unwrap();
        std::fs::write(&new, "new").unwrap();
        let mut child = Command::new(&exe)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        replace_binary(&new, &exe).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        child.kill().unwrap();
        child.wait().unwrap();
        sweep_replaced_beside(&exe);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn signatures_and_plists_read() {
        let dev = "Executable=/x\nIdentifier=dev.wrat.desk\nFormat=app bundle\nAuthority=Developer ID Application: A (MZW45LZ67H)\nTeamIdentifier=MZW45LZ67H\n";
        assert_eq!(
            parse_signer(dev),
            Some(Signer {
                identifier: "dev.wrat.desk".into(),
                team: Some("MZW45LZ67H".into())
            })
        );
        let adhoc = "Identifier=dev.wrat.desk\nSignature=adhoc\nTeamIdentifier=not set\n";
        assert_eq!(parse_signer(adhoc).unwrap().team, None);
        assert_eq!(parse_signer("garbage"), None);
        assert_eq!(
            plist_version("<key>CFBundleShortVersionString</key> <string>0.3.0</string>")
                .as_deref(),
            Some("0.3.0")
        );
        assert_eq!(
            plist_version("<key>CFBundleVersion</key><string>1</string>"),
            None
        );
    }

    /// Answer one request on a port of this machine; what the check makes of
    /// it. No `answer`: nobody is listening.
    fn checked(answer: Option<&str>, stamp: &Path) -> Result<Found, Unchecked> {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let answer = answer.map(|a| a.replace("ORIGIN", &origin));
        let rules = Rules { origin, test: true };
        let serving = match answer {
            Some(answer) => Some(std::thread::spawn(move || {
                let (mut to, _) = server.accept().unwrap();
                let mut asked = Vec::new();
                let mut buf = [0u8; 1024];
                while !asked.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = to.read(&mut buf).unwrap();
                    assert!(n > 0, "the request was cut short");
                    asked.extend_from_slice(&buf[..n]);
                }
                to.write_all(answer.as_bytes()).unwrap();
            })),
            None => {
                drop(server);
                None
            }
        };
        let found = check_at(Product::Terminal, "0.4.0", &rules, Some(stamp.into()));
        if let Some(serving) = serving {
            serving.join().unwrap();
        }
        found
    }

    fn http(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// The feed of a release. ORIGIN is the server's own address.
    fn released(version: &str) -> String {
        let body = format!(
            r#"{{"version":"{version}","platforms":{{"{}":{{"url":"ORIGIN/{OWNER}/wrat/releases/download/v{version}/wrat.tar.gz","sha256":"{}"}}}}}}"#,
            platform(),
            "a".repeat(64)
        );
        // No length: the end of the connection is the end of the body.
        format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{body}")
    }

    #[test]
    fn a_check_without_an_answer_is_not_up_to_date() {
        let dir = scratch("check");
        let stamp = dir.join("stamp.json");
        let garbage = http("200 OK", "<html>Log in to the airport</html>");
        let broken = http("500 Oops", "");
        for answer in [None, Some(&garbage), Some(&broken)] {
            let _ = std::fs::remove_file(&stamp);
            let missed = checked(answer.map(String::as_str), &stamp).unwrap_err();
            assert_eq!(missed.known, None);
            assert!(!missed.why.is_empty());
            let left = stamp_in(&stamp).unwrap();
            assert_eq!(left.checked, 0, "the day is not checked");
            assert!(left.failed > 0);
            assert!(!due(Some(&left), left.failed + 60), "not at every start");
            assert!(due(Some(&left), left.failed + RETRY.as_secs()));
        }
        // Nothing released is an answer.
        let none = checked(Some(&http("404 Not Found", "")), &stamp);
        assert_eq!(none, Ok(Found::UpToDate));
        let left = stamp_in(&stamp).unwrap();
        assert!(left.checked > 0 && left.failed == 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_version_stays_known_while_offline() {
        let dir = scratch("known");
        let stamp = dir.join("stamp.json");
        let found = checked(Some(&released("0.5.0")), &stamp).unwrap();
        assert!(matches!(found, Found::Newer(r) if r.version == "0.5.0"));
        let good = stamp_in(&stamp).unwrap();
        let garbage = http("200 OK", "{}");
        for answer in [None, Some(garbage.as_str())] {
            let missed = checked(answer, &stamp).unwrap_err();
            assert_eq!(missed.known.as_deref(), Some("0.5.0"));
            let left = stamp_in(&stamp).unwrap();
            assert_eq!(left.latest.as_deref(), Some("0.5.0"));
            assert_eq!(left.checked, good.checked);
        }
        // This version has caught up with it: nothing to know.
        let found = checked(Some(&released("0.4.0")), &stamp);
        assert_eq!(found, Ok(Found::UpToDate));
        assert_eq!(stamp_in(&stamp).unwrap().latest, None);
        // A stamp from before `failed` was there still reads.
        std::fs::write(&stamp, r#"{"checked":5,"latest":"0.5.0"}"#).unwrap();
        assert_eq!(stamp_in(&stamp).unwrap().failed, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_check_is_due_daily() {
        let day = DAILY.as_secs();
        assert!(due(None, 1000));
        assert!(!due(
            Some(&Stamp {
                checked: 1000,
                latest: None,
                ..Default::default()
            }),
            1000 + day - 1
        ));
        assert!(due(
            Some(&Stamp {
                checked: 1000,
                latest: None,
                ..Default::default()
            }),
            1000 + day
        ));
        // A clock that went backwards: check again.
        assert!(due(
            Some(&Stamp {
                checked: 5000,
                latest: None,
                ..Default::default()
            }),
            1000
        ));
        // After a failed one, in an hour, whenever the last good one was.
        let offline = Stamp {
            checked: 1000,
            failed: 1000 + day,
            latest: None,
        };
        assert!(!due(Some(&offline), 1000 + day + RETRY.as_secs() - 1));
        assert!(due(Some(&offline), 1000 + day + RETRY.as_secs()));
        assert!(os_older("12.7", "13.0"));
        assert!(!os_older("13", "13.0"));
        assert!(!os_older("15.1", "12.0"));
    }
}
