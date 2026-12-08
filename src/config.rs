use anyhow::{Context, Result};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 11437;
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 600;
pub const HF_GGUF_REPO: &str = "bartowski/abhisheke203_cadence-9b-GGUF";
pub const HF_BASE_MODEL: &str = "abhisheke203/cadence-9b";
pub const MODEL_ALIAS: &str = "cadence-9b";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
pub enum Quant {
    #[value(name = "Q8_0")]
    Q8_0,
    #[value(name = "Q6_K")]
    Q6K,
    #[value(name = "Q5_K_M")]
    Q5KM,
    #[value(name = "Q4_K_M")]
    Q4KM,
    #[value(name = "IQ4_XS")]
    Iq4Xs,
}

impl Quant {
    pub fn as_str(&self) -> &'static str {
        match self {
            Quant::Q8_0 => "Q8_0",
            Quant::Q6K => "Q6_K",
            Quant::Q5KM => "Q5_K_M",
            Quant::Q4KM => "Q4_K_M",
            Quant::Iq4Xs => "IQ4_XS",
        }
    }

    pub fn filename(&self) -> String {
        format!("abhisheke203_cadence-9b-{}.gguf", self.as_str())
    }

    pub fn approx_gb(&self) -> f64 {
        match self {
            Quant::Q8_0 => 8.87,
            Quant::Q6K => 7.25,
            Quant::Q5KM => 6.41,
            Quant::Q4KM => 5.40,
            Quant::Iq4Xs => 4.87,
        }
    }

    pub fn download_url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/main/{}",
            HF_GGUF_REPO,
            self.filename()
        )
    }
}

impl fmt::Display for Quant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub quant: Quant,
    pub model_path: PathBuf,
    pub server_bin: PathBuf,
    pub port: u16,
    pub ctx_size: u32,
    pub idle_timeout_secs: u64,
}

impl Config {
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn load() -> Result<Self> {
        let path = config_file_path()?;
        if !path.exists() {
            anyhow::bail!(
                "kalam is not set up yet. Run `kalam setup` first (expected config at {}).",
                path.display()
            );
        }
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let cfg: Config = toml::from_str(&raw)
            .with_context(|| format!("invalid config in {}", path.display()))?;
        Ok(cfg)
    }

    pub fn save(&self) -> Result<PathBuf> {
        let path = config_file_path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = toml::to_string_pretty(self)?;
        fs::write(&path, encoded).with_context(|| format!("failed to write {}", path.display()))?;
        Ok(path)
    }
}

pub fn config_dir() -> Result<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Ok(PathBuf::from(xdg).join("kalam"));
    }
    let home = dirs::home_dir().context("could not determine home directory")?;
    Ok(home.join(".config").join("kalam"))
}

pub fn data_dir() -> Result<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return Ok(PathBuf::from(xdg).join("kalam"));
    }
    let home = dirs::home_dir().context("could not determine home directory")?;
    Ok(home.join(".local").join("share").join("kalam"))
}

pub fn cache_dir() -> Result<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        return Ok(PathBuf::from(xdg).join("kalam"));
    }
    let home = dirs::home_dir().context("could not determine home directory")?;
    Ok(home.join(".cache").join("kalam"))
}

pub fn config_file_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("config.toml"))
}

pub fn models_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("models"))
}

pub fn bin_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("bin"))
}

pub fn pid_file_path() -> Result<PathBuf> {
    Ok(cache_dir()?.join("daemon.pid"))
}

pub fn last_used_path() -> Result<PathBuf> {
    Ok(cache_dir()?.join("last_used"))
}

pub fn log_file_path() -> Result<PathBuf> {
    Ok(cache_dir()?.join("server.log"))
}

pub fn update_cache_path() -> Result<PathBuf> {
    Ok(cache_dir()?.join("update-check.json"))
}

pub fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quant_urls_and_filenames_match_bartowski_repo() {
        assert_eq!(Quant::Q8_0.filename(), "abhisheke203_cadence-9b-Q8_0.gguf");
        assert_eq!(
            Quant::Q4KM.download_url(),
            "https://huggingface.co/bartowski/abhisheke203_cadence-9b-GGUF/resolve/main/abhisheke203_cadence-9b-Q4_K_M.gguf"
        );
    }

    #[test]
    fn config_roundtrip_toml() {
        let cfg = Config {
            quant: Quant::Q6K,
            model_path: PathBuf::from("/tmp/model.gguf"),
            server_bin: PathBuf::from("/usr/local/bin/llama-server"),
            port: DEFAULT_PORT,
            ctx_size: 16384,
            idle_timeout_secs: DEFAULT_IDLE_TIMEOUT_SECS,
        };
        let s = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Config = toml::from_str(&s).unwrap();
        assert_eq!(parsed.quant, Quant::Q6K);
        assert_eq!(parsed.port, DEFAULT_PORT);
        assert_eq!(parsed.ctx_size, 16384);
    }
}
