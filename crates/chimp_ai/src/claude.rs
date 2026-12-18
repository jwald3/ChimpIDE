//! Anthropic Claude Messages API streaming SSE client (contracts/agent-tools.md §1).

use std::collections::BTreeMap;
use std::process::Command;
use std::time::Duration;

use chimp_core::secrets::{SecretStore, SecretString, credential_ref};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Error, Result};

const DEFAULT_API_BASE: &str = "https://api.anthropic.com";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const MAX_TOKENS: u32 = 64_000;
const MAX_RETRIES: u32 = 3;

/// Credential key inside Windows Credential Manager for Claude API key.
#[must_use]
pub fn api_key_ref() -> String {
    credential_ref("claude", "api-key")
}

/// Authentication mechanism for Claude API calls.
#[derive(Clone, Debug)]
pub enum ClaudeAuth {
    /// `x-api-key` header.
    ApiKey(SecretString),
    /// `Authorization: Bearer` header (OAuth access token, e.g. from `ant auth`).
    BearerToken(SecretString),
}

impl ClaudeAuth {
    /// Resolves credentials in order: explicit `ANTHROPIC_API_KEY` env var → Windows Credential
    /// Manager (`claude:api-key`) → `ant auth print-credentials --access-token`.
    pub fn resolve(store: &SecretStore) -> Result<Self> {
        if let Ok(key) = std::env::var("ANTHROPIC_API_KEY")
            && !key.trim().is_empty()
        {
            return Ok(Self::ApiKey(SecretString::new(key.trim())));
        }
        if let Ok(Some(secret)) = store.get(&api_key_ref())
            && !secret.expose().trim().is_empty()
        {
            return Ok(Self::ApiKey(secret));
        }
        if let Some(token) = fetch_ant_access_token() {
            return Ok(Self::BearerToken(SecretString::new(token)));
        }
        Err(Error::MissingCredentials)
    }
}

fn fetch_ant_access_token() -> Option<String> {
    let mut cmd = Command::new("ant");
    cmd.args(["auth", "print-credentials", "--access-token"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let token = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!token.is_empty()).then_some(token)
}

/// Effort level for `output_config.effort`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effort {
    /// Autonomous multi-step runs.
    High,
    /// Quick single-shot asks / drafting.
    Low,
}

impl Effort {
    const fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Low => "low",
        }
    }
}

/// Tool schema sent in the Messages API `tools` array.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    /// Tool name.
    pub name: String,
    /// Human description for the model.
    pub description: String,
    /// JSON Schema for inputs.
    pub input_schema: Value,
    /// Strict schema enforcement (contracts/agent-tools.md §2).
    pub strict: bool,
    /// Stream tool input JSON eagerly.
    pub eager_input_streaming: bool,
}

/// A base64-encoded image attachment sent natively to Claude Vision (`type: "image"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageAttachment {
    /// Human-readable label shown in the UI (e.g. `"Screenshot #1"` or `"form.png"`).
    pub label: String,
    /// MIME type (`image/png`, `image/jpeg`, `image/webp`, `image/gif`).
    pub media_type: String,
    /// Standard base64-encoded image bytes.
    pub data_base64: String,
}

impl ImageAttachment {
    /// Encodes raw image bytes into a Claude-ready [`ImageAttachment`].
    #[must_use]
    pub fn from_bytes(
        label: impl Into<String>,
        media_type: impl Into<String>,
        bytes: &[u8],
    ) -> Self {
        Self {
            label: label.into(),
            media_type: media_type.into(),
            data_base64: base64_encode(bytes),
        }
    }
}

/// A message in the conversation history.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    /// `"user"` or `"assistant"`.
    pub role: String,
    /// Content blocks (text, image, thinking, tool_use, tool_result, compaction, etc.).
    pub content: Vec<Value>,
}

