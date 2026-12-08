use anyhow::{Context, Result};
use clap::ValueEnum;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AgentTarget {
    All,
    Claude,
    Codex,
    Opencode,
    Print,
}

pub const SKILL_MARKDOWN: &str = r#"---
name: kalam
description: Draft and rewrite natural, human-sounding prose (emails, DMs, tweets, posts, docs, copy) locally using the `kalam` CLI powered by Cadence-9B. Use whenever the user asks to write, draft, rewrite, or humanize text with kalam or Cadence.
---

# kalam — Local Human-Prose Writer (Cadence-9B)

Use the `kalam` CLI whenever the user asks to draft, rewrite, or humanize prose with `kalam` or Cadence-9B.

`kalam` runs `abhisheke203/cadence-9b` locally via a managed `llama-server` daemon (auto-starts on first call, auto-unloads after idle timeout) and prints clean text to `stdout`.

## Commands

- **Draft from a prompt (`temperature = 0.9`):**
  ```bash
  kalam write "Write a short, direct cold DM to a founder whose demo I liked..."
  ```
- **Rewrite existing text (`temperature = 1.0`, recommended for de-AI-ing drafts):**
  ```bash
  kalam rewrite < draft.md
  kalam rewrite "Make this sound like a casual founder update:" --file draft.md
  kalam rewrite --file draft.md --in-place
  ```
- **Pipe context + instructions:**
  ```bash
  cat notes.md | kalam write "Turn these bullet points into a 3-sentence Slack update:"
  ```
- **Server management:**
  ```bash
  kalam server status
  kalam server stop
  ```

## Best Workflow

1. Gather facts, context, and key points yourself first (from the repo, notes, or user).
2. Pass a crisp, specific prompt or draft to `kalam write` or `kalam rewrite`.
3. Never use `kalam` for coding, tool calling, or complex reasoning—use it strictly for natural prose drafting and rewriting.
"#;

pub fn install(target: AgentTarget) -> Result<()> {
    if target == AgentTarget::Print {
        println!("{SKILL_MARKDOWN}");
        return Ok(());
    }

    let home = dirs::home_dir().context("could not determine home directory")?;
    let candidates: Vec<(&str, PathBuf, PathBuf)> = vec![
        (
            "Claude Code",
            home.join(".claude"),
            home.join(".claude/skills/kalam/SKILL.md"),
        ),
        (
            "Codex",
            home.join(".codex"),
            home.join(".codex/skills/kalam/SKILL.md"),
        ),
        (
            "OpenCode",
            home.join(".config/opencode"),
            home.join(".config/opencode/skills/kalam/SKILL.md"),
        ),
    ];

    let mut installed = 0usize;
    for (label, root, dest) in candidates {
        let should_install = match target {
            AgentTarget::All => root.exists(),
            AgentTarget::Claude => label == "Claude Code",
            AgentTarget::Codex => label == "Codex",
            AgentTarget::Opencode => label == "OpenCode",
            AgentTarget::Print => false,
        };
        if !should_install {
            continue;
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dest, SKILL_MARKDOWN)
            .with_context(|| format!("failed to write {}", dest.display()))?;
        eprintln!("Installed {label} skill -> {}", dest.display());
        installed += 1;
    }

    if installed == 0 {
        eprintln!(
            "No agent config directories found (~/.claude, ~/.codex, ~/.config/opencode). Run `kalam install-skill --agent print` to copy the skill manually."
        );
    }
    Ok(())
}
