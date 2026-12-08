mod client;
mod config;
mod daemon;
mod hardware;
mod model;
mod runtime;
mod skill;
mod update;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use config::{Config, DEFAULT_IDLE_TIMEOUT_SECS, DEFAULT_PORT, HF_BASE_MODEL, Quant};
use daemon::DaemonStatus;
use hardware::HardwareProfile;
use skill::AgentTarget;
use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;

const DEFAULT_REWRITE_INSTRUCTION: &str = "Rewrite the following text so it reads naturally, directly, and like a real person wrote it. Preserve the core meaning and facts; cut corporate jargon, filler, and AI clichés. Output only the rewritten text.";

#[derive(Debug, Parser)]
#[command(
    name = "kalam",
    version,
    about = "Local human-prose writing CLI powered by Cadence-9B (for humans & AI coding agents)"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Detect hardware, install llama-server if needed, download Cadence-9B, and save config
    Setup(SetupArgs),

    /// Draft prose from a prompt (and optional stdin / --file) using Cadence-9B (temp 0.9)
    Write(WriteArgs),

    /// Rewrite text naturally using Cadence-9B (temp 1.0)
    Rewrite(RewriteArgs),

    /// Manage the local background llama-server daemon
    Server(ServerArgs),

    /// Inspect detected hardware, model file, llama-server binary, and daemon status
    Doctor,

    /// Install the kalam SKILL.md for Claude Code, Codex, OpenCode, or print it
    InstallSkill(InstallSkillArgs),

    /// Check for a newer release and self-update the kalam binary
    Update(UpdateArgs),

    /// Internal supervisor process (not meant to be invoked directly)
    #[command(name = "__daemon", hide = true)]
    InternalDaemon,
}

#[derive(Debug, Args)]
struct SetupArgs {
    /// Override auto-selected quantization
    #[arg(long, value_enum)]
    quant: Option<Quant>,

    /// Override context window size (tokens)
    #[arg(long)]
    ctx_size: Option<u32>,

    /// Local port for llama-server
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,

    /// Auto-unload server after N seconds of inactivity (0 disables auto-unload)
    #[arg(long, default_value_t = DEFAULT_IDLE_TIMEOUT_SECS)]
    idle_timeout: u64,

    /// Force downloading llama-server into kalam's data dir even if one is on PATH
    #[arg(long)]
    force_download_runtime: bool,

    /// Skip downloading the model weights (only resolve runtime and write config)
    #[arg(long)]
    no_download: bool,
}

#[derive(Debug, Args)]
struct WriteArgs {
    /// Prompt text (can also be combined with stdin or --file)
    prompt: Vec<String>,

    /// Read input text from a file and append it to the prompt
    #[arg(short, long)]
    file: Option<PathBuf>,

    /// Write output to a file instead of stdout
    #[arg(short, long)]
    out: Option<PathBuf>,

    /// Optional system instruction
    #[arg(long)]
    system: Option<String>,

    /// Sampling temperature (model card default: 0.9)
    #[arg(long, default_value_t = 0.9)]
    temp: f64,

    /// Maximum tokens to generate
    #[arg(long, default_value_t = 2048)]
    max_tokens: u32,

    /// Stream tokens live to stdout
    #[arg(long)]
    stream: bool,