impl Message {
    /// Plain text user message.
    #[must_use]
    pub fn user_text(text: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: vec![json!({"type": "text", "text": text.into()})],
        }
    }

    /// Multimodal user message with optional Claude Vision image blocks followed by text.
    #[must_use]
    pub fn user_with_images(text: impl Into<String>, images: &[ImageAttachment]) -> Self {
        let mut content = Vec::with_capacity(images.len() + 1);
        for img in images {
            content.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": img.media_type,
                    "data": img.data_base64,
                }
            }));
        }
        content.push(json!({"type": "text", "text": text.into()}));
        Self {
            role: "user".into(),
            content,
        }
    }

    /// User message containing one or more `tool_result` blocks.
    #[must_use]
    pub fn tool_results(results: Vec<Value>) -> Self {
        Self {
            role: "user".into(),
            content: results,
        }
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Options for one Messages API request.
#[derive(Debug, Clone)]
pub struct MessagesRequest {
    /// Model ID, e.g. `claude-opus-5-5`.
    pub model: String,
    /// Stable system prompt.
    pub system: String,
    /// Tool schemas.
    pub tools: Vec<ToolDefinition>,
    /// Full conversation messages.
    pub messages: Vec<Message>,
    /// Reasoning effort (`high` for runs, `low` for drafting).
    pub effort: Effort,
    /// Optional token task budget (for autonomous runs).
    pub task_budget_tokens: Option<u64>,
    /// Whether to include compaction beta header.
    pub enable_compaction: bool,
    /// Max tokens for this response (defaults to 64000).
    pub max_tokens: u32,
}

impl MessagesRequest {
    /// Builds the JSON request body conforming to contracts/agent-tools.md §1.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut output_config = json!({
            "effort": self.effort.as_str(),
        });
        if let Some(total) = self.task_budget_tokens {
            output_config["task_budget"] = json!({
                "type": "tokens",
                "total": total,
            });
        }
        let mut body = json!({
            "model": self.model,
            "max_tokens": self.max_tokens,
            "stream": true,
            "thinking": { "type": "adaptive" },
            "output_config": output_config,
            "fallbacks": "default",
            "cache_control": { "type": "ephemeral" },
            "system": self.system,
            "messages": self.messages,
        });
        if !self.tools.is_empty() {
            body["tools"] = serde_json::to_value(&self.tools).unwrap_or(Value::Array(Vec::new()));
        }
        body
    }

    /// Beta header list required by this request.
    #[must_use]
    pub fn beta_headers(&self) -> Vec<&'static str> {
        let mut betas = vec!["server-side-fallback-2026-07-01"];
        if self.task_budget_tokens.is_some() {
            betas.push("task-budgets-2026-03-13");
        }
        if self.enable_compaction {
            betas.push("compact-2026-01-12");
        }
        betas
    }
}

/// Token usage returned by the Messages API.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnUsage {
    /// Input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Cache read tokens.
    pub cache_read_tokens: u64,
}

/// Normalized stop reason from Claude.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelStopReason {
    /// Model finished normally.
    EndTurn,
    /// Model invoked one or more tools.
    ToolUse,
    /// Output truncated at `max_tokens` (do not execute truncated tool inputs).
    MaxTokens,
    /// Policy refusal.
    Refusal,
    /// Server paused long turn; resend to continue.
    PauseTurn,
    /// Any other stop reason string.
    Other(String),
}

