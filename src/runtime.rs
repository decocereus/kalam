use crate::config;
use crate::hardware::HardwareProfile;
use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use indicatif::{ProgressBar, ProgressStyle};
use reqwest::blocking::Client;
use serde::Deserialize;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use tar::Archive;

const LLAMA_RELEASES_API: &str =
    "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=10";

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

pub fn find_existing_llama_server() -> Option<PathBuf> {
    if let Ok(local_bin) = config::bin_dir() {
        let managed = local_bin.join("llama-server");
        if is_executable(&managed) {
            return Some(managed);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("llama-server");
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    for fallback in [
        "/opt/homebrew/bin/llama-server",
        "/usr/local/bin/llama-server",
        "/usr/bin/llama-server",
    ] {
        let p = PathBuf::from(fallback);
        if is_executable(&p) {
            return Some(p);
        }
    }
    None
}

pub fn ensure_llama_server(hw: &HardwareProfile, force_download: bool) -> Result<PathBuf> {
    if !force_download && let Some(existing) = find_existing_llama_server() {
        eprintln!("Using llama-server at {}", existing.display());
        return Ok(existing);
    }

    eprintln!("Fetching latest llama.cpp release metadata...");
    let client = Client::builder()
        .user_agent("kalam-cli/0.1")
        .build()
        .context("failed to build HTTP client")?;

    let releases: Vec<GhRelease> = client
        .get(LLAMA_RELEASES_API)
        .send()
        .context("failed to query GitHub releases for ggml-org/llama.cpp")?
        .error_for_status()
        .context("GitHub releases API returned an error")?
        .json()
        .context("failed to parse GitHub releases JSON")?;

    let (release, primary, companion) = select_release_assets(&releases, hw)
        .context("no compatible prebuilt llama.cpp archive found for this OS/arch; install llama.cpp manually and re-run `kalam setup`")?;

    let dest_dir = config::bin_dir()?;
    fs::create_dir_all(&dest_dir)?;

    eprintln!(
        "Downloading llama.cpp {} ({})...",
        release.tag_name, primary.name
    );
    download_and_extract_tar_gz(&client, &primary.browser_download_url, &dest_dir)?;

    if let Some(cudart) = companion {
        eprintln!("Downloading CUDA runtime ({})...", cudart.name);
        download_and_extract_tar_gz(&client, &cudart.browser_download_url, &dest_dir)?;
    }

    let server_path = dest_dir.join("llama-server");
    if !server_path.exists() {
        anyhow::bail!(
            "downloaded archive did not contain llama-server in {}",
            dest_dir.display()
        );
    }
    let mut perms = fs::metadata(&server_path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&server_path, perms)?;

    eprintln!("Installed llama-server to {}", server_path.display());
    Ok(server_path)
}

fn select_release_assets<'a>(
    releases: &'a [GhRelease],
    hw: &HardwareProfile,
) -> Option<(&'a GhRelease, &'a GhAsset, Option<&'a GhAsset>)> {
    let has_nvidia = hw.gpu_vram_gb.is_some();

    for rel in releases {
        if rel.assets.is_empty() {
            continue;
        }
        let primary = match (hw.os.as_str(), hw.arch.as_str()) {
            ("macos", "aarch64") => find_asset(&rel.assets, "bin-macos-arm64.tar.gz", "llama-"),
            ("macos", "x86_64") => find_asset(&rel.assets, "bin-macos-x64.tar.gz", "llama-"),
            ("linux", "x86_64") => {
                if has_nvidia {
                    find_asset(&rel.assets, "bin-ubuntu-cuda-12.8-x64.tar.gz", "llama-")
                        .or_else(|| {
                            find_asset(&rel.assets, "bin-ubuntu-cuda-13.5-x64.tar.gz", "llama-")
                        })
                        .or_else(|| find_asset(&rel.assets, "bin-ubuntu-x64.tar.gz", "llama-"))
                } else {
                    find_asset(&rel.assets, "bin-ubuntu-x64.tar.gz", "llama-")
                }
            }
            ("linux", "aarch64") => find_asset(&rel.assets, "bin-ubuntu-arm64.tar.gz", "llama-"),
            _ => None,
        };

        if let Some(asset) = primary {
            let companion = if asset.name.contains("cuda-12.8-x64") {
                find_asset(&rel.assets, "bin-ubuntu-cuda-12.8-x64.tar.gz", "cudart-")
            } else if asset.name.contains("cuda-13.5-x64") {
                find_asset(&rel.assets, "bin-ubuntu-cuda-13.5-x64.tar.gz", "cudart-")
            } else {
                None
            };
            return Some((rel, asset, companion));
        }
    }
    None
}

fn find_asset<'a>(assets: &'a [GhAsset], suffix: &str, prefix: &str) -> Option<&'a GhAsset> {
    assets
        .iter()
        .find(|a| a.name.starts_with(prefix) && a.name.ends_with(suffix))
}

