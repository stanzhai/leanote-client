//! Desktop self-update from GitHub Releases (ADR-0016).
//!
//! Discover → download → verify → stage all run off the UI thread and never
//! touch the install; only [`apply`] swaps the staged payload into place,
//! from the user's "restart to update" click (app_shell.rs).
//!
//! Trust: the artifact comes from this repo's release over TLS and must be
//! signed by the same publisher as the running install (Apple Team ID /
//! Authenticode signer); an unsigned running build only needs the new one
//! to verify when the OS can check. AppImages have no signature scheme, so
//! there the channel is TLS alone, exactly as for a manual download.

use crate::theme;
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::SharedString;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Authenticode check; Windows target only (see the file).
#[cfg(target_os = "windows")]
#[path = "updater_win_sign.rs"]
mod win_sign;

/// `GET /releases/latest` of the project's repository (ADR-0016).
const LATEST_URL: &str = "https://api.github.com/repos/stanzhai/leanote-client/releases/latest";
/// Gap between the shell's background checks; main.rs owns the timer.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const READY: &str = "ready";
const MAC_APP: &str = "Leanote.app";
const WIN_EXE: &str = "Leanote.exe";
const SIGNATURE_MISMATCH: &str = "update is not signed by the installed app's publisher";

/// Release tag baked by build.rs: `v3.1.24` for CI builds, else `git
/// describe` (`v3.1.24-5-g1a2b3c4-dirty`) or the Cargo.toml version.
pub const VERSION: &str = env!("LEANOTE_VERSION");
/// True only for CI builds of a `vX.Y.Z` tag. Any other build can find a
/// newer release but never replaces itself.
pub const IS_RELEASE: bool = option_env!("LEANOTE_RELEASE").is_some();

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// `sha256:<hex>` from the GitHub API, when the asset carries a digest.
    pub digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    /// Browser page: release notes and the manual downloads.
    pub url: String,
    /// The artifact for this platform/arch; None when the release ships none.
    pub asset: Option<Asset>,
}

/// Update state shown in Settings → 关于. Owned by `AppShell`, driven by its
/// `check_for_update` / `download_update` / `restart_to_update`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading { done: u64, total: u64 },
    Preparing,
    Ready(Release),
    Installing,
    Failed(String),
}

impl Status {
    /// A check, a download or the install itself is in flight.
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading { .. } | Self::Preparing | Self::Installing
        )
    }

    /// A newer release waits for the user (nav badge).
    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Available(_) | Self::Ready(_))
    }

    /// The release an available / ready state is about.
    pub fn release(&self) -> Option<&Release> {
        match self {
            Self::Available(rel) | Self::Ready(rel) => Some(rel),
            _ => None,
        }
    }

    /// Download completion in whole percent — the one number the label and
    /// the bar both show (`Progress::value` is `0..=100`); `None` until the
    /// size is known.
    fn percent(&self) -> Option<u64> {
        match self {
            Self::Downloading { done, total } if *total > 0 => Some(done * 100 / total),
            _ => None,
        }
    }
}

/// The running install: what [`apply`] replaces. All three variants exist
/// on every host so the stage / swap logic is testable off-target (the
/// Windows swap runs its tests on macOS); only the running platform's
/// variant is ever constructed outside tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// `dir/<name>` is the bundle being run.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    MacBundle { dir: PathBuf, name: String },
    /// `dir` holds `Leanote.exe` (installer and portable layouts alike).
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    WindowsDir { dir: PathBuf },
    /// `file` is the AppImage being run.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    AppImage { file: PathBuf },
}

/// First `major.minor.patch` in a version string: `v3.1.24` and
/// `3.1.24-5-g1a2b3c4-dirty` both read as `(3, 1, 24)`.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let digits: String = s
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut groups = digits.split('.').map(|g| g.parse::<u64>().ok());
    let mut out = [0u64; 3];
    for slot in &mut out {
        *slot = groups.next()??;
    }
    Some((out[0], out[1], out[2]))
}

/// `candidate > current` on `major.minor.patch`; anything unparsable is
/// never newer.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Artifact file name for an OS/arch, as scripts/package-*.{sh,ps1} emit
/// them: `Leanote_<tag>_<os>_<arch>[…]`. Windows names its arches x64 and
/// self-update takes the portable zip (ADR-0016).
pub fn asset_name_for(tag: &str, os: &str, arch: &str) -> String {
    match os {
        "macos" => format!("Leanote_{tag}_macos_{arch}.dmg"),
        "windows" => {
            let arch = if arch == "aarch64" { "arm64" } else { "x64" };
            format!("Leanote_{tag}_windows_{arch}_portable.zip")
        }
        _ => format!("Leanote_{tag}_linux_{arch}.AppImage"),
    }
}

pub fn asset_name(tag: &str) -> String {
    asset_name_for(tag, std::env::consts::OS, std::env::consts::ARCH)
}

/// Pick this build's artifact out of a `releases/latest` response.
pub fn parse_release(json: &serde_json::Value, asset: &str) -> Result<Release, String> {
    let tag = json["tag_name"].as_str().unwrap_or_default().trim();
    if tag.is_empty() {
        return Err("release has no tag_name".into());
    }
    let asset = json["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"].as_str() == Some(asset))
        .map(|a| Asset {
            name: asset.to_string(),
            url: a["browser_download_url"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            size: a["size"].as_u64().unwrap_or(0),
            digest: a["digest"].as_str().map(str::to_string),
        });
    Ok(Release {
        tag: tag.to_string(),
        url: json["html_url"].as_str().unwrap_or_default().to_string(),
        asset,
    })
}

/// Blocking GitHub lookup; call off the UI thread. Unauthenticated: 60
/// requests/hour per address, far above one check per [`CHECK_INTERVAL`].
pub fn fetch_latest() -> Result<Release, String> {
    let resp = agent(Some(Duration::from_secs(30)))
        .get(LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?;
    match resp.status().as_u16() {
        200 => {}
        403 | 429 => return Err("GitHub API rate limit, try again later".into()),
        status => return Err(format!("http {status}")),
    }
    let mut body = String::new();
    resp.into_body()
        .into_reader()
        .read_to_string(&mut body)
        .map_err(|e| e.to_string())?;
    let json: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("bad release JSON: {e}"))?;
    let tag = json["tag_name"].as_str().unwrap_or_default().to_string();
    parse_release(&json, &asset_name(&tag))
}

