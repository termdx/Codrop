//! `codrop upgrade`: update the binary that the `codrop` command actually runs.
//!
//! Machines often have more than one codrop: say `brew install` first, then `cargo install` later.
//! Upgrading through a different channel than the one `PATH` resolves to leaves `codrop` pointing
//! at the stale copy. So this resolves `codrop` the way the shell does (first hit on `PATH`),
//! works out how *that* binary was installed, and upgrades it through the same channel:
//!
//! * Homebrew (`…/Cellar/codrop/<ver>/bin/codrop`) → `brew upgrade termdx/tap/codrop`
//! * `cargo install` (in `$CARGO_HOME/bin` and tracked in `.crates2.json`) → `cargo install codrop`
//! * anything else (the shell installer, a copied binary) → download the release tarball for this
//!   platform, verify its sha256, and atomically swap it in over the old file.
//!
//! Other copies further down `PATH` are listed as shadowed, with how to remove them.

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

const REPO: &str = "termdx/Codrop";
const TAP_FORMULA: &str = "termdx/tap/codrop";
const CRATE: &str = "codrop";
const BIN: &str = "codrop";

/// How a codrop binary got onto this machine — which decides how to upgrade it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Homebrew,
    Cargo,
    /// Release tarball: cargo-dist's shell installer, or a binary copied into place by hand.
    Release,
    /// A `cargo build` output inside a checkout's `target/`.
    DevBuild,
}

impl Method {
    fn label(self) -> &'static str {
        match self {
            Method::Homebrew => "Homebrew",
            Method::Cargo => "cargo install",
            Method::Release => "release binary",
            Method::DevBuild => "dev build",
        }
    }

    fn remove_hint(self, path: &Path) -> String {
        match self {
            Method::Homebrew => format!("brew uninstall {TAP_FORMULA}"),
            Method::Cargo => format!("cargo uninstall {CRATE}"),
            Method::Release | Method::DevBuild => format!("rm {}", path.display()),
        }
    }
}

/// One codrop binary found on `PATH`.
#[derive(Debug)]
struct Install {
    /// Where `PATH` finds it (often a symlink, e.g. Homebrew's `bin/`).
    path: PathBuf,
    /// The real file behind `path`.
    real: PathBuf,
    method: Method,
    version: Option<Version>,
}

impl Install {
    fn describe(&self) -> String {
        let version = self
            .version
            .map_or_else(|| "unknown version".to_string(), |v| format!("v{v}"));
        let real = if self.real == self.path {
            String::new()
        } else {
            format!(" → {}", self.real.display())
        };
        format!(
            "{}{real} ({}, {version})",
            self.path.display(),
            self.method.label()
        )
    }
}

/// Inputs from the environment, gathered once so detection is testable.
struct Env {
    path: Option<OsString>,
    cargo_home: Option<PathBuf>,
    config_home: Option<PathBuf>,
}

impl Env {
    fn current() -> Self {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from);
        let var = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Env {
            path: std::env::var_os("PATH"),
            cargo_home: var("CARGO_HOME").or_else(|| home.as_ref().map(|h| h.join(".cargo"))),
            config_home: var("XDG_CONFIG_HOME")
                .or_else(|| home.as_ref().map(|h| h.join(".config"))),
        }
    }

    /// `$CARGO_HOME/bin`, canonicalized so it compares equal to canonical binary paths.
    fn cargo_bin(&self) -> Option<PathBuf> {
        let bin = self.cargo_home.as_ref()?.join("bin");
        Some(bin.canonicalize().unwrap_or(bin))
    }

    /// True if `cargo install` has a record of installing codrop into `$CARGO_HOME`. The shell
    /// installer also drops binaries into `$CARGO_HOME/bin`, so the location alone is ambiguous.
    fn cargo_tracks_codrop(&self) -> bool {
        let Some(home) = &self.cargo_home else {
            return false;
        };
        let Ok(text) = std::fs::read_to_string(home.join(".crates2.json")) else {
            return false;
        };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
            return false;
        };
        json.get("installs")
            .and_then(|i| i.as_object())
            .is_some_and(|installs| installs.keys().any(|k| k.starts_with(&format!("{CRATE} "))))
    }
}