impl ModelStopReason {
    fn parse(raw: &str) -> Self {
        match raw {
            "end_turn" => Self::EndTurn,
            "tool_use" => Self::ToolUse,
            "max_tokens" => Self::MaxTokens,
            "refusal" => Self::Refusal,
            "pause_turn" => Self::PauseTurn,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// A parsed `tool_use` block from the assistant turn.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolUseCall {
    /// Anthropic tool-use block id.
    pub id: String,
    /// Tool name.
    pub name: String,
    /// Parsed JSON input object.
    pub input: Value,
}

/// Full assembled assistant turn from SSE streaming.
#[derive(Debug, Clone)]
pub struct ModelTurn {
    /// Complete content blocks (append verbatim to conversation history).
    pub content: Vec<Value>,
    /// Extracted `tool_use` calls in order.
    pub tool_uses: Vec<ToolUseCall>,
    /// Concatenated text output.
    pub text: String,
    /// Stop reason.
    pub stop_reason: ModelStopReason,
    /// Optional `stop_details` (e.g. refusal explanation).
    pub stop_details: Option<String>,
    /// Token usage for this turn.
    pub usage: TurnUsage,
}

/// HTTP client for Anthropic Messages API.
#[derive(Clone)]
pub struct ClaudeClient {
    http: reqwest::Client,
    base_url: String,
    auth: ClaudeAuth,
}

impl ClaudeClient {
    /// Creates a client targeting `https://api.anthropic.com`.
    pub fn new(auth: ClaudeAuth) -> Result<Self> {
        Self::with_base_url(DEFAULT_API_BASE, auth)
    }

    /// Creates a client targeting a custom base URL (e.g. wiremock in tests).
    pub fn with_base_url(base_url: impl Into<String>, auth: ClaudeAuth) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|e| Error::Http(e.to_string()))?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            auth,
        })
    }

    /// Sends one streaming Messages API request, invoking `on_text` as text deltas arrive.
    pub async fn send_streaming<F>(
        &self,
        req: &MessagesRequest,
        mut on_text: F,
    ) -> Result<ModelTurn>
    where
        F: FnMut(&str) + Send,
    {
        let url = format!("{}/v1/messages", self.base_url);
        let body = req.to_json();
        let headers = self.build_headers(req)?;

        let mut last_err = None;
        for attempt in 0..MAX_RETRIES {
            let resp = self
                .http
                .post(&url)
                .headers(headers.clone())
                .json(&body)
                .send()
                .await;

            match resp {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        return parse_sse_response(response, &mut on_text).await;
                    }
                    let code = status.as_u16();
                    let text = response.text().await.unwrap_or_default();
                    if (code == 429 || code >= 500) && attempt + 1 < MAX_RETRIES {
                        let wait = Duration::from_millis(500 * (1u64 << attempt));
                        tokio::time::sleep(wait).await;
                        last_err = Some(Error::Api {
                            status: code,
                            message: text,
                        });
                        continue;
                    }
                    return Err(Error::Api {
                        status: code,
                        message: text,
                    });
                }
                Err(e) => {
                    if attempt + 1 < MAX_RETRIES {
                        let wait = Duration::from_millis(500 * (1u64 << attempt));
                        tokio::time::sleep(wait).await;
                        last_err = Some(Error::Http(e.to_string()));
                        continue;
                    }
                    return Err(Error::Http(e.to_string()));
                }
            }
        }

        Err(last_err.unwrap_or_else(|| Error::Http("request failed after retries".into())))
    }

    fn build_headers(&self, req: &MessagesRequest) -> Result<HeaderMap> {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            "anthropic-version",
            HeaderValue::from_static(ANTHROPIC_VERSION),
        );
        let betas = req.beta_headers().join(",");
        if !betas.is_empty() {
            headers.insert(
                "anthropic-beta",
                HeaderValue::from_str(&betas).map_err(|e| Error::Http(e.to_string()))?,
            );
        }
        match &self.auth {
            ClaudeAuth::ApiKey(key) => {
                headers.insert(
                    "x-api-key",
                    HeaderValue::from_str(key.expose()).map_err(|e| Error::Http(e.to_string()))?,
                );
            }
            ClaudeAuth::BearerToken(token) => {
                let val = format!("Bearer {}", token.expose());
                headers.insert(
                    reqwest::header::AUTHORIZATION,
                    HeaderValue::from_str(&val).map_err(|e| Error::Http(e.to_string()))?,
                );
            }
        }
        Ok(headers)
    }
}

/// Default `max_tokens` per contract §1.
#[must_use]
pub const fn default_max_tokens() -> u32 {
    MAX_TOKENS
}