    /// Output JSON {"text": "..."}
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct RewriteArgs {
    /// Optional rewrite instruction (defaults to natural humanizing rewrite)
    instruction: Vec<String>,

    /// Read draft to rewrite from a file (otherwise reads from stdin)
    #[arg(short, long)]
    file: Option<PathBuf>,

    /// Overwrite --file in place with the rewritten output
    #[arg(short = 'i', long)]
    in_place: bool,

    /// Write output to a file instead of stdout
    #[arg(short, long)]
    out: Option<PathBuf>,

    /// Sampling temperature (model card rewrite default: 1.0)
    #[arg(long, default_value_t = 1.0)]
    temp: f64,

    /// Maximum tokens to generate
    #[arg(long, default_value_t = 2048)]
    max_tokens: u32,

    /// Stream tokens live to stdout
    #[arg(long)]
    stream: bool,

    /// Output JSON {"text": "..."}
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct ServerArgs {
    #[command(subcommand)]
    action: ServerAction,
}

#[derive(Debug, Subcommand)]
enum ServerAction {
    /// Start the background llama-server daemon
    Start,
    /// Stop the background llama-server daemon and free RAM
    Stop,
    /// Check if the server is running
    Status,
    /// Print recent server logs
    Logs {
        #[arg(short = 'n', long, default_value_t = 40)]
        lines: usize,
    },
}

#[derive(Debug, Args)]
struct InstallSkillArgs {
    /// Target agent(s) to install the kalam skill for
    #[arg(long, value_enum, default_value_t = AgentTarget::All)]
    agent: AgentTarget,
}

#[derive(Debug, Args)]
struct UpdateArgs {
    /// Only check if a newer version is available without installing it
    #[arg(long)]
    check: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let should_notify_update = match &cli.command {
        Commands::InternalDaemon | Commands::Update(_) => false,
        Commands::Write(args) => !args.json,
        Commands::Rewrite(args) => !args.json,
        _ => true,
    };

    let res = match cli.command {
        Commands::Setup(args) => cmd_setup(args),
        Commands::Write(args) => cmd_write(args),
        Commands::Rewrite(args) => cmd_rewrite(args),
        Commands::Server(args) => cmd_server(args),
        Commands::Doctor => cmd_doctor(),
        Commands::InstallSkill(args) => skill::install(args.agent),
        Commands::Update(args) => update::run_update(args.check),
        Commands::InternalDaemon => daemon::run_supervisor(),
    };

    if res.is_ok() && should_notify_update {
        update::maybe_notify();
    }
    res
}

fn cmd_setup(args: SetupArgs) -> Result<()> {
    let hw = HardwareProfile::detect();
    let rec = hw.recommend();
    let quant = args.quant.unwrap_or(rec.quant);
    let ctx_size = args.ctx_size.unwrap_or(rec.ctx_size);

    eprintln!(
        "Detected: {}/{} | RAM: {:.1} GB{}",
        hw.os,
        hw.arch,
        hw.total_ram_gb,
        match (&hw.gpu_name, hw.gpu_vram_gb) {
            (Some(name), Some(vram)) => format!(" | GPU: {name} ({vram:.1} GB VRAM)"),
            (Some(name), None) => format!(" | Chip: {name}"),
            _ => String::new(),
        }
    );
    eprintln!("Recommendation: {}", rec.note);
    eprintln!(
        "Selected: {} (~{:.2} GB) | ctx {} | idle unload {}s",
        quant,
        quant.approx_gb(),
        ctx_size,
        args.idle_timeout
    );

    let server_bin = runtime::ensure_llama_server(&hw, args.force_download_runtime)?;

    let model_path = if args.no_download {
        model::find_existing_model(quant)
            .unwrap_or_else(|| config::models_dir().unwrap().join(quant.filename()))
    } else {
        model::ensure_model(quant)?
    };

    let cfg = Config {
        quant,
        model_path,
        server_bin,
        port: args.port,
        ctx_size,
        idle_timeout_secs: args.idle_timeout,
    };
    let cfg_path = cfg.save()?;
    eprintln!("Saved config to {}", cfg_path.display());
    eprintln!(
        "\nDone! Try:\n  kalam write \"Write a crisp 2-sentence launch note for our new CLI.\""
    );
    eprintln!("  kalam install-skill   # let Claude Code / Codex / OpenCode use kalam");
    Ok(())
}

fn cmd_write(args: WriteArgs) -> Result<()> {
    let cfg = Config::load()?;
    let prompt_arg = args.prompt.join(" ");
    let input_text = read_optional_input(args.file.as_ref())?;

    let user = match (prompt_arg.trim().is_empty(), input_text.trim().is_empty()) {
        (false, false) => format!("{}\n\n{}", prompt_arg.trim(), input_text.trim()),
        (false, true) => prompt_arg.trim().to_string(),
        (true, false) => input_text.trim().to_string(),
        (true, true) => {
            anyhow::bail!("provide a prompt argument, --file, or pipe text via stdin");
        }
    };

    daemon::ensure_running(&cfg, false)?;
    let stream = args.stream && args.out.is_none() && !args.json;
    let text = client::generate(
        &cfg,
        &client::GenerateRequest {
            system: args.system,
            user,
            temperature: args.temp,
            max_tokens: args.max_tokens,
            stream,
        },
    )?;

    emit_output(&text, args.out.as_ref(), args.json, stream)
}

fn cmd_rewrite(args: RewriteArgs) -> Result<()> {
    if args.in_place && args.file.is_none() {
        anyhow::bail!("--in-place requires --file <path>");
    }

    let cfg = Config::load()?;
    let draft = read_optional_input(args.file.as_ref())?;
    if draft.trim().is_empty() {
        anyhow::bail!("provide text to rewrite via --file <path> or stdin");
    }

    let instruction = {
        let joined = args.instruction.join(" ");
        if joined.trim().is_empty() {
            DEFAULT_REWRITE_INSTRUCTION.to_string()
        } else {
            joined
        }
    };

    let user = format!("{instruction}\n\n{draft}");
    daemon::ensure_running(&cfg, false)?;

    let out_target = if args.in_place {
        args.file.as_ref()
    } else {
        args.out.as_ref()
    };
    let stream = args.stream && out_target.is_none() && !args.json;

    let text = client::generate(
        &cfg,
        &client::GenerateRequest {
            system: None,
            user,
            temperature: args.temp,
            max_tokens: args.max_tokens,
            stream,
        },
    )?;

    emit_output(&text, out_target, args.json, stream)
}

fn cmd_server(args: ServerArgs) -> Result<()> {
    match args.action {
        ServerAction::Start => {
            let cfg = Config::load()?;
            daemon::start(&cfg, false)
        }
        ServerAction::Stop => {
            let stopped = daemon::stop()?;
            if stopped {
                eprintln!("Stopped kalam server.");
            } else {
                eprintln!("kalam server is not running.");
            }
            Ok(())
        }
        ServerAction::Status => {
            let cfg = Config::load()?;
            match daemon::status(&cfg) {
                DaemonStatus::Running { server_pid, .. } => {
                    println!(
                        "running (healthy: {}) on {} (pid: {}, quant: {}, ctx: {})",
                        daemon::is_healthy(&cfg),
                        cfg.base_url(),
                        server_pid
                            .map(|p| p.to_string())
                            .unwrap_or_else(|| "unknown".into()),
                        cfg.quant,
                        cfg.ctx_size
                    );
                }
                DaemonStatus::Stopped => {
                    println!("stopped");
                }
            }
            Ok(())
        }
        ServerAction::Logs { lines } => {
            println!("{}", daemon::tail_logs(lines)?);
            Ok(())
        }
    }
}

fn cmd_doctor() -> Result<()> {
    let hw = HardwareProfile::detect();
    let rec = hw.recommend();
    println!("kalam {}", env!("CARGO_PKG_VERSION"));
    println!("Model:        {HF_BASE_MODEL}");
    println!(
        "Hardware:     {}/{} | {:.1} GB RAM{}",
        hw.os,
        hw.arch,
        hw.total_ram_gb,
        match (&hw.gpu_name, hw.gpu_vram_gb) {
            (Some(name), Some(vram)) => format!(" | {name} ({vram:.1} GB VRAM)"),
            (Some(name), None) => format!(" | {name}"),
            _ => String::new(),
        }
    );
    println!("Recommended:  {} (ctx {})", rec.quant, rec.ctx_size);

    match Config::load() {
        Ok(cfg) => {
            println!("Config:       {}", config::config_file_path()?.display());
            println!(
                "Quant:        {} (ctx {}, port {}, idle {}s)",
                cfg.quant, cfg.ctx_size, cfg.port, cfg.idle_timeout_secs
            );
            println!(
                "Model file:   {} ({})",
                cfg.model_path.display(),
                if cfg.model_path.exists() {
                    "ok"
                } else {
                    "MISSING"
                }
            );
            let ver =
                runtime::llama_server_version(&cfg.server_bin).unwrap_or_else(|| "unknown".into());
            println!(
                "llama-server: {} ({})",
                cfg.server_bin.display(),
                if cfg.server_bin.exists() {
                    &ver
                } else {
                    "MISSING"
                }
            );
            let state = match daemon::status(&cfg) {
                DaemonStatus::Running { .. } => format!("running on {}", cfg.base_url()),
                DaemonStatus::Stopped => "stopped (auto-starts on write/rewrite)".into(),
            };
            println!("Server:       {state}");
        }
        Err(_) => {
            println!("Config:       not initialized (run `kalam setup`)");
        }
    }
    Ok(())
}

fn read_optional_input(file: Option<&PathBuf>) -> Result<String> {
    if let Some(path) = file {
        return fs::read_to_string(path)
            .with_context(|| format!("failed to read input file {}", path.display()));
    }
    if !io::stdin().is_terminal() {
        let mut buf = String::new();
        io::stdin().read_to_string(&mut buf)?;
        return Ok(buf);
    }
    Ok(String::new())
}

fn emit_output(
    text: &str,
    out: Option<&PathBuf>,
    as_json: bool,
    already_streamed: bool,
) -> Result<()> {
    if let Some(path) = out {
        let content = if text.ends_with('\n') {
            text.to_string()
        } else {
            format!("{text}\n")
        };
        fs::write(path, content).with_context(|| format!("failed to write {}", path.display()))?;
        return Ok(());
    }
    if as_json {
        println!("{}", serde_json::json!({ "text": text }));
        return Ok(());
    }
    if !already_streamed {
        println!("{text}");
    }
    Ok(())
}