/// Every distinct `name` executable on `path`, in lookup order (the first is what the shell runs).
/// Entries that resolve to the same real file (e.g. Homebrew's `bin/` and `opt/…/bin/`) collapse
/// into the first.
fn which_all(path: Option<&OsString>, name: &str) -> Vec<(PathBuf, PathBuf)> {
    let mut found: Vec<(PathBuf, PathBuf)> = Vec::new();
    let Some(path) = path else {
        return found;
    };
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if !is_executable(&candidate) {
            continue;
        }
        let real = candidate
            .canonicalize()
            .unwrap_or_else(|_| candidate.clone());
        if !found.iter().any(|(_, r)| *r == real) {
            found.push((candidate, real));
        }
    }
    found
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Work out how the binary at `real` (a canonical path) was installed.
fn classify(real: &Path, cargo_bin: Option<&Path>, cargo_tracked: bool) -> Method {
    let parts: Vec<String> = real
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let has_pair = |a: &str, b: &[&str]| {
        parts
            .windows(2)
            .any(|w| w[0] == a && b.contains(&w[1].as_str()))
    };
    if has_pair("Cellar", &[CRATE]) {
        Method::Homebrew
    } else if has_pair("target", &["debug", "release"]) {
        Method::DevBuild
    } else if cargo_tracked && cargo_bin.is_some() && real.parent() == cargo_bin {
        Method::Cargo
    } else {
        Method::Release
    }
}

/// A plain `major.minor.patch` version (pre-release suffixes are ignored).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u64, u64, u64);