fn agent(global_timeout: Option<Duration>) -> ureq::Agent {
    let mut config = ureq::Agent::config_builder()
        .user_agent(format!("Leanote/{VERSION}"))
        .timeout_connect(Some(Duration::from_secs(10)))
        // Stall guard only: a slow link must still be allowed to finish.
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .http_status_as_error(false);
    if let Some(t) = global_timeout {
        config = config.timeout_global(Some(t));
    }
    config.build().new_agent()
}

/// `asset` from GitHub, or from the CN mirrors behind it (fonts.rs) — the
/// digest makes a mirror's bytes as good as GitHub's own, which is why
/// mirrors only run when there is one.
fn fetch_asset(
    asset: &Asset,
    dest: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    let mut last = Ok(());
    for url in crate::fonts::download_candidates(&asset.url, asset.digest.is_some()) {
        let mut attempt = asset.clone();
        attempt.url = url;
        last = download(&attempt, dest, progress);
        if last.is_ok() {
            return Ok(());
        }
    }
    last
}

/// Stream `asset` to `dest` through a `.part` sibling, calling
/// `progress(done, total)` per chunk. The byte count and — when the API
/// gave one — the SHA-256 must match before the file is renamed into place.
pub fn download(
    asset: &Asset,
    dest: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    let resp = agent(None)
        .get(&asset.url)
        .call()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("http {status}"));
    }
    let (parts, body) = resp.into_parts();
    let total = parts
        .headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(asset.size);
    let mut reader = body.into_reader();
    let part = dest.with_extension("part");
    let result = (|| {
        use sha2::Digest as _;
        use std::io::Write as _;
        let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut hasher = sha2::Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            hasher.update(&buf[..n]);
            done += n as u64;
            progress(done, total);
        }
        file.sync_all().ok();
        if done != total {
            return Err(format!("incomplete download: {done} of {total} bytes"));
        }
        if let Some(expect) = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
        {
            if hex(&hasher.finalize()) != expect {
                return Err("sha256 mismatch".into());
            }
        }
        std::fs::rename(&part, dest).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `<updates_dir>/<tag>/`: the artifact, the unpacked payload and the
/// `ready` marker.
pub fn staged_dir(updates_dir: &Path, tag: &str) -> PathBuf {
    updates_dir.join(tag)
}

pub fn is_staged(updates_dir: &Path, tag: &str) -> bool {
    staged_dir(updates_dir, tag).join(READY).is_file()
}

/// Drop the staged build of `tag` — obsolete once that version runs.
pub fn discard_staged(updates_dir: &Path, tag: &str) {
    let _ = std::fs::remove_dir_all(staged_dir(updates_dir, tag));
}

/// Drop every staged release but `keep`.
pub fn clean_staged(updates_dir: &Path, keep: Option<&str>) {
    let Ok(entries) = std::fs::read_dir(updates_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if keep == entry.file_name().to_str() {
            continue;
        }
        let _ = std::fs::remove_dir_all(entry.path());
    }
}

/// The running install, resolved once. The `Err` says why this build cannot
/// update itself (dev build, not an .app, not an AppImage).
pub fn target() -> Result<&'static Target, &'static str> {
    static TARGET: std::sync::LazyLock<Result<Target, &'static str>> =
        std::sync::LazyLock::new(|| {
            if !IS_RELEASE {
                return Err("development build");
            }
            let Ok(exe) = std::env::current_exe() else {
                return Err("cannot locate the running executable");
            };
            detect(&exe, std::env::var_os("APPIMAGE").as_deref())
        });
    TARGET.as_ref().map_err(|e| *e)
}

/// Pure half of [`target`]: `exe` is the running executable, `appimage`
/// the `$APPIMAGE` variable the AppImage runtime sets.
pub fn detect(exe: &Path, appimage: Option<&std::ffi::OsStr>) -> Result<Target, &'static str> {
    #[cfg(target_os = "macos")]
    {
        let _ = appimage;
        let bundle = exe
            .ancestors()
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .ok_or("not running from an .app bundle")?;
        Ok(Target::MacBundle {
            dir: bundle
                .parent()
                .ok_or("bundle has no parent folder")?
                .to_path_buf(),
            name: bundle
                .file_name()
                .ok_or("bundle has no name")?
                .to_string_lossy()
                .into_owned(),
        })
    }
    #[cfg(target_os = "windows")]
    {
        let _ = appimage;
        exe.parent()
            .map(|dir| Target::WindowsDir {
                dir: dir.to_path_buf(),
            })
            .ok_or("executable has no parent folder")
    }
    #[cfg(target_os = "linux")]
    {
        let _ = exe;
        appimage
            .map(PathBuf::from)
            .map(|file| Target::AppImage { file })
            .ok_or("not running from an AppImage")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (exe, appimage);
        Err("unsupported platform")
    }
}

/// A found release can be installed in place: this build is a release, the
/// install is one [`apply`] knows, and the release ships its artifact.
pub fn installable(release: &Release) -> bool {
    release.asset.is_some() && target().is_ok()
}