/// Parses an Anthropic SSE stream (or non-streaming JSON fallback) into a [`ModelTurn`].
async fn parse_sse_response<F>(
    mut response: reqwest::Response,
    on_text: &mut F,
) -> Result<ModelTurn>
where
    F: FnMut(&str),
{
    let is_json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/json"));

    if is_json {
        let val: Value = response
            .json()
            .await
            .map_err(|e| Error::Protocol(e.to_string()))?;
        return parse_json_message(&val, on_text);
    }

    let mut buffer = String::new();
    let mut blocks: BTreeMap<usize, BlockAccumulator> = BTreeMap::new();
    let mut stop_reason = ModelStopReason::EndTurn;
    let mut stop_details: Option<String> = None;
    let mut usage = TurnUsage::default();

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| Error::Http(e.to_string()))?
    {
        buffer.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(pos) = buffer.find("\n\n").or_else(|| buffer.find("\r\n\r\n")) {
            let sep_len = if buffer[pos..].starts_with("\r\n\r\n") {
                4
            } else {
                2
            };
            let frame = buffer[..pos].to_owned();
            buffer.drain(..pos + sep_len);
            process_sse_frame(
                &frame,
                &mut blocks,
                &mut stop_reason,
                &mut stop_details,
                &mut usage,
                on_text,
            )?;
        }
    }
    if !buffer.trim().is_empty() {
        process_sse_frame(
            &buffer,
            &mut blocks,
            &mut stop_reason,
            &mut stop_details,
            &mut usage,
            on_text,
        )?;
    }

    finalize_turn(blocks, stop_reason, stop_details, usage)
}

#[derive(Debug)]
struct BlockAccumulator {
    block_type: String,
    raw: Value,
    text: String,
    thinking: String,
    signature: String,
    input_json: String,
}

fn process_sse_frame<F>(
    frame: &str,
    blocks: &mut BTreeMap<usize, BlockAccumulator>,
    stop_reason: &mut ModelStopReason,
    stop_details: &mut Option<String>,
    usage: &mut TurnUsage,
    on_text: &mut F,
) -> Result<()>
where
    F: FnMut(&str),
{
    let mut data_lines = Vec::new();
    for line in frame.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(data) = line.strip_prefix("data:") {
            data_lines.push(data.trim_start());
        }
    }
    if data_lines.is_empty() {
        return Ok(());
    }
    let payload = data_lines.join("\n");
    if payload == "[DONE]" {
        return Ok(());
    }
    let event: Value =
        serde_json::from_str(&payload).map_err(|e| Error::Protocol(format!("SSE JSON: {e}")))?;

    match event.get("type").and_then(Value::as_str).unwrap_or("") {
        "message_start" => {
            if let Some(u) = event.pointer("/message/usage") {
                usage.input_tokens += u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                usage.cache_read_tokens += u
                    .get("cache_read_input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
            }
        }
        "content_block_start" => {
            let idx = event
                .get("index")
                .and_then(Value::as_u64)
                .map_or(0, |n| usize::try_from(n).unwrap_or(0));
            let cb = event.get("content_block").cloned().unwrap_or(Value::Null);
            let block_type = cb
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let text = cb
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let thinking = cb
                .get("thinking")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let signature = cb
                .get("signature")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if !text.is_empty() {
                on_text(&text);
            }
            blocks.insert(
                idx,
                BlockAccumulator {
                    block_type,
                    raw: cb,
                    text,
                    thinking,
                    signature,
                    input_json: String::new(),
                },
            );
        }
        "content_block_delta" => {
            let idx = event
                .get("index")
                .and_then(Value::as_u64)
                .map_or(0, |n| usize::try_from(n).unwrap_or(0));
            if let (Some(acc), Some(delta)) = (blocks.get_mut(&idx), event.get("delta")) {
                match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text_delta" => {
                        if let Some(t) = delta.get("text").and_then(Value::as_str) {
                            acc.text.push_str(t);
                            on_text(t);
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = delta.get("thinking").and_then(Value::as_str) {
                            acc.thinking.push_str(t);
                        }
                    }
                    "signature_delta" => {
                        if let Some(s) = delta.get("signature").and_then(Value::as_str) {
                            acc.signature.push_str(s);
                        }
                    }
                    "input_json_delta" => {
                        if let Some(j) = delta.get("partial_json").and_then(Value::as_str) {
                            acc.input_json.push_str(j);
                        }
                    }
                    _ => {}
                }
            }
        }
        "message_delta" => {
            if let Some(sr) = event.pointer("/delta/stop_reason").and_then(Value::as_str) {
                *stop_reason = ModelStopReason::parse(sr);
            }
            if let Some(sd) = event.pointer("/delta/stop_details")
                && !sd.is_null()
            {
                *stop_details = Some(sd.to_string());
            }
            if let Some(u) = event.get("usage") {
                usage.output_tokens += u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
            }
        }
        "error" => {
            let msg = event
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("stream error")
                .to_owned();
            return Err(Error::Api {
                status: 500,
                message: msg,
            });
        }
        _ => {}
    }

    Ok(())
}

