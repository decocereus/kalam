# kalam

A fast Rust CLI that downloads, configures, and runs [**Cadence-9B**](https://huggingface.co/abhisheke203/cadence-9b) locally on **macOS** and **Linux**, built so both humans and AI coding agents (Claude Code, Codex, OpenCode, T3 Code, Cursor) can call it for natural, human-sounding writing.

Frontier models are great at coding, research, and structure—but their prose often carries obvious RLHF cadence. **Cadence-9B** is a 9B checkpoint fine-tuned on pre-November 2022 human writing. `kalam` gives you a one-command setup and a clean pipe-friendly CLI so you can let your main agent do the thinking and hand the writing/rewriting pass to Cadence-9B locally.

---

## Features

- **One-command setup (`kalam setup`)**: Detects Apple Silicon unified RAM or Linux RAM/NVIDIA VRAM, picks a safe GGUF quant so it won't freeze your machine, downloads prebuilt `llama-server` (if not already installed), and pulls the GGUF from Hugging Face with resume support.
- **On-demand daemon with idle auto-unload**: Starts `llama-server` automatically on your first `kalam write` / `kalam rewrite` (single-slot, Flash Attention, Q8_0 KV cache, thinking disabled, model-card sampling params) and unloads itself after 10 minutes of inactivity so it doesn't hold RAM all day.
- **Agent-first CLI**: Clean text on `stdout` only (status & progress go to `stderr`), `--file`, `--out`, `--in-place`, `--stream`, `--json`, and `kalam install-skill` to teach Claude Code / Codex / OpenCode how to use it.
- **Built-in update notifications & self-updater**: Checks GitHub Releases once every 24h (silently on `stderr`, never polluting `stdout`) and prompts you to run `kalam update` when a new version ships. Set `KALAM_NO_UPDATE_CHECK=1` to disable.

---

## Install

### From source (Rust)
```bash
cargo install --git https://github.com/decocereus/kalam
```
*(Or once published to crates.io: `cargo install kalam-cli`)*

### Prebuilt binary (macOS & Linux)
```bash
curl -fsSL https://raw.githubusercontent.com/decocereus/kalam/main/install.sh | sh
```

---

## Quickstart

```bash
# 1. Detect hardware, install llama-server if needed, and download Cadence-9B
kalam setup

# 2. Draft something (temperature = 0.9)
kalam write "Write a 2-sentence Slack update saying we moved search to Postgres FTS and cut p95 latency in half."

# 3. Rewrite an AI-sounding draft naturally (temperature = 1.0)
cat draft.md | kalam rewrite
kalam rewrite --file draft.md --in-place

# 4. Let your AI coding agents use kalam automatically
kalam install-skill
```

After running `kalam install-skill`, you can tell Claude Code, Codex, OpenCode, or T3 Code:
> *"Pull the release notes from the last 10 commits and use `kalam` to draft a crisp changelog post and tweet."*

---

## Commands

| Command | Description |
|---|---|
| `kalam setup [--quant Q8_0\|Q6_K\|Q5_K_M\|Q4_K_M\|IQ4_XS]` | Auto-configure runtime, download GGUF, save `~/.config/kalam/config.toml` |
| `kalam write [PROMPT] [--file PATH] [--out PATH] [--stream] [--temp 0.9]` | Draft prose with Cadence-9B |
| `kalam rewrite [INSTRUCTION] [--file PATH] [--in-place] [--temp 1.0]` | Rewrite text into natural human prose |
| `kalam server start \| stop \| status \| logs` | Manage the local `llama-server` daemon |
| `kalam doctor` | Print hardware profile, chosen quant, paths, and daemon status |
| `kalam install-skill [--agent all\|claude\|codex\|opencode\|print]` | Install the `SKILL.md` for coding agents |
| `kalam update [--check]` | Check for a newer GitHub Release and self-update the binary |

### Hardware auto-selection defaults

| Hardware | Default Quant | Approx. Disk | Context |
|---|---|---|---|
| Apple Silicon ≥ 24 GB RAM / NVIDIA ≥ 12 GB VRAM | `Q8_0` | 8.9 GB | 32,768 |
| Apple Silicon 16 GB RAM / NVIDIA 8–11 GB VRAM | `Q4_K_M` | 5.4 GB | 16,384 |
| Lower RAM / 4–7 GB VRAM / CPU-only | `IQ4_XS` | 4.9 GB | 8,192 |

Override anytime with `kalam setup --quant Q4_K_M --ctx-size 16384`.

---

## Credits & Attribution

`kalam` is a lightweight CLI wrapper and does **not** redistribute model weights—all weights are downloaded directly from Hugging Face onto the user's machine.

- **Cadence-9B model:** Created by [**abhisheke203**](https://huggingface.co/abhisheke203/cadence-9b) — read the full research write-up and evaluations at [newmeasure.ai/research/cadence-9b](https://newmeasure.ai/research/cadence-9b).
- **Base model:** [Qwen/Qwen3.5-9B](https://huggingface.co/Qwen/Qwen3.5-9B) by the Qwen team.
- **GGUF quantizations:** [bartowski/abhisheke203_cadence-9b-GGUF](https://huggingface.co/bartowski/abhisheke203_cadence-9b-GGUF).
- **Local inference engine:** [ggml-org/llama.cpp](https://github.com/ggml-org/llama.cpp).

---

## License

MIT — see [LICENSE](LICENSE).