impl Version {
    fn parse(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches('v');
        let core = s.split(['-', '+']).next()?;
        let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
        let v = Version(it.next()??, it.next()??, it.next()??);
        it.next().is_none().then_some(v)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Ask a codrop binary for its version (`codrop --version` prints `codrop X.Y.Z`).
fn version_of(bin: &Path) -> Option<Version> {
    let out = Command::new(bin).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let word = text.split_whitespace().nth(1)?;
    Version::parse(word)
}

fn find_installs(env: &Env) -> Vec<Install> {
    let cargo_bin = env.cargo_bin();
    let tracked = env.cargo_tracks_codrop();
    which_all(env.path.as_ref(), BIN)
        .into_iter()
        .map(|(path, real)| Install {
            method: classify(&real, cargo_bin.as_deref(), tracked),
            version: version_of(&real),
            path,
            real,
        })
        .collect()
}

/// `codrop upgrade [--check]`.
pub fn upgrade_cmd(args: &[String]) -> Result<()> {
    let mut check_only = false;
    for arg in args.iter().skip(2) {
        match arg.as_str() {
            "--check" | "-n" => check_only = true,
            other => bail!("upgrade: unknown option '{other}' (try `codrop upgrade --check`)"),
        }
    }

    let env = Env::current();
    let mut installs = find_installs(&env);
    if installs.is_empty() {
        // Not on PATH at all (e.g. run by absolute path): upgrade the binary that's running.
        let exe = std::env::current_exe().context("finding the running codrop binary")?;
        let real = exe.canonicalize().unwrap_or_else(|_| exe.clone());
        installs.push(Install {
            method: classify(&real, env.cargo_bin().as_deref(), env.cargo_tracks_codrop()),
            version: Version::parse(env!("CARGO_PKG_VERSION")),
            path: exe,
            real,
        });
        println!("codrop: no `codrop` on PATH — upgrading the running binary instead");
    }
    let target = &installs[0];
    println!("codrop: `codrop` runs {}", target.describe());

    if target.method == Method::DevBuild {
        print_shadowed(&installs);
        bail!(
            "that's a development build — update it with `git pull && cargo build --release` \
             in its checkout"
        );
    }

    let latest = match target.method {
        Method::Cargo => latest_on_crates_io(),
        _ => latest_on_github(),
    }
    .context("checking for the latest codrop release")?;

    let up_to_date = target.version.is_some_and(|v| v >= latest);
    if up_to_date {
        println!("codrop: already up to date (latest is v{latest})");
    } else if check_only {
        println!("codrop: v{latest} is available — run `codrop upgrade` to install it");
    } else {
        println!(
            "codrop: upgrading to v{latest} via {}…",
            target.method.label()
        );
        match target.method {
            Method::Homebrew => upgrade_homebrew(&target.real)?,
            Method::Cargo => upgrade_cargo(&target.real)?,
            Method::Release => upgrade_release(&env, &target.real, latest)?,
            Method::DevBuild => unreachable!("handled above"),
        }
        verify(&env, target.method, latest);
        warn_running_daemons();
    }
    print_shadowed(&installs);
    Ok(())
}

/// After upgrading, re-resolve `codrop` on PATH and confirm it's the new version.
fn verify(env: &Env, method: Method, latest: Version) {
    let now = which_all(env.path.as_ref(), BIN)
        .into_iter()
        .next()
        .map(|(_, real)| real)
        .or_else(|| std::env::current_exe().ok());
    match now.as_deref().and_then(version_of) {
        Some(v) if v >= latest => println!("codrop: ✓ `codrop` is now v{v}"),
        // GitHub Releases is updated before the Homebrew tap, so brew can lag a release.
        Some(v) if method == Method::Homebrew => eprintln!(
            "codrop: the Homebrew tap doesn't have v{latest} yet (still v{v}) — try again in a few \
             minutes"
        ),
        Some(v) => eprintln!(
            "codrop: warning: `codrop` still reports v{v} (expected v{latest}) — run `which -a codrop` \
             to see which copy your shell picks"
        ),
        None => eprintln!("codrop: warning: couldn't run the upgraded binary to check its version"),
    }
}

fn print_shadowed(installs: &[Install]) {
    let hidden = &installs[1.min(installs.len())..];
    if hidden.is_empty() {
        return;
    }
    println!(
        "\ncodrop: {} other cop{} on PATH, hidden behind the one above:",
        hidden.len(),
        if hidden.len() == 1 { "y" } else { "ies" }
    );
    for install in hidden {
        println!("    {}", install.describe());
        println!(
            "        remove it with: {}",
            install.method.remove_hint(&install.path)
        );
    }
}

/// Daemons keep running the binary they started from until restarted.
fn warn_running_daemons() {
    let Ok(out) = Command::new("pgrep").args(["-x", BIN]).output() else {
        return;
    };
    let me = std::process::id();
    let others = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .filter_map(|p| p.parse::<u32>().ok())
        .filter(|&p| p != me)
        .count();
    if others > 0 {
        println!(
            "codrop: note: {others} codrop process{} still running the old version — restart \
             daemons with `codrop stop <dir>` then `codrop run <dir> -d`",
            if others == 1 { " is" } else { "es are" }
        );
    }
}

/// `brew upgrade`, after refreshing the tap: brew only auto-updates taps every 24h, so a fresh
/// release might not be visible to it yet.
fn upgrade_homebrew(real: &Path) -> Result<()> {
    // `<prefix>/Cellar/codrop/<ver>/bin/codrop` → `<prefix>/bin/brew`, so we drive the same brew
    // that owns this install even if another one is first on PATH.
    let brew = real
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "Cellar"))
        .and_then(Path::parent)
        .map(|prefix| prefix.join("bin/brew"))
        .filter(|b| b.is_file())
        .unwrap_or_else(|| PathBuf::from("brew"));
    if !run(Command::new(&brew).args(["update", "--quiet"]))? {
        eprintln!("codrop: warning: `brew update` failed; trying the upgrade anyway");
    }
    let ok = run(Command::new(&brew)
        .args(["upgrade", TAP_FORMULA])
        .env("HOMEBREW_NO_AUTO_UPDATE", "1"))?;
    if !ok {
        bail!("`brew upgrade {TAP_FORMULA}` failed");
    }
    Ok(())
}

/// `cargo install codrop`, into the same root the old binary lives in.
fn upgrade_cargo(real: &Path) -> Result<()> {
    let root = real
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| anyhow!("unexpected cargo install path {}", real.display()))?;
    let ok = run(Command::new("cargo")
        .args(["install", CRATE, "--locked", "--root"])
        .arg(root))
    .context("running cargo (is it installed?)")?;
    if !ok {
        bail!("`cargo install {CRATE}` failed");
    }
    Ok(())
}

