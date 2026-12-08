use crate::config;
use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use indicatif::{ProgressBar, ProgressStyle};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tar::Archive;

pub const REPO_SLUG: &str = "decocereus/kalam";
const LATEST_RELEASE_API: &str = "https://api.github.com/repos/decocereus/kalam/releases/latest";
const CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Serialize, Deserialize)]
struct UpdateCache {
    checked_at_epoch: u64,
    latest_version: String,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Checks for a newer release at most once every 24h (using a short timeout so
/// slow or offline networks never block the CLI) and prints a one-line notice
/// to stderr if an update is available.
pub fn maybe_notify() {
    if std::env::var("KALAM_NO_UPDATE_CHECK")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return;
    }

    let now = now_epoch();
    let cache_path = match config::update_cache_path() {
        Ok(p) => p,
        Err(_) => return,
    };

    if let Ok(raw) = fs::read_to_string(&cache_path)
        && let Ok(cached) = serde_json::from_str::<UpdateCache>(&raw)
        && now.saturating_sub(cached.checked_at_epoch) < CHECK_INTERVAL_SECS
    {
        if is_newer(&cached.latest_version, current_version()) {
            print_update_notice(&cached.latest_version);
        }
        return;
    }

    let Ok(release) = fetch_latest_release(Duration::from_secs(2)) else {
        return;
    };
    let latest = normalize_version(&release.tag_name).to_string();
    let _ = save_cache(&cache_path, now, &latest);

    if is_newer(&latest, current_version()) {
        print_update_notice(&latest);
    }
}

pub fn run_update(check_only: bool) -> Result<()> {
    let release = fetch_latest_release(Duration::from_secs(15)).with_context(|| {
        format!("failed to fetch latest release from https://github.com/{REPO_SLUG}/releases")
    })?;

    let latest = normalize_version(&release.tag_name).to_string();
    let current = current_version();

    if let Ok(cache_path) = config::update_cache_path() {
        let _ = save_cache(&cache_path, now_epoch(), &latest);
    }

    if !is_newer(&latest, current) {
        eprintln!("kalam v{current} is already up to date (latest: v{latest}).");
        return Ok(());
    }

    if check_only {
        eprintln!("Update available: kalam v{current} -> v{latest}");
        eprintln!("Run `kalam update` to install it.");
        return Ok(());
    }

    let target = release_target_triple().context(
        "prebuilt binaries are only published for macOS (arm64/x64) and Linux (x64/arm64); upgrade via `cargo install --git https://github.com/decocereus/kalam --force`",
    )?;
    let asset_name = format!("kalam-{target}.tar.gz");
    let Some(asset) = release.assets.iter().find(|a| a.name == asset_name) else {
        anyhow::bail!(
            "release v{latest} does not have asset `{asset_name}` yet. Try again shortly or upgrade from source:\n  cargo install --git https://github.com/{REPO_SLUG} --force"
        );
    };

    eprintln!("Updating kalam v{current} -> v{latest} ({asset_name})...");
    let exe_path = std::env::current_exe().context("could not locate current kalam binary")?;
    let exe_dir = exe_path
        .parent()
        .context("could not determine directory of kalam binary")?;

    let client = Client::builder()
        .user_agent(format!("kalam-cli/{current}"))
        .timeout(Duration::from_secs(120))
        .build()?;

    let mut resp = client
        .get(&asset.browser_download_url)
        .send()
        .with_context(|| format!("failed to download {}", asset.browser_download_url))?
        .error_for_status()?;

    let total = resp.content_length().unwrap_or(0);
    let pb = ProgressBar::new(total);
    pb.set_style(
        ProgressStyle::with_template(
            "{bar:36.cyan/blue} {bytes}/{total_bytes} ({bytes_per_sec}, {eta})",
        )
        .unwrap_or_else(|_| ProgressStyle::default_bar()),
    );

    let tmp_archive = exe_dir.join(format!(".kalam-update-{}.tar.gz", std::process::id()));
    let tmp_bin = exe_dir.join(format!(".kalam-update-{}", std::process::id()));

    {
        let mut out = fs::File::create(&tmp_archive).with_context(|| {
            format!(
                "cannot write to {} (try running with appropriate permissions or `cargo install --git https://github.com/{REPO_SLUG} --force`)",
                exe_dir.display()
            )
        })?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = resp.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            pb.inc(n as u64);
        }
        out.flush()?;
    }
    pb.finish_and_clear();

    let extract_res = extract_kalam_binary(&tmp_archive, &tmp_bin);
    let _ = fs::remove_file(&tmp_archive);
    extract_res?;

    let mut perms = fs::metadata(&tmp_bin)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&tmp_bin, perms)?;

    fs::rename(&tmp_bin, &exe_path).with_context(|| {
        let _ = fs::remove_file(&tmp_bin);
        format!("failed to replace {}", exe_path.display())
    })?;

    eprintln!("Updated kalam to v{latest} at {}", exe_path.display());
    Ok(())
}

fn extract_kalam_binary(archive_path: &Path, dest_bin: &Path) -> Result<()> {
    let file = fs::File::open(archive_path)?;
    let dec = GzDecoder::new(file);
    let mut archive = Archive::new(dec);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        if path.file_name().and_then(|s| s.to_str()) == Some("kalam")
            && entry.header().entry_type().is_file()
        {
            let mut out = fs::File::create(dest_bin)?;
            io::copy(&mut entry, &mut out)?;
            out.flush()?;
            return Ok(());
        }
    }
    anyhow::bail!("downloaded archive did not contain a `kalam` binary")
}

fn fetch_latest_release(timeout: Duration) -> Result<GhRelease> {
    let client = Client::builder()
        .user_agent(format!("kalam-cli/{}", current_version()))
        .timeout(timeout)
        .build()?;
    let rel: GhRelease = client
        .get(LATEST_RELEASE_API)
        .send()?
        .error_for_status()?
        .json()?;
    Ok(rel)
}

fn save_cache(path: &Path, checked_at_epoch: u64, latest_version: &str) -> Result<()> {
    config::ensure_parent(path)?;
    let payload = UpdateCache {
        checked_at_epoch,
        latest_version: latest_version.to_string(),
    };
    fs::write(path, serde_json::to_string_pretty(&payload)?)?;
    Ok(())
}

fn print_update_notice(latest: &str) {
    eprintln!(
        "\nUpdate available: kalam v{} -> v{}. Run `kalam update` to upgrade.",
        current_version(),
        latest
    );
}

fn release_target_triple() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        ("linux", "x86_64") => Some("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-gnu"),
        _ => None,
    }
}

fn normalize_version(tag: &str) -> &str {
    tag.trim().trim_start_matches(['v', 'V'])
}

fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let core = normalize_version(v).split('-').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_correctly() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }
}