/// Download + verify + unpack into `<updates_dir>/<tag>/`, reporting
/// download progress. On success the dir carries the `ready` marker and
/// every other staged release is dropped.
pub fn stage(
    release: &Release,
    target: &Target,
    updates_dir: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    let asset = release
        .asset
        .as_ref()
        .ok_or("this release ships no artifact for this platform")?;
    let dir = staged_dir(updates_dir, &release.tag);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let artifact = dir.join(&asset.name);
    let live = live_path(target);
    let result = (|| {
        fetch_asset(asset, &artifact, progress)?;
        match target {
            Target::MacBundle { .. } => unpack_dmg(&artifact, &dir.join(MAC_APP), &live)?,
            Target::WindowsDir { .. } => {
                unpack_zip(&artifact, &dir)?;
                // Signed installs only ever take a build of the same signer.
                if let Some(running) = signer_thumbprint(&live) {
                    if signer_thumbprint(&dir.join(WIN_EXE)) != Some(running) {
                        return Err(SIGNATURE_MISMATCH.into());
                    }
                }
            }
            Target::AppImage { .. } => set_exec(&artifact)?,
        }
        std::fs::write(dir.join(READY), b"").map_err(|e| e.to_string())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    // The unpacked payload is what gets applied; the archive is dead weight.
    if !matches!(target, Target::AppImage { .. }) {
        let _ = std::fs::remove_file(&artifact);
    }
    clean_staged(updates_dir, Some(&release.tag));
    Ok(())
}

/// The file a [`Target`] runs: the bundle, the exe, the AppImage.
fn live_path(target: &Target) -> PathBuf {
    match target {
        Target::MacBundle { dir, name } => dir.join(name),
        Target::WindowsDir { dir } => dir.join(WIN_EXE),
        Target::AppImage { file } => file.clone(),
    }
}

fn utf8(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| "update path is not UTF-8".to_string())
}

/// System tool invocation; `Err` carries the tail of stderr.
fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let tail: String = stderr.chars().rev().take(300).collect();
    let tail: String = tail.chars().rev().collect();
    Err(format!("{program} failed: {tail}"))
}

/// macOS: copy `Leanote.app` out of the release DMG and make sure it is
/// signed by the installed app's team.
fn unpack_dmg(dmg: &Path, app: &Path, live_app: &Path) -> Result<(), String> {
    let mount = dmg.with_file_name("mount");
    std::fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    let result = (|| {
        run(
            "hdiutil",
            &[
                "attach",
                "-nobrowse",
                "-noautoopen",
                "-readonly",
                "-noverify",
                "-quiet",
                "-mountpoint",
                utf8(&mount)?,
                utf8(dmg)?,
            ],
        )?;
        let copied = run("ditto", &[utf8(&mount.join(MAC_APP))?, utf8(app)?]);
        let _ = run("hdiutil", &["detach", "-quiet", "-force", utf8(&mount)?]);
        copied?;
        // `codesign` must accept the bundle; its Team ID must equal the
        // installed app's whenever that one has a team (Developer ID builds
        // only ever install their own team's build). Ad-hoc and unsigned
        // running builds — local packaging — are only held to validity.
        run("codesign", &["--verify", "--deep", "--strict", utf8(app)?])?;
        let team = |bundle: &Path| -> Option<String> {
            let out = std::process::Command::new("codesign")
                .args(["-dv"])
                .arg(bundle)
                .output()
                .ok()?;
            out.status
                .success()
                .then(|| {
                    String::from_utf8_lossy(&out.stderr)
                        .lines()
                        .find_map(|l| l.strip_prefix("TeamIdentifier=").map(str::to_string))
                        .filter(|t| t != "not set")
                })
                .flatten()
        };
        match team(live_app) {
            Some(running) if team(app).as_deref() != Some(running.as_str()) => {
                Err(SIGNATURE_MISMATCH.into())
            }
            _ => Ok(()),
        }
    })();
    let _ = std::fs::remove_dir(&mount);
    result
}

/// `ZipArchive::extract` refuses entries that escape `into` (zip-slip).
fn unpack_zip(zip: &Path, into: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    zip::ZipArchive::new(file)
        .map_err(|e| e.to_string())?
        .extract(into)
        .map_err(|e| e.to_string())
}

fn set_exec(file: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        Ok(())
    }
}

/// Authenticode thumbprint of a file's signer; `None` = unsigned or not
/// verifying (and always on non-Windows hosts, e.g. in tests).
fn signer_thumbprint(path: &Path) -> Option<[u8; 20]> {
    #[cfg(target_os = "windows")]
    {
        win_sign::signer_thumbprint(path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        None
    }
}

/// Swap the staged `tag` into the install and return the detached helper
/// that relaunches it once this process exits. Blocking; the caller quits
/// right after `Relaunch::spawn`.
pub fn apply(tag: &str, updates_dir: &Path) -> Result<Relaunch, String> {
    let staged = staged_dir(updates_dir, tag);
    if !is_staged(updates_dir, tag) {
        return Err("the update is not staged".into());
    }
    let install = target()?.clone();
    let pid = std::process::id();
    let relaunch = match &install {
        Target::MacBundle { dir, name } => {
            let live = dir.join(name);
            let replaced = swap_bundle(&staged.join(MAC_APP), dir, &live)?;
            relaunch_open(pid, &replaced, &live)
        }
        Target::WindowsDir { dir } => {
            let exe = dir.join(WIN_EXE);
            let relaunch = relaunch_windows(pid, &swap_files(dir, &staged)?, &exe);
            leanote_core::logging::log(
                "update",
                format!(
                    "relaunch: waiting for pid {pid}, then starting {}",
                    exe.display()
                ),
            );
            relaunch
        }
        Target::AppImage { file } => {
            #[cfg(unix)]
            {
                swap_file(&staged.join(asset_name(tag)), file)?;
                relaunch_run(pid, file)
            }
            #[cfg(not(unix))]
            {
                let _ = (pid, file);
                return Err("AppImage updates need a Unix host".into());
            }
        }
    };
    let _ = std::fs::remove_dir_all(&staged);
    Ok(relaunch)
}

/// macOS: move the staged bundle next to the live one (same volume → a
/// rename), move the live bundle aside, move the new one in. A failure
/// before the last step leaves the live bundle untouched; a failure in the
/// last step puts it back. Returns the moved-aside bundle.
fn swap_bundle(staged: &Path, dir: &Path, live: &Path) -> Result<PathBuf, String> {
    let name = live
        .file_name()
        .ok_or("bundle has no name")?
        .to_string_lossy();
    let old = dir.join(format!(".{name}.old"));
    let incoming = dir.join(format!(".{name}.new"));
    for leftover in [&old, &incoming] {
        let _ = std::fs::remove_dir_all(leftover);
    }
    if std::fs::rename(staged, &incoming).is_err() {
        // Data dir on another volume: `ditto` keeps signatures and xattrs.
        run("ditto", &[utf8(staged)?, utf8(&incoming)?])?;
    }
    std::fs::rename(live, &old).map_err(|e| format!("cannot move the running app aside: {e}"))?;
    match std::fs::rename(&incoming, live) {
        Ok(()) => Ok(old),
        Err(e) => {
            let _ = std::fs::rename(&old, live);
            let _ = std::fs::remove_dir_all(&incoming);
            Err(format!("cannot move the new app into place: {e}"))
        }
    }
}

/// Windows layout (package-windows.ps1): `Leanote.exe` next to
/// `bin\leanote.exe` + `icon.ico`. A running exe cannot be overwritten but
/// can be renamed, so the live one moves aside first and moves straight
/// back if writing the new one fails. Returns the moved-aside exe for the
/// relaunch helper to delete.
fn swap_files(dir: &Path, staged: &Path) -> Result<PathBuf, String> {
    let live = dir.join(WIN_EXE);
    let old = dir.join("Leanote.old.exe");
    let _ = std::fs::remove_file(&old); // leftover of an interrupted update
    std::fs::rename(&live, &old).map_err(|e| format!("cannot move the running exe aside: {e}"))?;
    if let Err(e) = std::fs::copy(staged.join(WIN_EXE), &live) {
        let _ = std::fs::remove_file(&live);
        let _ = std::fs::rename(&old, &live);
        return Err(format!("cannot write the new exe: {e}"));
    }
    // A CLI in use keeps its old file until the next update; not worth
    // failing the whole update over.
    copy_tree(staged, dir, &|rel| rel == Path::new(WIN_EXE));
    Ok(old)
}

/// Best-effort recursive copy; `skip` sees the path relative to `from`.
fn copy_tree(from: &Path, to: &Path, skip: &dyn Fn(&Path) -> bool) {
    let Ok(entries) = std::fs::read_dir(from) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(rel) = path.strip_prefix(from).ok() else {
            continue;
        };
        if skip(rel) {
            continue;
        }
        let dest = to.join(rel);
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::create_dir_all(&dest);
            copy_tree(&path, &dest, skip);
        } else {
            let _ = std::fs::copy(&path, &dest);
        }
    }
}