fn download_and_extract_tar_gz(client: &Client, url: &str, dest_dir: &Path) -> Result<()> {
    let mut resp = client
        .get(url)
        .send()
        .with_context(|| format!("failed to download {url}"))?
        .error_for_status()
        .with_context(|| format!("HTTP error downloading {url}"))?;

    let total = resp.content_length().unwrap_or(0);
    let pb = ProgressBar::new(total);
    pb.set_style(
        ProgressStyle::with_template(
            "{bar:36.cyan/blue} {bytes}/{total_bytes} ({bytes_per_sec}, {eta})",
        )
        .unwrap_or_else(|_| ProgressStyle::default_bar()),
    );

    let tmp_path = dest_dir.join(".download.tar.gz");
    let mut file = fs::File::create(&tmp_path)?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = resp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        pb.inc(n as u64);
    }
    pb.finish_and_clear();
    drop(file);

    let tar_gz = fs::File::open(&tmp_path)?;
    let dec = GzDecoder::new(tar_gz);
    let mut archive = Archive::new(dec);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let Some(file_name) = path.file_name() else {
            continue;
        };
        let name = file_name.to_string_lossy();
        let keep = name == "llama-server"
            || name.ends_with(".dylib")
            || name.contains(".so")
            || name.ends_with(".metal");
        if !keep || entry.header().entry_type().is_dir() {
            continue;
        }
        let out_path = dest_dir.join(file_name);
        if entry.header().entry_type().is_symlink() {
            if let Ok(Some(target)) = entry.link_name() {
                let _ = fs::remove_file(&out_path);
                let _ = std::os::unix::fs::symlink(target, &out_path);
            }
            continue;
        }
        let mut out = fs::File::create(&out_path)?;
        io::copy(&mut entry, &mut out)?;
        if name == "llama-server" {
            let mut perms = fs::metadata(&out_path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&out_path, perms)?;
        }
    }

    let _ = fs::remove_file(&tmp_path);
    Ok(())
}

pub fn llama_server_version(bin: &Path) -> Option<String> {
    let out = Command::new(bin).arg("--version").output().ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    combined
        .lines()
        .find(|l| l.contains("version:"))
        .map(|l| l.trim().to_string())
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_releases() -> Vec<GhRelease> {
        vec![GhRelease {
            tag_name: "b13071".into(),
            assets: vec![
                GhAsset {
                    name: "llama-b13071-bin-macos-arm64.tar.gz".into(),
                    browser_download_url: "https://example.com/macos-arm64.tar.gz".into(),
                },
                GhAsset {
                    name: "llama-b13071-bin-ubuntu-cuda-12.8-x64.tar.gz".into(),
                    browser_download_url: "https://example.com/ubuntu-cuda.tar.gz".into(),
                },
                GhAsset {
                    name: "cudart-llama-b13071-bin-ubuntu-cuda-12.8-x64.tar.gz".into(),
                    browser_download_url: "https://example.com/cudart.tar.gz".into(),
                },
                GhAsset {
                    name: "llama-b13071-bin-ubuntu-x64.tar.gz".into(),
                    browser_download_url: "https://example.com/ubuntu-cpu.tar.gz".into(),
                },
            ],
        }]
    }

    #[test]
    fn picks_macos_arm64_asset() {
        let releases = sample_releases();
        let hw = HardwareProfile {
            os: "macos".into(),
            arch: "aarch64".into(),
            is_apple_silicon: true,
            total_ram_gb: 24.0,
            gpu_name: None,
            gpu_vram_gb: None,
        };
        let (_, primary, companion) = select_release_assets(&releases, &hw).unwrap();
        assert_eq!(primary.name, "llama-b13071-bin-macos-arm64.tar.gz");
        assert!(companion.is_none());
    }

    #[test]
    fn picks_linux_cuda_and_cudart_companion() {
        let releases = sample_releases();
        let hw = HardwareProfile {
            os: "linux".into(),
            arch: "x86_64".into(),
            is_apple_silicon: false,
            total_ram_gb: 16.0,
            gpu_name: Some("RTX 4070".into()),
            gpu_vram_gb: Some(12.0),
        };
        let (_, primary, companion) = select_release_assets(&releases, &hw).unwrap();
        assert_eq!(primary.name, "llama-b13071-bin-ubuntu-cuda-12.8-x64.tar.gz");
        assert_eq!(
            companion.unwrap().name,
            "cudart-llama-b13071-bin-ubuntu-cuda-12.8-x64.tar.gz"
        );
    }
}