/// Download the release tarball for this platform, check its sha256, and swap the binary in.
fn upgrade_release(env: &Env, real: &Path, latest: Version) -> Result<()> {
    let triple = release_target().ok_or_else(|| {
        anyhow!(
            "no prebuilt codrop for {}-{} — install from source with `cargo install {CRATE}`",
            std::env::consts::ARCH,
            std::env::consts::OS
        )
    })?;
    let asset = format!("{BIN}-{triple}.tar.xz");
    let base = format!("https://github.com/{REPO}/releases/download/v{latest}");

    let work = std::env::temp_dir().join(format!("codrop-upgrade-{}", std::process::id()));
    std::fs::create_dir_all(&work)?;
    let result = (|| {
        let tarball = work.join(&asset);
        download(&format!("{base}/{asset}"), &tarball)?;
        let sums = fetch_text(&format!("{base}/{asset}.sha256"))?;
        let want = sums
            .split_whitespace()
            .next()
            .ok_or_else(|| anyhow!("empty checksum file for {asset}"))?;
        verify_sha256(&std::fs::read(&tarball)?, want)
            .with_context(|| format!("verifying {asset}"))?;

        let unpacked = work.join("unpacked");
        std::fs::create_dir_all(&unpacked)?;
        let ok = Command::new("tar")
            .arg("xf")
            .arg(&tarball)
            .args(["--strip-components", "1", "-C"])
            .arg(&unpacked)
            .status()
            .context("running tar")?
            .success();
        if !ok {
            bail!("couldn't unpack {asset}");
        }
        let new_bin = unpacked.join(BIN);
        match version_of(&new_bin) {
            Some(v) if v == latest => {}
            other => bail!(
                "the downloaded binary reports {:?}, expected v{latest} — not installing it",
                other.map(|v| v.to_string())
            ),
        }
        replace_binary(real, &new_bin)?;
        update_receipt(env, real, latest);
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// This machine's cargo-dist target triple, if releases are built for it.
fn release_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        ("linux", "x86_64") => Some("x86_64-unknown-linux-gnu"),
        _ => None,
    }
}

fn verify_sha256(data: &[u8], want_hex: &str) -> Result<()> {
    let got: String = Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if got.eq_ignore_ascii_case(want_hex.trim()) {
        Ok(())
    } else {
        bail!("sha256 mismatch: expected {want_hex}, got {got}")
    }
}

/// Atomically replace `target` with `new_bin`: copy next to it, then rename over it. Never
/// writes into the old file — a running daemon may have it mapped ("text file busy" on Linux).
fn replace_binary(target: &Path, new_bin: &Path) -> Result<()> {
    let dir = target
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", target.display()))?;
    let staged = dir.join(format!(".{BIN}-upgrade-{}", std::process::id()));
    let permission_hint = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            anyhow!(
                "no permission to write {} — rerun as `sudo codrop upgrade`",
                dir.display()
            )
        } else {
            anyhow!(e).context(format!("writing into {}", dir.display()))
        }
    };
    std::fs::copy(new_bin, &staged).map_err(permission_hint)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    }
    if let Err(e) = std::fs::rename(&staged, target) {
        let _ = std::fs::remove_file(&staged);
        return Err(permission_hint(e));
    }
    Ok(())
}

/// Keep cargo-dist's install receipt in step, if it describes this install.
fn update_receipt(env: &Env, real: &Path, version: Version) {
    let Some(config) = &env.config_home else {
        return;
    };
    let path = config.join(BIN).join(format!("{BIN}-receipt.json"));
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(mut receipt) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let Some(prefix) = receipt.get("install_prefix").and_then(|p| p.as_str()) else {
        return;
    };
    let prefix = PathBuf::from(prefix);
    let prefix = prefix.canonicalize().unwrap_or(prefix);
    let dir = real.parent();
    if dir != Some(prefix.as_path()) && dir != Some(prefix.join("bin").as_path()) {
        return;
    }
    receipt["version"] = serde_json::Value::String(version.to_string());
    if let Ok(text) = serde_json::to_string(&receipt) {
        let _ = std::fs::write(&path, text);
    }
}

