fn main() {
    // winresource embeds the icon into the exe on Windows. The crate is a
    // windows-only build-dependency (see Cargo.toml), so the call is
    // cfg-gated to match; cross-checks from other hosts skip it entirely.
    println!("cargo:rerun-if-changed=../../packaging/icon.ico");
    #[cfg(all(target_os = "windows", target_env = "msvc"))]
    {
        // concat! only takes literals; env! expands to one, so bake the
        // full path per call instead of building it at runtime.
        let mut res = winresource::WindowsResource::new();
        res.set_icon(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packaging/icon.ico"
        ));
        // No set_manifest_file here: gpui's default `windows-manifest`
        // feature already links an RT_MANIFEST (PerMonitorV2 DPI et al via
        // gpui.lib); a second one from this .res is CVT1100 duplicate
        // resource at link time.
        res.compile().unwrap();
    }
    bake_version();
}

/// Version for Settings → 关于 and the self-updater (updater.rs). CI passes
/// `VERSION=<tag>` (release.yml); a local checkout falls back to `git
/// describe`, then to the Cargo.toml workspace version, which is never
/// bumped per release. Only a `vX.Y.Z` tag counts as a release build —
/// anything else may find a newer release but never replaces itself.
fn bake_version() {
    let tag = std::env::var("VERSION").ok().filter(|v| {
        v.strip_prefix('v')
            .is_some_and(|rest| parse_version(rest).is_some())
    });
    let version = tag.clone().unwrap_or_else(|| {
        std::process::Command::new("git")
            .args([
                "describe", "--tags", "--always", "--dirty", "--match", "v[0-9]*",
            ])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
    });
    println!("cargo:rustc-env=LEANOTE_VERSION={version}");
    // Presence (not value) is what `IS_RELEASE` tests: a const cannot
    // compare strings.
    if tag.is_some() {
        println!("cargo:rustc-env=LEANOTE_RELEASE=1");
    }
    println!("cargo:rerun-if-env-changed=VERSION");
}

fn parse_version(s: &str) -> Option<()> {
    let mut parts = s.split('.');
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    (numeric(parts.next()?)
        && numeric(parts.next()?)
        && numeric(parts.next()?)
        && parts.next().is_none())
    .then_some(())
}
