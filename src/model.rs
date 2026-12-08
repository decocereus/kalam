use crate::config::{self, Quant};
use anyhow::{Context, Result};
use indicatif::{ProgressBar, ProgressStyle};
use reqwest::StatusCode;
use reqwest::blocking::Client;
use reqwest::header::RANGE;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Looks for an already-cached copy of the requested Cadence-9B GGUF in kalam's
/// model directory or in the standard Hugging Face cache.
pub fn find_existing_model(quant: Quant) -> Option<PathBuf> {
    let filename = quant.filename();

    if let Ok(dir) = config::models_dir() {
        let managed = dir.join(&filename);
        if is_nonempty_file(&managed) {
            return Some(managed);
        }
    }

    if let Some(hf_path) = find_in_hf_cache(&filename) {
        return Some(hf_path);
    }

    None
}

fn find_in_hf_cache(filename: &str) -> Option<PathBuf> {
    let hf_root = std::env::var("HF_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".cache").join("huggingface")))?;

    let snapshots = hf_root
        .join("hub")
        .join("models--bartowski--abhisheke203_cadence-9b-GGUF")
        .join("snapshots");

    let entries = fs::read_dir(snapshots).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join(filename);
        if is_nonempty_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Ensures the requested quant GGUF exists locally, reusing a Hugging Face cache
/// file if available, otherwise downloading with HTTP Range resume support.
pub fn ensure_model(quant: Quant) -> Result<PathBuf> {
    let models_dir = config::models_dir()?;
    fs::create_dir_all(&models_dir)?;
    let target = models_dir.join(quant.filename());

    if is_nonempty_file(&target) {
        eprintln!("Using cached model at {}", target.display());
        return Ok(target);
    }

    if let Some(hf_cached) = find_in_hf_cache(&quant.filename()) {
        let canonical = fs::canonicalize(&hf_cached).unwrap_or(hf_cached);
        eprintln!(
            "Found cached {} in Hugging Face cache; linking into {}",
            quant,
            target.display()
        );
        let _ = fs::remove_file(&target);
        std::os::unix::fs::symlink(&canonical, &target)
            .with_context(|| format!("failed to symlink {}", canonical.display()))?;
        return Ok(target);
    }

    download_model(quant, &target)?;
    Ok(target)
}

fn download_model(quant: Quant, target: &Path) -> Result<()> {
    let url = quant.download_url();
    let part_path = target.with_extension("gguf.part");
    let existing_len = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);

    eprintln!(
        "Downloading Cadence-9B {} (~{:.2} GB) from Hugging Face...",
        quant,
        quant.approx_gb()
    );

    let client = Client::builder()
        .user_agent("kalam-cli/0.1")
        .build()
        .context("failed to build HTTP client")?;

    let mut req = client.get(&url);
    if existing_len > 0 {
        req = req.header(RANGE, format!("bytes={existing_len}-"));
    }

    let mut resp = req
        .send()
        .with_context(|| format!("failed to request {url}"))?;

    let (mut file, start_offset, total_len) = match resp.status() {
        StatusCode::PARTIAL_CONTENT => {
            let remaining = resp.content_length().unwrap_or(0);
            let f = OpenOptions::new().append(true).open(&part_path)?;
            (f, existing_len, existing_len + remaining)
        }
        StatusCode::OK => {
            let total = resp.content_length().unwrap_or(0);
            let f = fs::File::create(&part_path)?;
            (f, 0, total)
        }
        status => {
            anyhow::bail!("Hugging Face returned HTTP {status} for {url}");
        }
    };

    let pb = ProgressBar::new(total_len);
    pb.set_position(start_offset);
    pb.set_style(
        ProgressStyle::with_template(
            "{bar:36.cyan/blue} {bytes}/{total_bytes} ({bytes_per_sec}, {eta})",
        )
        .unwrap_or_else(|_| ProgressStyle::default_bar()),
    );

    let mut buf = [0u8; 256 * 1024];
    loop {
        let n = resp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        pb.inc(n as u64);
    }
    file.flush()?;
    pb.finish_and_clear();

    fs::rename(&part_path, target)
        .with_context(|| format!("failed to finalize {}", target.display()))?;
    eprintln!("Saved model to {}", target.display());
    Ok(())
}

fn is_nonempty_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 1024 * 1024)
        .unwrap_or(false)
}