/// Unix: copy the staged file next to the live one, then rename it over
/// the live path — atomic, and a running executable keeps its old inode.
fn swap_file(staged: &Path, live: &Path) -> Result<(), String> {
    let tmp = live.with_extension("new");
    std::fs::copy(staged, &tmp).map_err(|e| format!("cannot write the update: {e}"))?;
    if let Err(e) = std::fs::rename(&tmp, live) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot replace the running file: {e}"));
    }
    Ok(())
}

/// Detached helper process: waits for this process to exit, cleans up what
/// it replaced, starts the new build. Outlives the caller.
#[derive(Debug)]
pub struct Relaunch {
    program: PathBuf,
    args: Vec<std::ffi::OsString>,
    /// Extra environment for the helper.
    env: Vec<(&'static str, std::ffi::OsString)>,
}

impl Relaunch {
    pub fn spawn(self) -> std::io::Result<()> {
        let mut cmd = std::process::Command::new(&self.program);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            cmd.args(&self.args).process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            cmd.args(&self.args).creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        Ok(())
    }
}

/// `sh` prologue: wait up to 30s for the pid in `$1` to exit.
const WAIT_FOR_EXIT: &str =
    "i=0; while kill -0 \"$1\" 2>/dev/null && [ $i -lt 150 ]; do sleep 0.2; i=$((i+1)); done; ";

/// macOS: delete the replaced bundle, then let LaunchServices open the new
/// one. Built on every host (`apply` matches all targets); only ever
/// spawned on macOS.
fn relaunch_open(pid: u32, replaced: &Path, app: &Path) -> Relaunch {
    Relaunch {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            format!("{WAIT_FOR_EXIT}rm -rf \"$2\"; /usr/bin/open \"$3\"").into(),
            "leanote-update".into(),
            pid.to_string().into(),
            replaced.as_os_str().into(),
            app.as_os_str().into(),
        ],
        env: vec![],
    }
}

/// Linux AppImage: start the replaced image detached from any terminal.
#[cfg(unix)]
fn relaunch_run(pid: u32, file: &Path) -> Relaunch {
    Relaunch {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            format!("{WAIT_FOR_EXIT}nohup \"$2\" >/dev/null 2>&1 &").into(),
            "leanote-update".into(),
            pid.to_string().into(),
            file.as_os_str().into(),
        ],
        env: vec![],
    }
}