fn user_agent() -> String {
    format!(
        "codrop/{} (+https://github.com/{REPO})",
        env!("CARGO_PKG_VERSION")
    )
}

fn curl() -> Command {
    let mut cmd = Command::new("curl");
    cmd.args(["-fsSL", "--proto", "=https", "--tlsv1.2", "-A"])
        .arg(user_agent());
    cmd
}

fn fetch_text(url: &str) -> Result<String> {
    let out = curl()
        .arg(url)
        .output()
        .context("running curl (is it installed?)")?;
    if !out.status.success() {
        bail!(
            "fetching {url} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn download(url: &str, to: &Path) -> Result<()> {
    let ok = curl()
        .arg("-o")
        .arg(to)
        .arg(url)
        .status()
        .context("running curl (is it installed?)")?
        .success();
    if !ok {
        bail!("downloading {url} failed");
    }
    Ok(())
}

fn latest_on_github() -> Result<Version> {
    let body = fetch_text(&format!(
        "https://api.github.com/repos/{REPO}/releases/latest"
    ))?;
    let json: serde_json::Value = serde_json::from_str(&body)?;
    json.get("tag_name")
        .and_then(|t| t.as_str())
        .and_then(Version::parse)
        .ok_or_else(|| anyhow!("no release tag in GitHub's reply"))
}

fn latest_on_crates_io() -> Result<Version> {
    let body = fetch_text(&format!("https://crates.io/api/v1/crates/{CRATE}"))?;
    let json: serde_json::Value = serde_json::from_str(&body)?;
    json.pointer("/crate/max_stable_version")
        .and_then(|v| v.as_str())
        .and_then(Version::parse)
        .ok_or_else(|| anyhow!("no version in crates.io's reply"))
}

/// Run a command with the terminal attached (so brew/cargo show their own progress).
fn run(cmd: &mut Command) -> Result<bool> {
    Ok(cmd.status()?.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_and_order() {
        assert_eq!(Version::parse("0.2.0"), Some(Version(0, 2, 0)));
        assert_eq!(Version::parse("v1.10.3"), Some(Version(1, 10, 3)));
        assert_eq!(Version::parse("0.3.0-rc.1"), Some(Version(0, 3, 0)));
        assert_eq!(Version::parse("0.2"), None);
        assert_eq!(Version::parse("0.2.0.1"), None);
        assert_eq!(Version::parse("latest"), None);
        assert!(Version(0, 10, 0) > Version(0, 9, 9));
        assert!(Version(1, 0, 0) > Version(0, 99, 99));
    }

    #[test]
    fn classifies_install_methods() {
        let cargo_bin = Path::new("/home/u/.cargo/bin");
        let classify_at = |p: &str, tracked| classify(Path::new(p), Some(cargo_bin), tracked);
        assert_eq!(
            classify_at("/opt/homebrew/Cellar/codrop/0.2.0/bin/codrop", false),
            Method::Homebrew
        );
        assert_eq!(
            classify_at(
                "/home/linuxbrew/.linuxbrew/Cellar/codrop/0.2.0/bin/codrop",
                true
            ),
            Method::Homebrew
        );
        assert_eq!(
            classify_at("/home/u/.cargo/bin/codrop", true),
            Method::Cargo
        );
        // Same folder, but cargo never installed it: the shell installer put it there.
        assert_eq!(
            classify_at("/home/u/.cargo/bin/codrop", false),
            Method::Release
        );
        assert_eq!(classify_at("/usr/local/bin/codrop", true), Method::Release);
        assert_eq!(
            classify_at("/home/u/src/Codrop/target/release/codrop", true),
            Method::DevBuild
        );
        assert_eq!(
            classify_at("/home/u/src/Codrop/target/debug/codrop", false),
            Method::DevBuild
        );
    }

    #[cfg(unix)]
    fn fake_bin(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(BIN);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn which_all_lists_path_order_and_dedupes_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let cellar = root.join("Cellar/codrop/0.2.0/bin");
        let real = fake_bin(&cellar, "echo codrop 0.2.0");
        let brew_bin = root.join("brew/bin");
        let opt_bin = root.join("brew/opt/codrop/bin");
        for d in [&brew_bin, &opt_bin] {
            std::fs::create_dir_all(d).unwrap();
            std::os::unix::fs::symlink(&real, d.join(BIN)).unwrap();
        }
        let cargo = fake_bin(&root.join("cargo/bin"), "echo codrop 0.3.0");
        // Not executable → skipped.
        let noexec = root.join("noexec");
        std::fs::create_dir_all(&noexec).unwrap();
        std::fs::write(noexec.join(BIN), "").unwrap();

        let path =
            std::env::join_paths([&noexec, &brew_bin, &opt_bin, &root.join("cargo/bin")]).unwrap();
        let found = which_all(Some(&path), BIN);
        assert_eq!(
            found,
            vec![(brew_bin.join(BIN), real.clone()), (cargo.clone(), cargo)]
        );
        assert_eq!(version_of(&found[0].1), Some(Version(0, 2, 0)));
        assert_eq!(version_of(&found[1].1), Some(Version(0, 3, 0)));
    }

    #[test]
    fn cargo_tracking_reads_crates2_json() {
        let tmp = tempfile::tempdir().unwrap();
        let env = Env {
            path: None,
            cargo_home: Some(tmp.path().to_path_buf()),
            config_home: None,
        };
        assert!(!env.cargo_tracks_codrop());
        std::fs::write(
            tmp.path().join(".crates2.json"),
            r#"{"installs":{"codrop-other 1.0.0 (registry+x)":{},"ripgrep 14.0.0 (registry+x)":{}}}"#,
        )
        .unwrap();
        assert!(!env.cargo_tracks_codrop());
        std::fs::write(
            tmp.path().join(".crates2.json"),
            r#"{"installs":{"codrop 0.2.0 (registry+https://github.com/rust-lang/crates.io-index)":{}}}"#,
        )
        .unwrap();
        assert!(env.cargo_tracks_codrop());
    }

    #[test]
    fn sha256_check() {
        // sha256("abc")
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_sha256(b"abc", abc).is_ok());
        assert!(verify_sha256(b"abc", &abc.to_uppercase()).is_ok());
        assert!(verify_sha256(b"abd", abc).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn replace_binary_swaps_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let old = fake_bin(&tmp.path().join("bin"), "echo codrop 0.1.0");
        let new = fake_bin(&tmp.path().join("new"), "echo codrop 0.2.0");
        replace_binary(&old, &new).unwrap();
        assert_eq!(version_of(&old), Some(Version(0, 2, 0)));
        // Nothing staged is left behind.
        let leftovers: Vec<_> = std::fs::read_dir(tmp.path().join("bin"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, vec![OsString::from(BIN)]);
    }

    #[test]
    fn receipt_version_follows_the_upgrade() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let receipt_dir = root.join("config/codrop");
        std::fs::create_dir_all(&receipt_dir).unwrap();
        let receipt = receipt_dir.join("codrop-receipt.json");
        let body = |prefix: &Path| {
            format!(
                r#"{{"install_prefix":"{}","version":"0.1.0","binaries":["codrop"]}}"#,
                prefix.display()
            )
        };
        let env = Env {
            path: None,
            cargo_home: None,
            config_home: Some(root.join("config")),
        };
        let prefix = root.join("cargo");
        std::fs::create_dir_all(prefix.join("bin")).unwrap();

        // A receipt for some other location is left alone.
        std::fs::write(&receipt, body(&root.join("elsewhere"))).unwrap();
        update_receipt(&env, &prefix.join("bin/codrop"), Version(0, 2, 1));
        assert!(std::fs::read_to_string(&receipt)
            .unwrap()
            .contains(r#""version":"0.1.0""#));

        std::fs::write(&receipt, body(&prefix)).unwrap();
        update_receipt(&env, &prefix.join("bin/codrop"), Version(0, 2, 1));
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&receipt).unwrap()).unwrap();
        assert_eq!(json["version"], "0.2.1");
        assert_eq!(json["binaries"][0], "codrop");
    }
}