fn finalize_turn(
    blocks: BTreeMap<usize, BlockAccumulator>,
    stop_reason: ModelStopReason,
    stop_details: Option<String>,
    usage: TurnUsage,
) -> Result<ModelTurn> {
    let mut content = Vec::new();
    let mut tool_uses = Vec::new();
    let mut full_text = String::new();

    for (_, mut acc) in blocks {
        match acc.block_type.as_str() {
            "text" => {
                full_text.push_str(&acc.text);
                content.push(json!({"type": "text", "text": acc.text}));
            }
            "thinking" => {
                let mut obj = json!({"type": "thinking", "thinking": acc.thinking});
                if !acc.signature.is_empty() {
                    obj["signature"] = Value::String(acc.signature);
                }
                content.push(obj);
            }
            "tool_use" => {
                let id = acc
                    .raw
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let name = acc
                    .raw
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let input = if !acc.input_json.trim().is_empty() {
                    serde_json::from_str(&acc.input_json).unwrap_or_else(|_| {
                        json!({"__parse_error": acc.input_json})
                    })
                } else {
                    acc.raw
                        .get("input")
                        .cloned()
                        .unwrap_or_else(|| json!({}))
                };
                content.push(json!({
                    "type": "tool_use",
                    "id": id,
                    "name": name,
                    "input": input,
                }));
                tool_uses.push(ToolUseCall { id, name, input });
            }
            _ => {
                if !acc.raw.is_null() {
                    if let Some(obj) = acc.raw.as_object_mut()
                        && !acc.text.is_empty()
                    {
                        obj.insert("text".into(), Value::String(acc.text));
                    }
                    content.push(acc.raw);
                }
            }
        }
    }

    Ok(ModelTurn {
        content,
        tool_uses,
        text: full_text,
        stop_reason,
        stop_details,
        usage,
    })
}

fn parse_json_message<F>(val: &Value, on_text: &mut F) -> Result<ModelTurn>
where
    F: FnMut(&str),
{
    let mut content = Vec::new();
    let mut tool_uses = Vec::new();
    let mut full_text = String::new();

    if let Some(arr) = val.get("content").and_then(Value::as_array) {
        for block in arr {
            content.push(block.clone());
            match block.get("type").and_then(Value::as_str).unwrap_or("") {
                "text" => {
                    if let Some(t) = block.get("text").and_then(Value::as_str) {
                        full_text.push_str(t);
                        on_text(t);
                    }
                }
                "tool_use" => {
                    tool_uses.push(ToolUseCall {
                        id: block
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        name: block
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        input: block.get("input").cloned().unwrap_or_else(|| json!({})),
                    });
                }
                _ => {}
            }
        }
    }

    let stop_reason = val
        .get("stop_reason")
        .and_then(Value::as_str)
        .map_or(ModelStopReason::EndTurn, ModelStopReason::parse);
    let stop_details = val
        .get("stop_details")
        .filter(|v| !v.is_null())
        .map(ToString::to_string);
    let usage = TurnUsage {
        input_tokens: val
            .pointer("/usage/input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: val
            .pointer("/usage/output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_read_tokens: val
            .pointer("/usage/cache_read_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    };

    Ok(ModelTurn {
        content,
        tool_uses,
        text: full_text,
        stop_reason,
        stop_details,
        usage,
    })
}