/// Windows relaunch script, for the Windows PowerShell 5.1 every Windows
/// ships: wait for the quitting process — half a minute, then force it, it
/// was asked to quit and has already flushed its edits — drop its renamed
/// exe, start the new build. Every value arrives by environment, so no
/// quoting reaches a shell; the outcome lands in `logs/app.log`.
const WIN_RELAUNCH: &str = r#"
$oldPid = $env:LEANOTE_UPDATE_PID; $oldExe = $env:LEANOTE_UPDATE_OLD; $exe = $env:LEANOTE_UPDATE_EXE; $log = $env:LEANOTE_UPDATE_LOG
$env:LEANOTE_UPDATE_PID = $null; $env:LEANOTE_UPDATE_OLD = $null; $env:LEANOTE_UPDATE_EXE = $null; $env:LEANOTE_UPDATE_LOG = $null
$t0 = Get-Date
while (((Get-Date) - $t0).TotalSeconds -lt 30 -and (Get-Process -Id $oldPid -ErrorAction SilentlyContinue)) { Start-Sleep -Milliseconds 100 }
$forced = $false
if (Get-Process -Id $oldPid -ErrorAction SilentlyContinue) { Stop-Process -Id $oldPid -Force -ErrorAction SilentlyContinue; $forced = $true; Start-Sleep -Seconds 1 }
Remove-Item -LiteralPath $oldExe -Force -ErrorAction SilentlyContinue
try { Start-Process -FilePath $exe -ErrorAction Stop; $outcome = 'started' } catch { $outcome = 'start failed: ' + $_ }
if ($log) { Add-Content -Path $log -Encoding UTF8 -Value ('[{0}] [update] relaunch: waited {1:0} ms for pid {2}, forced: {3}, {4}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), ((Get-Date) - $t0).TotalMilliseconds, $oldPid, $forced, $outcome) }
"#;

/// Windows: the single-instance lock is released only once the old process
/// is really gone. The old helper slept two seconds and raced it — the new
/// build found the port taken, relayed "focus" to the one still exiting and
/// quit. gpui's own `cx.restart()` uses this PowerShell shape.
fn relaunch_windows(pid: u32, replaced: &Path, exe: &Path) -> Relaunch {
    let powershell = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| r"C:\Windows".into())
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    Relaunch {
        program: powershell,
        args: vec![
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-Command".into(),
            WIN_RELAUNCH.into(),
        ],
        env: vec![
            ("LEANOTE_UPDATE_PID", pid.to_string().into()),
            ("LEANOTE_UPDATE_OLD", replaced.as_os_str().into()),
            ("LEANOTE_UPDATE_EXE", exe.as_os_str().into()),
            (
                "LEANOTE_UPDATE_LOG",
                leanote_core::logging::log_path()
                    .map(PathBuf::into_os_string)
                    .unwrap_or_default(),
            ),
        ],
    }
}

/// Settings → 关于 version line: the tag, marked on anything but a release
/// build (`git describe` output or the Cargo.toml version).
pub fn version_text(lang: crate::i18n::Lang) -> String {
    if IS_RELEASE {
        VERSION.to_string()
    } else {
        format!(
            "{VERSION} · {}",
            crate::i18n::t(lang, crate::i18n::Key::DevBuild)
        )
    }
}

/// Settings → 关于: version, automatic-update switch, check / install
/// controls. The dialog rebuilds every frame and passes fresh values;
/// every click routes back through `shell.update`, like the other sections.
pub fn about_section(
    shell: &gpui_kit::Entity<crate::app_shell::AppShell>,
    lang: crate::i18n::Lang,
    dark: bool,
    auto: bool,
    status: &Status,
) -> gpui_kit::AnyElement {
    let t = |k: crate::i18n::Key| crate::i18n::t(lang, k);
    let muted = theme::muted_foreground(dark);
    let accent = theme::accent();
    let error = gpui_kit::hsla(0. / 360., 0.78, 0.46, 1.);
    let small = |text: String, color: gpui_kit::Hsla| {
        Label::new(SharedString::from(text))
            .text_size(theme::ui(11.))
            .text_color(color)
    };
    let row = |label: &'static str, control: gpui_kit::AnyElement| {
        gpui_kit::base::h_flex()
            .justify_between()
            .gap_3()
            .py_1()
            .child(Label::new(label).text_size(theme::ui(13.)))
            .child(control)
    };
    let note = |status: &Status| {
        gpui_kit::base::h_flex().gap_2().child(
            Button::new("about-notes")
                .label(t(crate::i18n::Key::UpdateNotes).to_owned())
                .ghost()
                .small()
                .on_click({
                    let url = match status {
                        Status::Available(r) | Status::Ready(r) => r.url.clone(),
                        _ => String::new(),
                    };
                    move |_, _window, cx| cx.open_url(url.as_str())
                }),
        )
    };

    let mut buttons = vec![gpui_kit::div()
        .debug_selector(|| "about-check".into())
        .child(
            Button::new("about-check")
                .label(t(crate::i18n::Key::CheckUpdate).to_owned())
                .outline()
                .small()
                .disabled(status.is_busy())
                .when(matches!(status, Status::Checking), |b| b.loading(true))
                .on_click({
                    let shell = shell.clone();
                    move |_, _window, cx| {
                        let _ = shell.update(cx, |this, cx| this.check_for_update(false, cx));
                    }
                }),
        )
        .into_any_element()];
    let line = match status {
        Status::Checking => small(t(crate::i18n::Key::CheckingUpdate).to_string(), muted),
        Status::UpToDate => small(t(crate::i18n::Key::UpToDate).to_string(), muted),
        Status::Preparing | Status::Installing => {
            small(t(crate::i18n::Key::UpdatePreparing).to_string(), muted)
        }
        Status::Failed(e) => small(format!("{}: {e}", t(crate::i18n::Key::UpdateFailed)), error),
        // Until the first chunk lands the total is unknown: no percentage.
        Status::Downloading { .. } => small(
            match status.percent() {
                Some(p) => format!("{} {p}%", t(crate::i18n::Key::UpdateDownloading)),
                None => t(crate::i18n::Key::UpdateDownloading).to_string(),
            },
            muted,
        ),
        Status::Available(rel) if installable(rel) => {
            buttons.push(
                gpui_kit::div()
                    .debug_selector(|| "about-install".into())
                    .child(
                        Button::new("about-install")
                            .label(t(crate::i18n::Key::UpdateNow).to_owned())
                            .primary()
                            .small()
                            .on_click({
                                let shell = shell.clone();
                                move |_, _window, cx| {
                                    let _ = shell
                                        .update(cx, |this, cx| this.download_update(false, cx));
                                }
                            }),
                    )
                    .into_any_element(),
            );
            buttons.push(note(status).into_any_element());
            small(
                format!("{} {}", t(crate::i18n::Key::UpdateAvailable), rel.tag),
                accent,
            )
        }
        Status::Available(rel) => {
            buttons.push(
                gpui_kit::div()
                    .debug_selector(|| "about-install".into())
                    .child(
                        Button::new("about-get")
                            .label(t(crate::i18n::Key::UpdateGetIt).to_owned())
                            .primary()
                            .small()
                            .icon(AssetIcon::ExternalLink)
                            .on_click({
                                let url = rel.url.clone();
                                move |_, _window, cx| cx.open_url(url.as_str())
                            }),
                    )
                    .into_any_element(),
            );
            buttons.push(note(status).into_any_element());
            small(
                format!(
                    "{} {} · {}",
                    t(crate::i18n::Key::UpdateAvailable),
                    rel.tag,
                    t(crate::i18n::Key::UpdateManual)
                ),
                muted,
            )
        }
        Status::Ready(rel) => {
            buttons.push(
                gpui_kit::div()
                    .debug_selector(|| "about-restart".into())
                    .child(
                        Button::new("about-restart")
                            .label(t(crate::i18n::Key::UpdateRestart).to_owned())
                            .primary()
                            .small()
                            .on_click({
                                let shell = shell.clone();
                                move |_, _window, cx| {
                                    let _ = shell.update(cx, |this, cx| this.restart_to_update(cx));
                                }
                            }),
                    )
                    .into_any_element(),
            );
            buttons.push(note(status).into_any_element());
            small(
                format!(
                    "{} {} · {}",
                    t(crate::i18n::Key::UpdateAvailable),
                    rel.tag,
                    t(crate::i18n::Key::UpdateReady)
                ),
                accent,
            )
        }
        Status::Idle => small(String::new(), muted),
    };
    let progress = status.percent().map(|p| p as f32);

    gpui_kit::base::v_flex()
        .gap_2()
        .px_1()
        .py_1()
        .w_full()
        .child(row(
            t(crate::i18n::Key::VersionLabel),
            gpui_kit::div()
                .debug_selector(|| "about-version".into())
                .child(Label::new(SharedString::from(version_text(lang))).text_size(theme::ui(13.)))
                .into_any_element(),
        ))
        .child(row(
            t(crate::i18n::Key::AutoUpdate),
            Switch::new("about-auto")
                .checked(auto)
                .on_click({
                    let shell = shell.clone();
                    move |on, _window, cx| {
                        let _ = shell.update(cx, |this, cx| this.set_auto_update(*on, cx));
                    }
                })
                .into_any_element(),
        ))
        .child(gpui_kit::base::h_flex().gap_2().children(buttons))
        .child(line)
        .when_some(progress, |el, value| {
            el.child(Progress::new("about-progress").value(value))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn tmp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("leanote-updater-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sha256(bytes: &[u8]) -> String {
        use sha2::Digest as _;
        let mut hasher = sha2::Sha256::new();
        hasher.update(bytes);
        hex(&hasher.finalize())
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// One-shot HTTP/1.1 server answering the first request with `body`;
    /// `content_length` overrides the announced size.
    fn serve(body: Vec<u8>, content_length: Option<usize>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/asset", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                content_length.unwrap_or(body.len())
            );
            stream.write_all(head.as_bytes()).unwrap();
            let _ = stream.write_all(&body);
        });
        url
    }

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(parse_version("v3.1.24"), Some((3, 1, 24)));
        assert_eq!(parse_version("3.1.24-5-g1a2b3c4-dirty"), Some((3, 1, 24)));
        assert_eq!(parse_version("1.2"), None, "needs all three numbers");
        assert_eq!(parse_version("1a2b3c"), None, "a bare hash is no version");
        assert!(is_newer("v3.1.25", "v3.1.24"));
        assert!(is_newer("v3.2.0", "v3.1.99"));
        assert!(!is_newer("v3.1.24", "v3.1.24"), "same version is not newer");
        assert!(!is_newer("v3.1.24", "v3.2.0"));
        assert!(
            !is_newer("v9.0.0", "1a2b3c"),
            "unknown current version never updates"
        );
        assert!(!is_newer("nonsense", "v3.1.24"));
    }

    #[test]
    fn asset_names_follow_the_packaging_scripts() {
        assert_eq!(
            asset_name_for("v3.1.25", "macos", "aarch64"),
            "Leanote_v3.1.25_macos_aarch64.dmg"
        );
        assert_eq!(
            asset_name_for("v3.1.25", "macos", "x86_64"),
            "Leanote_v3.1.25_macos_x86_64.dmg"
        );
        assert_eq!(
            asset_name_for("v3.1.25", "windows", "x86_64"),
            "Leanote_v3.1.25_windows_x64_portable.zip"
        );
        assert_eq!(
            asset_name_for("v3.1.25", "windows", "aarch64"),
            "Leanote_v3.1.25_windows_arm64_portable.zip"
        );
        assert_eq!(
            asset_name_for("v3.1.25", "linux", "aarch64"),
            "Leanote_v3.1.25_linux_aarch64.AppImage"
        );
    }

    #[test]
    fn release_json_picks_this_builds_artifact() {
        let json = serde_json::json!({
            "tag_name": "v3.1.25",
            "html_url": "https://github.com/stanzhai/leanote-client/releases/tag/v3.1.25",
            "assets": [
                {"name": "Leanote_v3.1.25_macos_x86_64.dmg", "browser_download_url": "u1", "size": 1, "digest": "sha256:aa"},
                {"name": "Leanote_v3.1.25_macos_aarch64.dmg", "browser_download_url": "u2", "size": 42, "digest": "sha256:bb"},
                {"name": "Leanote_v3.1.25_linux_x86_64.deb", "browser_download_url": "u3", "size": 3}
            ]
        });
        let rel = parse_release(&json, "Leanote_v3.1.25_macos_aarch64.dmg").unwrap();
        assert_eq!(rel.tag, "v3.1.25");
        assert_eq!(
            rel.url,
            "https://github.com/stanzhai/leanote-client/releases/tag/v3.1.25"
        );
        assert_eq!(
            rel.asset,
            Some(Asset {
                name: "Leanote_v3.1.25_macos_aarch64.dmg".into(),
                url: "u2".into(),
                size: 42,
                digest: Some("sha256:bb".into()),
            })
        );
        let other = parse_release(&json, "Leanote_v3.1.25_windows_x64_portable.zip").unwrap();
        assert_eq!(other.asset, None, "a missing artifact is not an error");
        assert!(
            parse_release(&serde_json::json!({}), "x").is_err(),
            "no tag, no release"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn detects_the_running_install() {
        assert_eq!(
            detect(
                Path::new("/Applications/Leanote.app/Contents/MacOS/Leanote"),
                None
            ),
            Ok(Target::MacBundle {
                dir: "/Applications".into(),
                name: "Leanote.app".into()
            })
        );
        assert_eq!(
            detect(
                Path::new("/Users/me/Apps/Notes.app/Contents/MacOS/Leanote"),
                None
            ),
            Ok(Target::MacBundle {
                dir: "/Users/me/Apps".into(),
                name: "Notes.app".into()
            }),
            "a renamed bundle keeps its name"
        );
        assert!(
            detect(Path::new("/repo/target/debug/Leanote"), None).is_err(),
            "a bare binary cannot update itself"
        );
    }

    #[test]
    fn download_streams_progress_and_checks_the_digest() {
        let dir = tmp("download");
        let body: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect(); // 3 chunks
        let url = serve(body.clone(), None);
        let mut ticks = Vec::new();
        let asset = Asset {
            name: "x.bin".into(),
            url: url.clone(),
            size: 0,
            digest: Some(format!("sha256:{}", sha256(&body))),
        };
        download(&asset, &dir.join("x.bin"), &mut |done, total| {
            ticks.push((done, total))
        })
        .unwrap();
        assert_eq!(std::fs::read(dir.join("x.bin")).unwrap(), body);
        assert!(
            !dir.join("x.part").exists(),
            "the .part file is renamed away"
        );
        assert!(
            ticks.len() >= 2,
            "progress streams while copying: {ticks:?}"
        );
        assert!(
            ticks.iter().all(|(_, total)| *total == 700_000),
            "against the announced size: {ticks:?}"
        );
        assert!(
            ticks.windows(2).all(|w| w[0].0 < w[1].0),
            "monotonic: {ticks:?}"
        );
        assert_eq!(ticks.last(), Some(&(700_000, 700_000)));

        // The server answers once per URL; every further case gets its own.
        let mut bad = asset.clone();
        bad.url = serve(body.clone(), None);
        bad.digest = Some(format!("sha256:{}", sha256(b"something else")));
        assert_eq!(
            download(&bad, &dir.join("bad.bin"), &mut |_, _| {}),
            Err("sha256 mismatch".into())
        );
        assert!(
            !dir.join("bad.bin").exists() && !dir.join("bad.part").exists(),
            "a rejected download leaves nothing behind"
        );

        let url = serve(body[..100].to_vec(), Some(body.len()));
        let mut short = asset.clone();
        short.url = url;
        // ureq reports the closed socket itself; either way nothing is kept.
        assert!(
            download(&short, &dir.join("short.bin"), &mut |_, _| {}).is_err(),
            "a cut-off body is rejected"
        );
        assert!(!dir.join("short.bin").exists() && !dir.join("short.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_unpacks_a_windows_build_and_marks_it_ready() {
        let dir = tmp("stage");
        let updates = dir.join("updates");
        write(&staged_dir(&updates, "v3.1.24").join(READY), "");
        let zip = zip_bytes(&[
            (WIN_EXE, b"new exe"),
            ("bin/leanote.exe", b"new cli"),
            ("icon.ico", b"ico"),
        ]);
        let url = serve(zip.clone(), None);
        let release = Release {
            tag: "v3.1.25".into(),
            url: String::new(),
            asset: Some(Asset {
                name: asset_name_for("v3.1.25", "windows", "x86_64"),
                url,
                size: zip.len() as u64,
                digest: Some(format!("sha256:{}", sha256(&zip))),
            }),
        };
        let install = dir.join("install");
        let target = Target::WindowsDir {
            dir: install.clone(),
        };
        let archive = asset_name_for("v3.1.25", "windows", "x86_64");
        stage(&release, &target, &updates, &mut |_, _| {}).unwrap();

        let staged = staged_dir(&updates, "v3.1.25");
        assert!(is_staged(&updates, "v3.1.25"));
        assert_eq!(std::fs::read(staged.join(WIN_EXE)).unwrap(), b"new exe");
        assert_eq!(
            std::fs::read(staged.join("bin/leanote.exe")).unwrap(),
            b"new cli"
        );
        assert!(
            !staged.join(archive).exists(),
            "the archive is dropped once unpacked"
        );
        assert!(
            !staged_dir(&updates, "v3.1.24").exists(),
            "an older staged release is dropped"
        );

        let mut broken = release.clone();
        broken.asset.as_mut().unwrap().digest = Some("sha256:00".into());
        let url = serve(zip.clone(), None);
        broken.asset.as_mut().unwrap().url = url;
        assert_eq!(
            stage(&broken, &target, &updates, &mut |_, _| {}),
            Err("sha256 mismatch".into())
        );
        assert!(
            !staged_dir(&updates, "v3.1.25").exists(),
            "a failed stage cleans up after itself"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_swaps_a_windows_install() {
        let dir = tmp("apply-win");
        let updates = dir.join("updates");
        let install = dir.join("install");
        write(&install.join(WIN_EXE), "old exe");
        write(&install.join("bin/leanote.exe"), "old cli");
        let staged = staged_dir(&updates, "v3.1.25");
        write(&staged.join(WIN_EXE), "new exe");
        write(&staged.join("bin/leanote.exe"), "new cli");
        write(&staged.join(READY), "");
        assert!(
            apply("v3.1.25", &updates).is_err(),
            "only a release build replaces itself"
        );

        // The real flow resolves the install from the running exe; exercise the swap directly.
        let old = swap_files(&install, &staged).unwrap();
        assert_eq!(old, install.join("Leanote.old.exe"));
        assert_eq!(
            std::fs::read(&old).unwrap(),
            b"old exe",
            "the running exe is moved aside, not overwritten"
        );
        assert_eq!(std::fs::read(install.join(WIN_EXE)).unwrap(), b"new exe");
        assert_eq!(
            std::fs::read(install.join("bin/leanote.exe")).unwrap(),
            b"new cli"
        );

        write(&staged.join(WIN_EXE), "newer exe");
        let _ = std::fs::remove_file(staged.join("bin/leanote.exe"));
        swap_files(&install, &staged).unwrap();
        assert_eq!(
            std::fs::read(install.join("bin/leanote.exe")).unwrap(),
            b"new cli",
            "a payload without the CLI keeps the installed one"
        );

        let empty = dir.join("empty-payload");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(
            swap_files(&install, &empty).is_err(),
            "no new exe in the payload"
        );
        assert_eq!(
            std::fs::read(install.join(WIN_EXE)).unwrap(),
            b"newer exe",
            "a failed swap leaves the live exe in place"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apply_swaps_a_mac_bundle() {
        let dir = tmp("apply-mac");
        let apps = dir.join("Applications");
        let staged = dir.join("updates/v3.1.25");
        write(&apps.join("Leanote.app/Contents/MacOS/Leanote"), "old");
        write(&staged.join("Leanote.app/Contents/MacOS/Leanote"), "new");

        let read =
            |app: &Path| std::fs::read_to_string(app.join("Contents/MacOS/Leanote")).unwrap();
        let live = apps.join("Leanote.app");
        let old = swap_bundle(&staged.join(MAC_APP), &apps, &live).unwrap();
        assert_eq!(old, apps.join(".Leanote.app.old"));
        assert_eq!(read(&live), "new", "the staged bundle took the live name");
        assert_eq!(
            read(&old),
            "old",
            "the running bundle is moved aside, not overwritten"
        );
        assert!(
            !staged.join(MAC_APP).exists(),
            "the staged bundle moved out"
        );

        assert!(
            swap_bundle(&staged.join(MAC_APP), &apps, &live).is_err(),
            "nothing staged anymore"
        );
        assert_eq!(
            read(&live),
            "new",
            "a failed swap leaves the live bundle alone"
        );

        let relaunch = relaunch_open(4242, &old, &live);
        assert_eq!(relaunch.program, PathBuf::from("/bin/sh"));
        // `$1` pid, `$2` replaced bundle, `$3` the app to open.
        assert_eq!(
            &relaunch.args[3..],
            &[
                std::ffi::OsString::from("4242"),
                old.as_os_str().into(),
                live.as_os_str().into()
            ][..]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn appimage_swap_replaces_the_file_atomically() {
        let dir = tmp("swap-file");
        let live = dir.join("Leanote.AppImage");
        let staged = dir.join("updates/v3.1.25/Leanote_v3.1.25_linux.AppImage");
        write(&live, "old");
        write(&staged, "new");
        set_exec(&staged).unwrap();
        swap_file(&staged, &live).unwrap();
        assert_eq!(std::fs::read_to_string(&live).unwrap(), "new");
        use std::os::unix::fs::PermissionsExt as _;
        assert!(
            std::fs::metadata(&live).unwrap().permissions().mode() & 0o111 != 0,
            "the AppImage stays executable"
        );
        assert!(
            !dir.join("Leanote.new").exists(),
            "no sibling temp file is left behind"
        );
        std::fs::set_permissions(&live, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(swap_file(&dir.join("missing"), &live).is_err());
        assert_eq!(
            std::fs::read_to_string(&live).unwrap(),
            "new",
            "a failed swap leaves the live file alone"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_percent_is_the_bar_scale() {
        // The kit's `Progress::value` is 0..=100: a 0..1 ratio filled the
        // bar to 1% while the label read 100.
        let downloading = Status::Downloading {
            done: 350_000,
            total: 700_000,
        };
        assert_eq!(downloading.percent(), Some(50));
        assert_eq!(
            Status::Downloading { done: 7, total: 7 }.percent(),
            Some(100)
        );
        assert_eq!(
            Status::Downloading { done: 0, total: 0 }.percent(),
            None,
            "unknown size: no percentage"
        );
        assert_eq!(Status::UpToDate.percent(), None);
    }

    #[test]
    fn windows_relaunch_hands_the_helper_its_targets() {
        let relaunch = relaunch_windows(
            4242,
            Path::new(r"C:\Apps\Leanote.old.exe"),
            Path::new(r"C:\Apps\Leanote.exe"),
        );
        assert!(relaunch
            .program
            .to_string_lossy()
            .ends_with(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
        let args: Vec<_> = relaunch
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            &args[..],
            ["-NoProfile", "-NonInteractive", "-Command", WIN_RELAUNCH]
        );
        let env: std::collections::BTreeMap<_, _> = relaunch
            .env
            .iter()
            .map(|(k, v)| (*k, v.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(env["LEANOTE_UPDATE_PID"], "4242");
        assert_eq!(env["LEANOTE_UPDATE_OLD"], r"C:\Apps\Leanote.old.exe");
        assert_eq!(env["LEANOTE_UPDATE_EXE"], r"C:\Apps\Leanote.exe");
    }

    #[test]
    fn mirrors_only_stand_in_for_a_verified_download() {
        let url = "https://github.com/stanzhai/leanote-client/releases/download/v3/x.dmg";
        assert_eq!(
            crate::fonts::download_candidates(url, false),
            vec![url],
            "no digest → GitHub only"
        );
        let mirrored = crate::fonts::download_candidates(url, true);
        assert_eq!(mirrored.len(), 1 + crate::fonts::GITHUB_MIRRORS.len());
        assert_eq!(mirrored[0], url, "GitHub stays first");
        assert!(
            mirrored[1..].iter().all(|u| u.ends_with(url)),
            "a mirror prefixes the same URL"
        );
        let local = "http://127.0.0.1:9/asset";
        assert_eq!(
            crate::fonts::download_candidates(local, true),
            vec![local],
            "anything but a GitHub URL is fetched as is"
        );
    }
    #[test]
    fn clean_staged_keeps_only_the_named_release() {
        let dir = tmp("clean");
        write(&staged_dir(&dir, "v3.1.24").join(READY), "");
        write(&staged_dir(&dir, "v3.1.25").join(READY), "");
        clean_staged(&dir, Some("v3.1.25"));
        assert!(!staged_dir(&dir, "v3.1.24").exists());
        assert!(is_staged(&dir, "v3.1.25"));
        discard_staged(&dir, "v3.1.25");
        assert!(!is_staged(&dir, "v3.1.25"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_line_shows_the_baked_tag() {
        assert!(!VERSION.is_empty());
        let text = version_text(crate::i18n::Lang::En);
        assert!(text.starts_with(VERSION), "{text}");
        assert_eq!(text.contains("dev build"), !IS_RELEASE);
    }

    /// Real channel, top to bottom: GitHub API → digest → DMG → hdiutil →
    /// `codesign`. Needs network and a published macOS release.
    #[test]
    #[ignore = "needs network and a published macOS release"]
    #[cfg(target_os = "macos")]
    fn stage_real_release_from_github() {
        let dir = tmp("real");
        let release = fetch_latest().expect("GitHub reachable");
        let asset = release
            .asset
            .as_ref()
            .expect("macOS artifact in the release");
        eprintln!("staging {} ({} bytes)", asset.name, asset.size);
        let target = Target::MacBundle {
            dir: dir.clone(),
            name: MAC_APP.into(),
        };
        stage(&release, &target, &dir.join("updates"), &mut |_, _| {}).expect("stage");
        assert!(is_staged(&dir.join("updates"), &release.tag));
        eprintln!(
            "staged {}",
            staged_dir(&dir.join("updates"), &release.tag).display()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
