use crate::config::{self, Config, MODEL_ALIAS};
use anyhow::{Context, Result};
use reqwest::blocking::Client;
use std::fs::{self, OpenOptions};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonStatus {
    Running {
        supervisor_pid: Option<i32>,
        server_pid: Option<i32>,
    },
    Stopped,
}

pub fn is_healthy(cfg: &Config) -> bool {
    let client = match Client::builder().timeout(Duration::from_secs(2)).build() {
        Ok(c) => c,
        Err(_) => return false,
    };
    client
        .get(format!("{}/health", cfg.base_url()))
        .send()
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

pub fn touch_last_used() -> Result<()> {
    let path = config::last_used_path()?;
    config::ensure_parent(&path)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    fs::write(&path, format!("{now}\n"))?;
    Ok(())
}

fn read_last_used_epoch() -> Option<u64> {
    let path = config::last_used_path().ok()?;
    let raw = fs::read_to_string(path).ok()?;
    raw.trim().parse::<u64>().ok()
}

pub fn read_pids() -> (Option<i32>, Option<i32>) {
    let path = match config::pid_file_path() {
        Ok(p) => p,
        Err(_) => return (None, None),
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return (None, None);
    };
    let mut lines = raw.lines();
    let sup = lines.next().and_then(|s| s.trim().parse::<i32>().ok());
    let srv = lines.next().and_then(|s| s.trim().parse::<i32>().ok());
    (sup, srv)
}

fn write_pids(supervisor_pid: u32, server_pid: u32) -> Result<()> {
    let path = config::pid_file_path()?;
    config::ensure_parent(&path)?;
    fs::write(path, format!("{supervisor_pid}\n{server_pid}\n"))?;
    Ok(())
}

fn clear_pid_file() {
    if let Ok(path) = config::pid_file_path() {
        let _ = fs::remove_file(path);
    }
}

pub fn pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: kill with signal 0 only probes process existence.
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn terminate_pid(pid: i32, wait_secs: u64) {
    if !pid_alive(pid) {
        return;
    }
    // SAFETY: sending SIGTERM to a PID we manage.
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    while Instant::now() < deadline {
        if !pid_alive(pid) {
            return;
        }
        thread::sleep(Duration::from_millis(150));
    }
    if pid_alive(pid) {
        // SAFETY: escalating to SIGKILL after SIGTERM grace period.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
}

pub fn status(cfg: &Config) -> DaemonStatus {
    let (sup, srv) = read_pids();
    if is_healthy(cfg) {
        return DaemonStatus::Running {
            supervisor_pid: sup.filter(|&p| pid_alive(p)),
            server_pid: srv.filter(|&p| pid_alive(p)),
        };
    }
    if let Some(p) = srv
        && pid_alive(p)
    {
        return DaemonStatus::Running {
            supervisor_pid: sup.filter(|&sp| pid_alive(sp)),
            server_pid: Some(p),
        };
    }
    DaemonStatus::Stopped
}

pub fn ensure_running(cfg: &Config, quiet: bool) -> Result<()> {
    if is_healthy(cfg) {
        let _ = touch_last_used();
        return Ok(());
    }
    start(cfg, quiet)
}

pub fn start(cfg: &Config, quiet: bool) -> Result<()> {
    if !cfg.model_path.exists() {
        anyhow::bail!(
            "model file missing at {}. Run `kalam setup` to download it.",
            cfg.model_path.display()
        );
    }
    if !cfg.server_bin.exists() {
        anyhow::bail!(
            "llama-server binary missing at {}. Run `kalam setup` to install it.",
            cfg.server_bin.display()
        );
    }

    if is_healthy(cfg) {
        let _ = touch_last_used();
        if !quiet {
            eprintln!("kalam server already running on {}", cfg.base_url());
        }
        return Ok(());
    }

    // Clean up any stale process recorded in the PID file before starting fresh.
    let (old_sup, old_srv) = read_pids();
    if let Some(p) = old_srv {
        terminate_pid(p, 3);
    }
    if let Some(p) = old_sup {
        terminate_pid(p, 2);
    }
    clear_pid_file();

    touch_last_used()?;

    let log_path = config::log_file_path()?;
    config::ensure_parent(&log_path)?;
    let log_out = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&log_path)
        .with_context(|| format!("failed to open log file {}", log_path.display()))?;
    let log_err = log_out.try_clone()?;

    let exe = std::env::current_exe().context("failed to locate current kalam binary")?;
    let mut cmd = Command::new(exe);
    cmd.arg("__daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_out))
        .stderr(Stdio::from(log_err));

    // SAFETY: setsid() is async-signal-safe and detaches the supervisor from the caller's TTY.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    let mut supervisor = cmd.spawn().context("failed to spawn kalam daemon")?;
    if !quiet {
        eprintln!(
            "Starting local Cadence-9B server ({}, ctx {})...",
            cfg.quant, cfg.ctx_size
        );
    }

    let deadline = Instant::now() + Duration::from_secs(90);
    while Instant::now() < deadline {
        if is_healthy(cfg) {
            touch_last_used()?;
            if !quiet {
                eprintln!("Ready on {}", cfg.base_url());
            }
            return Ok(());
        }
        if let Ok(Some(exit)) = supervisor.try_wait() {
            anyhow::bail!(
                "kalam server exited early ({exit}). Check logs with `kalam server logs` ({}).",
                log_path.display()
            );
        }
        thread::sleep(Duration::from_millis(250));
    }

    anyhow::bail!(
        "timed out waiting for llama-server on {}. Check logs with `kalam server logs`.",
        cfg.base_url()
    )
}

pub fn stop() -> Result<bool> {
    let (sup, srv) = read_pids();
    let mut stopped_any = false;
    if let Some(p) = srv
        && pid_alive(p)
    {
        terminate_pid(p, 5);
        stopped_any = true;
    }
    if let Some(p) = sup
        && pid_alive(p)
    {
        terminate_pid(p, 3);
        stopped_any = true;
    }
    clear_pid_file();
    Ok(stopped_any)
}

pub fn run_supervisor() -> Result<()> {
    let cfg = Config::load()?;
    touch_last_used()?;

    let mut child = spawn_llama_server(&cfg)?;
    let sup_pid = std::process::id();
    let srv_pid = child.id();
    write_pids(sup_pid, srv_pid)?;

    loop {
        if let Some(_status) = child.try_wait()? {
            break;
        }

        if cfg.idle_timeout_secs > 0
            && let Some(last) = read_last_used_epoch()
        {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            if now.saturating_sub(last) >= cfg.idle_timeout_secs {
                eprintln!(
                    "[kalam] idle timeout ({}s) reached; shutting down llama-server",
                    cfg.idle_timeout_secs
                );
                terminate_pid(srv_pid as i32, 5);
                let _ = child.wait();
                break;
            }
        }

        thread::sleep(Duration::from_secs(5));
    }

    clear_pid_file();
    Ok(())
}

fn spawn_llama_server(cfg: &Config) -> Result<Child> {
    let mut cmd = Command::new(&cfg.server_bin);
    cmd.args([
        "-m",
        cfg.model_path
            .to_str()
            .context("model path is not valid UTF-8")?,
        "--alias",
        MODEL_ALIAS,
        "--host",
        "127.0.0.1",
        "--port",
        &cfg.port.to_string(),
        "--ctx-size",
        &cfg.ctx_size.to_string(),
        "--parallel",
        "1",
        "--flash-attn",
        "on",
        "--cache-type-k",
        "q8_0",
        "--cache-type-v",
        "q8_0",
        "--temp",
        "0.9",
        "--top-p",
        "1.0",
        "--min-p",
        "0.05",
        "--repeat-penalty",
        "1.02",
        "--reasoning",
        "off",
        "--reasoning-budget",
        "0",
        "--jinja",
    ]);

    // Ensure companion shared libraries (.so / .dylib) in the managed bin dir resolve.
    if let Some(bin_parent) = cfg.server_bin.parent() {
        let dir_str = bin_parent.to_string_lossy().to_string();
        #[cfg(target_os = "linux")]
        {
            let prev = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();
            let combined = if prev.is_empty() {
                dir_str
            } else {
                format!("{dir_str}:{prev}")
            };
            cmd.env("LD_LIBRARY_PATH", combined);
        }
        #[cfg(target_os = "macos")]
        {
            let prev = std::env::var("DYLD_LIBRARY_PATH").unwrap_or_default();
            let combined = if prev.is_empty() {
                dir_str
            } else {
                format!("{dir_str}:{prev}")
            };
            cmd.env("DYLD_LIBRARY_PATH", combined);
        }
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("failed to launch {}", cfg.server_bin.display()))
}

pub fn tail_logs(lines: usize) -> Result<String> {
    let path = config::log_file_path()?;
    if !path.exists() {
        return Ok(String::from("(no server logs yet)"));
    }
    let raw = fs::read_to_string(&path)?;
    let all: Vec<&str> = raw.lines().collect();
    let start = all.len().saturating_sub(lines);
    Ok(all[start..].join("\n"))
}
