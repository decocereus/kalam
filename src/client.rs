use crate::config::{Config, MODEL_ALIAS};
use crate::daemon;
use anyhow::{Context, Result};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct GenerateRequest {
    pub system: Option<String>,
    pub user: String,
    pub temperature: f64,
    pub max_tokens: u32,
    pub stream: bool,
}

#[derive(Debug, Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Debug, Serialize)]
struct ChatCompletionPayload<'a> {
    model: &'a str,
    messages: Vec<ChatMessage<'a>>,
    temperature: f64,
    top_p: f64,
    min_p: f64,
    repeat_penalty: f64,
    max_tokens: u32,
    stream: bool,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<Choice>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    message: ResponseMessage,
}

#[derive(Debug, Deserialize)]
struct ResponseMessage {
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StreamChunk {
    choices: Vec<StreamChoice>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    delta: StreamDelta,
}

#[derive(Debug, Deserialize)]
struct StreamDelta {
    content: Option<String>,
}

pub fn generate(cfg: &Config, req: &GenerateRequest) -> Result<String> {
    let _ = daemon::touch_last_used();

    let mut messages = Vec::new();
    if let Some(sys) = &req.system
        && !sys.trim().is_empty()
    {
        messages.push(ChatMessage {
            role: "system",
            content: sys.as_str(),
        });
    }
    messages.push(ChatMessage {
        role: "user",
        content: req.user.as_str(),
    });

    let payload = ChatCompletionPayload {
        model: MODEL_ALIAS,
        messages,
        temperature: req.temperature,
        top_p: 1.0,
        min_p: 0.05,
        repeat_penalty: 1.02,
        max_tokens: req.max_tokens,
        stream: req.stream,
    };

    let client = Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .context("failed to build HTTP client")?;

    let url = format!("{}/v1/chat/completions", cfg.base_url());
    let resp = client
        .post(&url)
        .json(&payload)
        .send()
        .with_context(|| format!("failed to contact local kalam server at {url}"))?
        .error_for_status()
        .context("local kalam server returned an error")?;

    let output = if req.stream {
        let mut full = String::new();
        let reader = BufReader::new(resp);
        let mut stdout = std::io::stdout().lock();
        for line in reader.lines() {
            let line = line?;
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            let trimmed = data.trim();
            if trimmed == "[DONE]" {
                break;
            }
            if let Ok(chunk) = serde_json::from_str::<StreamChunk>(trimmed)
                && let Some(piece) = chunk
                    .choices
                    .first()
                    .and_then(|c| c.delta.content.as_deref())
            {
                stdout.write_all(piece.as_bytes())?;
                stdout.flush()?;
                full.push_str(piece);
            }
        }
        if !full.ends_with('\n') {
            stdout.write_all(b"\n")?;
            stdout.flush()?;
        }
        full
    } else {
        let parsed: ChatCompletionResponse = resp
            .json()
            .context("failed to parse completion JSON from llama-server")?;
        parsed
            .choices
            .first()
            .and_then(|c| c.message.content.clone())
            .unwrap_or_default()
            .trim()
            .to_string()
    };

    let _ = daemon::touch_last_used();
    Ok(output)
}
