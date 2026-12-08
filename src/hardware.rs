use crate::config::Quant;
use std::process::Command;

#[derive(Debug, Clone)]
pub struct HardwareProfile {
    pub os: String,
    pub arch: String,
    pub is_apple_silicon: bool,
    pub total_ram_gb: f64,
    pub gpu_name: Option<String>,
    pub gpu_vram_gb: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recommendation {
    pub quant: Quant,
    pub ctx_size: u32,
    pub note: String,
}

impl HardwareProfile {
    pub fn detect() -> Self {
        let os = std::env::consts::OS.to_string();
        let arch = std::env::consts::ARCH.to_string();
        let is_apple_silicon = os == "macos" && arch == "aarch64";
        let total_ram_gb = detect_ram_gb(&os);
        let (gpu_name, gpu_vram_gb) = if is_apple_silicon {
            (detect_macos_cpu_brand(), None)
        } else {
            detect_nvidia_gpu()
        };

        Self {
            os,
            arch,
            is_apple_silicon,
            total_ram_gb,
            gpu_name,
            gpu_vram_gb,
        }
    }

    pub fn recommend(&self) -> Recommendation {
        recommend_for_profile(self)
    }
}

pub fn recommend_for_profile(hw: &HardwareProfile) -> Recommendation {
    if hw.is_apple_silicon {
        if hw.total_ram_gb >= 32.0 {
            return Recommendation {
                quant: Quant::Q8_0,
                ctx_size: 32768,
                note: format!(
                    "Apple Silicon with {:.0} GB unified memory: Q8_0 fits comfortably on Metal.",
                    hw.total_ram_gb
                ),
            };
        }
        if hw.total_ram_gb >= 23.0 {
            return Recommendation {
                quant: Quant::Q8_0,
                ctx_size: 32768,
                note: format!(
                    "Apple Silicon with {:.0} GB unified memory: Q8_0 (~9.6 GB single-slot) fits cleanly on Metal.",
                    hw.total_ram_gb
                ),
            };
        }
        if hw.total_ram_gb >= 15.0 {
            return Recommendation {
                quant: Quant::Q4KM,
                ctx_size: 16384,
                note: format!(
                    "Apple Silicon with {:.0} GB unified memory: Q4_K_M (~5.4 GB) leaves safe headroom for macOS.",
                    hw.total_ram_gb
                ),
            };
        }
        return Recommendation {
            quant: Quant::Iq4Xs,
            ctx_size: 8192,
            note: format!(
                "Apple Silicon with {:.0} GB unified memory: IQ4_XS (~4.9 GB) with 8k context to avoid swap.",
                hw.total_ram_gb
            ),
        };
    }

    if let Some(vram) = hw.gpu_vram_gb {
        if vram >= 12.0 {
            return Recommendation {
                quant: Quant::Q8_0,
                ctx_size: 32768,
                note: format!(
                    "NVIDIA GPU with {:.1} GB VRAM: Q8_0 fits fully on GPU.",
                    vram
                ),
            };
        }
        if vram >= 7.5 {
            return Recommendation {
                quant: Quant::Q4KM,
                ctx_size: 16384,
                note: format!(
                    "NVIDIA GPU with {:.1} GB VRAM: Q4_K_M (~5.4 GB) fits on GPU with KV cache.",
                    vram
                ),
            };
        }
        return Recommendation {
            quant: Quant::Iq4Xs,
            ctx_size: 8192,
            note: format!(
                "NVIDIA GPU with {:.1} GB VRAM: IQ4_XS (~4.9 GB) will partially offload across GPU + CPU RAM.",
                vram
            ),
        };
    }

    if hw.total_ram_gb >= 16.0 {
        Recommendation {
            quant: Quant::Q4KM,
            ctx_size: 8192,
            note: format!(
                "CPU-only ({:.0} GB RAM): Q4_K_M (~5.4 GB) with 8k context. Expect slower generation without a GPU.",
                hw.total_ram_gb
            ),
        }
    } else {
        Recommendation {
            quant: Quant::Iq4Xs,
            ctx_size: 8192,
            note: format!(
                "Low-RAM CPU-only ({:.0} GB RAM): IQ4_XS (~4.9 GB) with 8k context.",
                hw.total_ram_gb
            ),
        }
    }
}

fn detect_ram_gb(os: &str) -> f64 {
    if os == "macos" {
        if let Ok(out) = Command::new("sysctl").args(["-n", "hw.memsize"]).output()
            && out.status.success()
            && let Ok(bytes) = String::from_utf8_lossy(&out.stdout).trim().parse::<u64>()
        {
            return bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        }
    } else if os == "linux"
        && let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo")
    {
        for line in meminfo.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                let kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<u64>().ok());
                if let Some(kb) = kb {
                    return kb as f64 / (1024.0 * 1024.0);
                }
            }
        }
    }
    16.0
}

fn detect_macos_cpu_brand() -> Option<String> {
    let out = Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

fn detect_nvidia_gpu() -> (Option<String>, Option<f64>) {
    let out = match Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output()
    {
        Ok(o) if o.status.success() => o,
        _ => return (None, None),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let first = match text.lines().next() {
        Some(line) if !line.trim().is_empty() => line,
        _ => return (None, None),
    };
    let mut parts = first.split(',').map(|s| s.trim());
    let name = parts.next().map(|s| s.to_string());
    let vram_gb = parts
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .map(|mib| mib / 1024.0);
    (name, vram_gb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_silicon_24gb_recommends_q8() {
        let hw = HardwareProfile {
            os: "macos".into(),
            arch: "aarch64".into(),
            is_apple_silicon: true,
            total_ram_gb: 24.0,
            gpu_name: Some("Apple M4 Pro".into()),
            gpu_vram_gb: None,
        };
        let rec = hw.recommend();
        assert_eq!(rec.quant, Quant::Q8_0);
        assert_eq!(rec.ctx_size, 32768);
    }

    #[test]
    fn apple_silicon_16gb_recommends_q4km() {
        let hw = HardwareProfile {
            os: "macos".into(),
            arch: "aarch64".into(),
            is_apple_silicon: true,
            total_ram_gb: 16.0,
            gpu_name: Some("Apple M3".into()),
            gpu_vram_gb: None,
        };
        let rec = hw.recommend();
        assert_eq!(rec.quant, Quant::Q4KM);
        assert_eq!(rec.ctx_size, 16384);
    }

    #[test]
    fn linux_4gb_nvidia_recommends_iq4xs_8k() {
        let hw = HardwareProfile {
            os: "linux".into(),
            arch: "x86_64".into(),
            is_apple_silicon: false,
            total_ram_gb: 8.0,
            gpu_name: Some("GTX 1650 Ti".into()),
            gpu_vram_gb: Some(4.0),
        };
        let rec = hw.recommend();
        assert_eq!(rec.quant, Quant::Iq4Xs);
        assert_eq!(rec.ctx_size, 8192);
    }
}
