//! Minimal OpenAI-compatible chat client that ADVERTISES tool schemas (function-calling).
//!
//! The kernel's `auto_provider::LiteLlmProvider` streams deltas but never serializes
//! `req.tools` into the request body — so a tool-using coding harness needs its own client.
//! This is the one seam the kernel doesn't provide; everything downstream (banding, sandbox,
//! events) still goes through kernel primitives. Non-streaming: a benchmark wants the whole
//! response + honest token usage, not incremental rendering.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::Config;

/// A message in the OpenAI chat protocol. We keep the full, correct history (including the
/// assistant's own tool-call turns and the matching tool results) — unlike the kernel's
/// reference loop, which folds tool output into plain user text and loses the tool linkage.
#[derive(Clone, Debug)]
pub enum Msg {
    System(String),
    User(String),
    Assistant {
        text: String,
        tool_calls: Vec<ToolCall>,
    },
    Tool {
        call_id: String,
        content: String,
    },
}

/// A tool the model asked to call.
#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Raw JSON argument string as emitted by the model.
    pub arguments: String,
}

/// A tool advertised to the model (name + JSON-Schema for arguments).
#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

/// What one model call returned.
#[derive(Clone, Debug, Default)]
pub struct ChatResult {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub finish: String,
}

pub struct Gateway {
    base: String,
    key: String,
    client: reqwest::Client,
    /// Named OpenAI-compatible endpoints (`[endpoints.<name>]`), name → (base_url, key). Empty
    /// unless [`Gateway::with_endpoints`] was called, so a gateway built without a `Config`
    /// behaves exactly as it did before named routing existed.
    endpoints: BTreeMap<String, (String, Option<String>)>,
}

impl Gateway {
    pub fn new(base: impl Into<String>, key: impl Into<String>) -> Self {
        // Bounding requests is mandatory: without it a hung gateway connection stalls the whole
        // run forever (the network analogue of an unbounded child process). But the bound must
        // NOT be a client-wide total deadline — that covers body consumption too, and a slow
        // local model legitimately streams valid chunks for far longer than any sane total
        // (measured: 13/18 local-lane failures died at exactly the old 120 s total while still
        // streaming). So: connection setup is bounded here; the non-streaming path keeps a
        // per-request total; the streaming path bounds *idle time between bytes* instead.
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self {
            base: base.into(),
            key: key.into(),
            client,
            endpoints: BTreeMap::new(),
        }
    }

    /// Teach this gateway the config's named endpoints, so `<name>/<id>` model ids route to
    /// them. A consuming builder rather than a constructor argument: every call site that has no
    /// `Config` (and every existing test) keeps a gateway that talks only to the default base.
    pub fn with_endpoints(mut self, cfg: &Config) -> Self {
        self.endpoints = cfg
            .endpoints
            .iter()
            .map(|(name, ep)| {
                let key = ep.api_key.clone().filter(|k| !k.trim().is_empty());
                (name.clone(), (ep.base_url.clone(), key))
            })
            .collect();
        self
    }

    /// Where one model id actually goes: `(base_url, api_key, upstream model id)`.
    ///
    /// Routing triggers ONLY when the segment before the first `/` names a configured endpoint.
    /// Gateway model ids legitimately contain slashes (`openai/gpt-4o`, `anthropic/claude-…`), so
    /// treating any slash as a route marker would silently hijack them; an unmatched id goes to
    /// the default base **whole**, exactly as before.
    ///
    /// Only the wire request is affected. The prefixed id stays the harness-visible model
    /// everywhere else (agent, events, reports) — that is what the user typed and what `/model`
    /// must echo back.
    fn route<'a>(&'a self, model: &'a str) -> (&'a str, Option<&'a str>, &'a str) {
        if let Some((name, upstream)) = model.split_once('/')
            && let Some((base, key)) = self.endpoints.get(name)
            && !upstream.is_empty()
        {
            return (base, key.as_deref(), upstream);
        }
        (&self.base, non_empty(&self.key), model)
    }

    /// Same base-URL contract as the kernel (`LITELLM_BASE_URL`, default port 4000),
    /// read through [`crate::envfile::var`] so a `.env` file counts as configuration.
    ///
    /// Process env still wins; the files only fill gaps. Without this, the single most common
    /// first-run failure was a *silent* one: with the key only in `./.env`, autocode fell back
    /// to `http://localhost:4000` and reported a transport error against a host the user never
    /// configured (HARNESS_BEHAVIOR.md §F8). The error therefore names every place we looked —
    /// "not set" is not actionable when there are three of them. The master key is optional at
    /// construction time: a configured keyless named endpoint must be usable without inventing an
    /// unrelated gateway credential. If a caller actually selects the default gateway lane, the
    /// unauthenticated request will surface that endpoint's real response.
    pub fn from_env() -> anyhow::Result<Self> {
        let key = crate::envfile::var("LITELLM_MASTER_KEY").unwrap_or_default();
        let base = crate::envfile::var("LITELLM_BASE_URL")
            .unwrap_or_else(|| "http://localhost:4000".into());
        Ok(Self::new(base, key))
    }

    fn wire_messages(messages: &[Msg]) -> Vec<Value> {
        messages
            .iter()
            .map(|m| match m {
                Msg::System(c) => json!({"role": "system", "content": c}),
                Msg::User(c) => json!({"role": "user", "content": c}),
                Msg::Assistant { text, tool_calls } => {
                    let tcs: Vec<Value> = tool_calls
                        .iter()
                        .map(|t| {
                            json!({
                                "id": t.id,
                                "type": "function",
                                "function": {"name": t.name, "arguments": t.arguments},
                            })
                        })
                        .collect();
                    let mut msg = json!({"role": "assistant", "content": text});
                    if !tcs.is_empty() {
                        msg["tool_calls"] = json!(tcs);
                    }
                    msg
                }
                Msg::Tool { call_id, content } => {
                    json!({"role": "tool", "tool_call_id": call_id, "content": content})
                }
            })
            .collect()
    }

    /// Build the OpenAI chat-completions request body. `stream` toggles SSE mode (and, when set,
    /// asks for a terminal usage frame so token counts survive streaming).
    ///
    /// `temperature` defaults to 0 (deterministic, for benchmark reproducibility) but is
    /// overridable per-process via `AUTOCODE_TEMP` — see [`temperature_override`].
    fn build_body(
        &self,
        model: &str,
        messages: &[Msg],
        tools: &[ToolSpec],
        max_tokens: u32,
        stream: bool,
    ) -> Value {
        let mut body = json!({
            "model": model,
            "messages": Self::wire_messages(messages),
            "temperature": temperature_override(std::env::var("AUTOCODE_TEMP").ok().as_deref()),
            "max_tokens": max_tokens,
            "stream": stream,
        });
        if stream {
            body["stream_options"] = json!({ "include_usage": true });
        }
        if !tools.is_empty() {
            let tool_defs: Vec<Value> = tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.schema,
                        },
                    })
                })
                .collect();
            body["tools"] = json!(tool_defs);
            body["tool_choice"] = json!("auto");
        }
        body
    }

    fn completions_url(base: &str) -> String {
        format!("{}/v1/chat/completions", base.trim_end_matches('/'))
    }

    /// One model call. Advertises `tools`; temperature 0 for benchmark reproducibility.
    pub async fn chat(
        &self,
        model: &str,
        messages: &[Msg],
        tools: &[ToolSpec],
        max_tokens: u32,
    ) -> anyhow::Result<ChatResult> {
        let (base, key, upstream) = self.route(model);
        let body = self.build_body(upstream, messages, tools, max_tokens, false);
        wire_log("req", model, &body);
        let url = Self::completions_url(base);
        // Retry transient failures (429 / 5xx / transport) with backoff so concurrent
        // benchmark load is measured fairly, not as spurious harness failures.
        let mut last_err = String::new();
        for attempt in 0..5u32 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(400 * (1 << (attempt - 1))))
                    .await;
            }
            let sent = authed(
                self.client
                    .post(&url)
                    .timeout(std::time::Duration::from_secs(120)),
                key,
            )
            .json(&body)
            .send()
            .await;
            let resp = match sent {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("transport: {e}");
                    continue;
                }
            };
            let status = resp.status();
            let raw: Value = match resp.json().await {
                Ok(v) => v,
                Err(e) => {
                    last_err = format!("decode: {e}");
                    continue;
                }
            };
            wire_log("resp", model, &raw);
            if status.is_success() {
                return parse_response(&raw);
            }
            let msg = raw
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            last_err = format!("HTTP {status}: {msg}");
            // 4xx other than 429 won't get better on retry.
            if status.as_u16() != 429 && status.is_client_error() {
                break;
            }
        }
        anyhow::bail!("gateway failed after retries: {last_err}")
    }

    /// One cheap, non-retried routability probe for a model id the gateway's `/v1/models` does
    /// not enumerate. `Err(msg)` ONLY on a definitive non-429 4xx (the gateway itself refused
    /// the model) — transport failures, 5xx and timeouts all return `Ok(())`, preserving the
    /// advisory stance: a blip must never block a switch the gateway might route fine.
    pub async fn probe_model(&self, model: &str) -> Result<(), String> {
        let (base, key, upstream) = self.route(model);
        let body = json!({
            "model": upstream,
            "messages": [{"role": "user", "content": "ok"}],
            "max_tokens": 1,
        });
        let sent = authed(
            self.client
                .post(Self::completions_url(base))
                .timeout(std::time::Duration::from_secs(20)),
            key,
        )
        .json(&body)
        .send()
        .await;
        let Ok(resp) = sent else { return Ok(()) };
        let status = resp.status();
        if status.is_client_error() && status.as_u16() != 429 {
            let raw = resp.text().await.unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&raw)
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                        .map(String::from)
                })
                .unwrap_or_else(|| raw.chars().take(200).collect());
            return Err(format!("HTTP {status}: {msg}"));
        }
        Ok(())
    }

    /// Streaming variant of [`Gateway::chat`]: sets `stream:true`, parses the SSE `data:` deltas
    /// incrementally, and invokes `on_delta` as each fragment arrives. The returned `ChatResult`
    /// is byte-for-byte the shape the non-streaming path produces (full text, accumulated
    /// tool-calls, terminal usage), so the caller's downstream logic is identical either way.
    ///
    /// Retry is limited to connection setup: once the first byte of the stream has been consumed
    /// a mid-stream transport error bails rather than replaying (which would double-emit deltas).
    /// Loopback to a local gateway makes mid-stream failure vanishingly rare.
    pub async fn chat_stream(
        &self,
        model: &str,
        messages: &[Msg],
        tools: &[ToolSpec],
        max_tokens: u32,
        mut on_delta: impl FnMut(StreamDelta),
    ) -> anyhow::Result<ChatResult> {
        use futures::StreamExt;
        let (base, key, upstream) = self.route(model);
        let body = self.build_body(upstream, messages, tools, max_tokens, true);
        wire_log("req", model, &body);
        let url = Self::completions_url(base);
        let idle = std::time::Duration::from_secs(stream_idle_secs(
            std::env::var("AUTOCODE_STREAM_IDLE_SECS").ok().as_deref(),
        ));
        let mut last_err = String::new();
        for attempt in 0..5u32 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(400 * (1 << (attempt - 1))))
                    .await;
            }
            // The send future resolves at response *headers*; bound it separately from body
            // consumption (see the idle deadline below for the body).
            let sent = match tokio::time::timeout(
                std::time::Duration::from_secs(120),
                authed(self.client.post(&url), key).json(&body).send(),
            )
            .await
            {
                Ok(r) => r,
                Err(_) => {
                    last_err = "transport: timed out waiting for response headers".into();
                    continue;
                }
            };
            let resp = match sent {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("transport: {e}");
                    continue;
                }
            };
            let status = resp.status();
            if !status.is_success() {
                let raw = resp.text().await.unwrap_or_default();
                wire_log(
                    "err",
                    model,
                    &json!({"status": status.as_u16(), "body": raw}),
                );
                let msg = serde_json::from_str::<Value>(&raw)
                    .ok()
                    .and_then(|v| {
                        v.get("error")
                            .and_then(|e| e.get("message"))
                            .and_then(Value::as_str)
                            .map(String::from)
                    })
                    .unwrap_or_else(|| raw.chars().take(200).collect());
                last_err = format!("HTTP {status}: {msg}");
                if status.as_u16() != 429 && status.is_client_error() {
                    break;
                }
                continue;
            }
            // Success: consume the SSE body. Errors from here on are non-retryable (deltas may
            // already have been emitted).
            let mut state = StreamState::new();
            let mut stream = resp.bytes_stream();
            loop {
                // Idle deadline, not a total one: the timer resets on every received byte, so
                // a model that keeps streaming is never cut off, while a dead connection or a
                // stalled backend still fails in bounded time.
                let item = match tokio::time::timeout(idle, stream.next()).await {
                    Ok(Some(item)) => item,
                    Ok(None) => break,
                    Err(_) => anyhow::bail!(
                        "gateway stream idle for {}s with no bytes (model stalled or connection lost)",
                        idle.as_secs()
                    ),
                };
                let bytes = item?;
                wire_log("chunk", model, &json!(String::from_utf8_lossy(&bytes)));
                for d in state.push(&bytes) {
                    on_delta(d);
                }
            }
            if state.overflowed() {
                anyhow::bail!(
                    "gateway stream carried a line over {} bytes without a newline (not an SSE body?)",
                    MAX_SSE_LINE
                );
            }
            // A stream ending without the `[DONE]` sentinel or any finish_reason is a truncated
            // response (proxy drop presenting as clean EOF) — success here could hand partial
            // tool-call JSON to dispatch. Non-retryable: deltas were already emitted.
            if !state.done() && state.finish_is_empty() {
                anyhow::bail!(
                    "gateway stream ended without terminal sentinel (truncated response)"
                );
            }
            return Ok(state.into_result());
        }
        anyhow::bail!("gateway stream failed after retries: {last_err}")
    }
}

/// Attach bearer auth only when a key is actually configured. Unconditional `bearer_auth` would
/// hand the gateway's master key to whatever local server a named endpoint points at, and the
/// keyless servers this exists for reject an `Authorization` header carrying a token they never
/// issued as readily as they ignore it.
fn authed(req: reqwest::RequestBuilder, key: Option<&str>) -> reqwest::RequestBuilder {
    match key {
        Some(k) => req.bearer_auth(k),
        None => req,
    }
}

/// `Some(s)` unless `s` is empty — an empty credential is an absent one, not a token to send.
fn non_empty(s: &str) -> Option<&str> {
    (!s.trim().is_empty()).then_some(s)
}

/// Resolve the planner sampling temperature: `AUTOCODE_TEMP` overrides the default (`0.0`,
/// deterministic for benchmark reproducibility) when it parses as a float, clamped to
/// `0.0..=1.0`. Unset or unparseable keeps the default unchanged — never a hard error, since a
/// malformed override should degrade to the safe default rather than break every model call. Pure
/// and free of the env read itself so it is directly unit-testable.
fn temperature_override(raw: Option<&str>) -> f32 {
    raw.and_then(|s| s.trim().parse::<f32>().ok())
        .map(|t| t.clamp(0.0, 1.0))
        .unwrap_or(0.0)
}

/// Streaming idle deadline in seconds: how long the stream may go with NO bytes before the
/// turn is declared dead. Default 300 — cold local backends can spend minutes in prompt
/// processing before the first chunk, and every request the old 120 s *total* deadline let
/// through also passes a 300 s idle deadline. `AUTOCODE_STREAM_IDLE_SECS` overrides, floored
/// at 10 so a typo cannot make every stream fail instantly. Pure for unit-testability.
fn stream_idle_secs(raw: Option<&str>) -> u64 {
    raw.and_then(|s| s.trim().parse::<u64>().ok())
        .map(|v| v.max(10))
        .unwrap_or(300)
}

/// Longest tolerated SSE line. Real frames top out around a few hundred KB even for a whole
/// response in one frame; a body that exceeds this without a newline is not an SSE stream.
const MAX_SSE_LINE: usize = 8 * 1024 * 1024;

/// Record one raw model-traffic record. ON BY DEFAULT — see [`crate::debuglog`] for the layout
/// and the off switch.
///
/// This is the only place the *unparsed* model traffic is observable: request bodies, every SSE
/// chunk verbatim (so `reasoning_content`, tool-call fragments and the terminal usage frame are
/// all preserved even though the parser above only keeps text + tool calls), and error bodies.
/// Benchmark runs pair it with the kernel event stream to reconstruct a turn token by token.
fn wire_log(dir: &str, model: &str, payload: &Value) {
    crate::debuglog::record("gateway", dir, &json!({"model": model, "body": payload}));
}

/// A single incremental delta surfaced by the SSE parser. `Text` is renderable live;
/// `ToolCall` fragments accumulate into the final `ChatResult` but are NOT surfaced as
/// live `model_chunk` events (see [`Gateway::chat_stream`] scope note).
#[derive(Clone, Debug, PartialEq)]
pub enum StreamDelta {
    Text(String),
    ToolCall { index: usize, args: String },
}

/// Incremental accumulator for an OpenAI streaming chat completion. Pure and byte-oriented so
/// it survives reads that split a line — or a multi-byte UTF-8 char — across chunk boundaries
/// (a `\n` byte never falls inside a UTF-8 char, so every completed line decodes cleanly).
/// The final [`StreamState::into_result`] reproduces exactly the [`ChatResult`] the
/// non-streaming [`parse_response`] would have built, so the agent loop's downstream logic
/// is unchanged whether or not the turn streamed.
#[derive(Default)]
pub struct StreamState {
    buf: Vec<u8>,
    /// Bytes of `buf` already scanned for a newline — keeps repeated pushes of a long
    /// partial line linear instead of quadratic.
    scan_from: usize,
    /// Set when a single line exceeded [`MAX_SSE_LINE`]; the stream is not usable SSE.
    overflowed: bool,
    text: String,
    tool_calls: Vec<ToolCall>,
    input_tokens: u32,
    output_tokens: u32,
    finish: String,
    done: bool,
}

impl StreamState {
    pub fn new() -> Self {
        Self::default()
    }

    /// True once a `data: [DONE]` sentinel has been seen.
    pub fn done(&self) -> bool {
        self.done
    }

    /// True when no frame carried a `finish_reason` — together with a missing `[DONE]`,
    /// the signature of a truncated stream.
    pub fn finish_is_empty(&self) -> bool {
        self.finish.is_empty()
    }

    /// True when a single buffered line blew past [`MAX_SSE_LINE`] — the body is not SSE
    /// (or is hostile) and the caller should fail the stream rather than trust the parse.
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// Feed a raw byte chunk (as received off the socket). Returns the deltas parsed from the
    /// complete SSE `data:` lines this chunk completed; an incomplete trailing line is buffered
    /// for the next call.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<StreamDelta> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        loop {
            let Some(rel) = self.buf[self.scan_from..].iter().position(|&b| b == b'\n') else {
                self.scan_from = self.buf.len();
                break;
            };
            let pos = self.scan_from + rel;
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            self.scan_from = 0;
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                self.done = true;
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                self.ingest(&v, &mut out);
            }
        }
        // A "line" that never terminates is not SSE — cap it instead of buffering the whole
        // body (a proxy answering a stream:true request with one giant JSON body, or garbage).
        if self.buf.len() > MAX_SSE_LINE {
            self.buf.clear();
            self.scan_from = 0;
            self.overflowed = true;
        }
        out
    }

    fn ingest(&mut self, v: &Value, out: &mut Vec<StreamDelta>) {
        // With stream_options.include_usage the terminal frame carries usage + empty choices.
        if let Some(u) = v.get("usage") {
            if let Some(p) = u.get("prompt_tokens").and_then(Value::as_u64) {
                self.input_tokens = p as u32;
            }
            if let Some(c) = u.get("completion_tokens").and_then(Value::as_u64) {
                self.output_tokens = c as u32;
            }
        }
        let Some(choice) = v.get("choices").and_then(|c| c.get(0)) else {
            return;
        };
        if let Some(fr) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish = fr.to_string();
        }
        let Some(delta) = choice.get("delta") else {
            return;
        };
        if let Some(t) = delta.get("content").and_then(Value::as_str) {
            if !t.is_empty() {
                self.text.push_str(t);
                out.push(StreamDelta::Text(t.to_string()));
            }
        }
        if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
            for tc in tcs {
                // Indices arrive 0,1,2,… in well-formed streams; tolerate modest sparseness
                // (some emulators skip indices) but clamp absurd jumps so one malformed frame
                // ("index": 1e11) cannot force an unbounded allocation. A clamped index appends
                // a fresh slot, which the collision guard below already handles correctly.
                let raw_index = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let index = if raw_index > self.tool_calls.len() + 32 {
                    self.tool_calls.len()
                } else {
                    raw_index
                };
                while self.tool_calls.len() <= index {
                    self.tool_calls.push(ToolCall {
                        id: String::new(),
                        name: String::new(),
                        arguments: String::new(),
                    });
                }
                // B3/Fix1 — index-collision guard (the C2 garbling root cause). Upstream
                // stream emulators (vLLM/SGLang on qwen-coder-style tool-call emission) can
                // reuse one `index` for two DISTINCT calls, which silently concatenated names
                // and arguments into one mangled call (`read_fileedit_file…`). In well-formed
                // OpenAI streaming `id` and `function.name` arrive ONLY on the FIRST delta of
                // each call; every later delta carries only `function.arguments` fragments and
                // an unchanged id. So either (a) a non-empty `id` that differs from the slot's
                // already-set non-empty id, or (b) a non-empty `function.name` arriving on a
                // slot that already has a name, is definitive evidence of a NEW call reusing
                // this index — push a fresh slot and target it instead of merging.
                let incoming_id = tc
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let incoming_name = tc
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let slot_id = self.tool_calls[index].id.clone();
                let slot_has_name = !self.tool_calls[index].name.is_empty();
                let id_collision =
                    incoming_id.is_some_and(|id| !slot_id.is_empty() && id != slot_id.as_str());
                let name_collision = incoming_name.is_some() && slot_has_name;
                let target = if id_collision || name_collision {
                    self.tool_calls.push(ToolCall {
                        id: String::new(),
                        name: String::new(),
                        arguments: String::new(),
                    });
                    self.tool_calls.len() - 1
                } else {
                    index
                };
                let slot = &mut self.tool_calls[target];
                if let Some(id) = incoming_id {
                    slot.id = id.to_string();
                }
                let func = tc.get("function");
                if let Some(n) = incoming_name {
                    slot.name.push_str(n);
                }
                if let Some(a) = func
                    .and_then(|f| f.get("arguments"))
                    .and_then(Value::as_str)
                {
                    if !a.is_empty() {
                        slot.arguments.push_str(a);
                        out.push(StreamDelta::ToolCall {
                            index: target,
                            args: a.to_string(),
                        });
                    }
                }
            }
        }
    }

    /// Finalize into the same `ChatResult` shape the non-streaming path produces.
    pub fn into_result(mut self) -> ChatResult {
        self.tool_calls.retain(|t| !t.name.is_empty());
        for (i, t) in self.tool_calls.iter_mut().enumerate() {
            if t.id.is_empty() {
                t.id = format!("call_{i}");
            }
        }
        let finish = if !self.finish.is_empty() {
            self.finish
        } else if self.tool_calls.is_empty() {
            "stop".into()
        } else {
            "tool_calls".into()
        };
        ChatResult {
            text: self.text,
            tool_calls: self.tool_calls,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            finish,
        }
    }
}

/// Parse a non-streaming chat completion (pure — unit-tested offline).
pub fn parse_response(raw: &Value) -> anyhow::Result<ChatResult> {
    #[derive(Deserialize)]
    struct Usage {
        #[serde(default)]
        prompt_tokens: u32,
        #[serde(default)]
        completion_tokens: u32,
    }
    let usage: Usage = raw
        .get("usage")
        .and_then(|u| serde_json::from_value(u.clone()).ok())
        .unwrap_or(Usage {
            prompt_tokens: 0,
            completion_tokens: 0,
        });

    let choice = raw
        .get("choices")
        .and_then(|c| c.get(0))
        .ok_or_else(|| anyhow::anyhow!("no choices in response"))?;
    let message = choice.get("message");
    let text = message
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let finish = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .unwrap_or("stop")
        .to_string();

    let mut tool_calls = Vec::new();
    if let Some(arr) = message
        .and_then(|m| m.get("tool_calls"))
        .and_then(Value::as_array)
    {
        for (i, tc) in arr.iter().enumerate() {
            let func = tc.get("function");
            let name = func
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let arguments = func
                .and_then(|f| f.get("arguments"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let id = tc
                .get("id")
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| format!("call_{i}"));
            if !name.is_empty() {
                tool_calls.push(ToolCall {
                    id,
                    name,
                    arguments,
                });
            }
        }
    }

    Ok(ChatResult {
        text,
        tool_calls,
        input_tokens: usage.prompt_tokens,
        output_tokens: usage.completion_tokens,
        finish,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temperature_override_defaults_and_clamps() {
        // Unset ⇒ the unchanged default.
        assert_eq!(temperature_override(None), 0.0);
        // Invalid ⇒ ignored, falls back to the default.
        assert_eq!(temperature_override(Some("not-a-number")), 0.0);
        // A valid value in range passes through.
        assert_eq!(temperature_override(Some("0.7")), 0.7);
        // Out-of-range values clamp rather than passing through unchecked.
        assert_eq!(temperature_override(Some("5")), 1.0);
        assert_eq!(temperature_override(Some("-2")), 0.0);
    }

    // ---- named endpoint routing ----

    /// The motivating case: a keyless local hub, alongside a keyed endpoint.
    fn routed_gateway() -> Gateway {
        let endpoints = [
            (
                "localhub".to_string(),
                crate::config::Endpoint {
                    base_url: "http://127.0.0.1:39876".into(),
                    api_key: None,
                },
            ),
            (
                "keyed".to_string(),
                crate::config::Endpoint {
                    base_url: "https://api.example".into(),
                    api_key: Some("sk-endpoint".into()),
                },
            ),
        ]
        .into_iter()
        .collect();
        let cfg = Config {
            endpoints,
            ..Config::default()
        };
        Gateway::new("http://localhost:4000", "gw-key").with_endpoints(&cfg)
    }

    #[test]
    fn endpoint_prefix_routes_to_its_base_with_the_name_stripped() {
        let gw = routed_gateway();
        let (base, key, upstream) = gw.route("localhub/gguf-fara1-5-27b-iq2-m");
        assert_eq!(base, "http://127.0.0.1:39876");
        assert_eq!(
            upstream, "gguf-fara1-5-27b-iq2-m",
            "the prefix is not sent upstream"
        );
        // Keyless by config ⇒ no credential at all (not an empty bearer).
        assert_eq!(key, None);

        let (base, key, upstream) = gw.route("keyed/some-model");
        assert_eq!(base, "https://api.example");
        assert_eq!(key, Some("sk-endpoint"));
        assert_eq!(upstream, "some-model");
    }

    #[test]
    fn a_slash_that_names_no_endpoint_reaches_the_default_gateway_unchanged() {
        let gw = routed_gateway();
        // LiteLLM ids legitimately contain slashes — routing on the mere presence of one would
        // hijack every provider-qualified id and truncate it.
        for model in [
            "openai/gpt-4o",
            "anthropic/claude-sonnet-4",
            "a/b/c",
            "localhub/",
        ] {
            let (base, key, upstream) = gw.route(model);
            assert_eq!(
                base, "http://localhost:4000",
                "{model} must stay on the gateway"
            );
            assert_eq!(key, Some("gw-key"));
            assert_eq!(upstream, model, "{model} must be passed through whole");
        }
        // The unprefixed case is unchanged too.
        assert_eq!(
            gw.route("coding"),
            ("http://localhost:4000", Some("gw-key"), "coding")
        );
    }

    #[test]
    fn an_empty_key_is_an_absent_key_on_both_lanes() {
        // Blank credentials must not become `Authorization: Bearer ` — that is a 401 waiting
        // to happen against servers that parse the header they were sent.
        let endpoints = [(
            "blank".to_string(),
            crate::config::Endpoint {
                base_url: "http://local".into(),
                api_key: Some("   ".into()),
            },
        )]
        .into_iter()
        .collect();
        let gw = Gateway::new("http://localhost:4000", "").with_endpoints(&Config {
            endpoints,
            ..Config::default()
        });
        assert_eq!(gw.route("blank/m").1, None);
        assert_eq!(gw.route("coding").1, None);
    }

    /// End-to-end over real sockets: the keyless endpoint gets the stripped id and NO
    /// `Authorization` header, while a slash-carrying gateway id still goes to the default base
    /// whole, authenticated. Mock server built from `axum` (already a dependency), as in
    /// `tests/model_routing.rs`.
    #[tokio::test]
    async fn keyless_endpoint_request_omits_authorization_and_sends_the_upstream_id() {
        use std::sync::{Arc, Mutex};

        /// (authorization header, request-body model) per received request.
        type Seen = Arc<Mutex<Vec<(Option<String>, String)>>>;

        async fn handler(
            axum::extract::State(seen): axum::extract::State<Seen>,
            headers: axum::http::HeaderMap,
            axum::Json(body): axum::Json<Value>,
        ) -> axum::Json<Value> {
            let auth = headers
                .get("authorization")
                .map(|v| v.to_str().unwrap_or_default().to_string());
            let model = body
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            seen.lock().unwrap().push((auth, model));
            axum::Json(json!({
                "choices": [{"message": {"content": "ok"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1},
            }))
        }

        async fn start() -> (Seen, String) {
            let seen: Seen = Arc::new(Mutex::new(Vec::new()));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let router = axum::Router::new()
                .route("/v1/chat/completions", axum::routing::post(handler))
                .with_state(Arc::clone(&seen));
            tokio::spawn(async move {
                let _ = axum::serve(listener, router).await;
            });
            (seen, format!("http://127.0.0.1:{port}"))
        }

        let (hub_seen, hub_url) = start().await;
        let (gw_seen, gw_url) = start().await;
        let endpoints = [(
            "localhub".to_string(),
            crate::config::Endpoint {
                base_url: hub_url,
                api_key: None,
            },
        )]
        .into_iter()
        .collect();
        let gw = Gateway::new(gw_url, "gw-key").with_endpoints(&Config {
            endpoints,
            ..Config::default()
        });

        let msgs = [Msg::User("hi".into())];
        gw.chat("localhub/fara-1-5-27b", &msgs, &[], 16)
            .await
            .unwrap();
        gw.chat("openai/gpt-4o", &msgs, &[], 16).await.unwrap();

        assert_eq!(
            hub_seen.lock().unwrap().as_slice(),
            [(None, "fara-1-5-27b".to_string())],
            "the local hub must be reached keyless, with the prefix stripped"
        );
        assert_eq!(
            gw_seen.lock().unwrap().as_slice(),
            [(
                Some("Bearer gw-key".to_string()),
                "openai/gpt-4o".to_string()
            )],
            "a provider-qualified id stays on the gateway, whole and authenticated"
        );
    }

    #[test]
    fn parses_tool_call_response() {
        let raw = json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "content": "",
                    "tool_calls": [{
                        "id": "abc",
                        "type": "function",
                        "function": {"name": "read_file", "arguments": "{\"path\":\"a.py\"}"}
                    }]
                }
            }],
            "usage": {"prompt_tokens": 12, "completion_tokens": 7}
        });
        let r = parse_response(&raw).unwrap();
        assert_eq!(r.tool_calls.len(), 1);
        assert_eq!(r.tool_calls[0].name, "read_file");
        assert_eq!(r.tool_calls[0].arguments, "{\"path\":\"a.py\"}");
        assert_eq!(r.input_tokens, 12);
        assert_eq!(r.output_tokens, 7);
        assert_eq!(r.finish, "tool_calls");
    }

    #[test]
    fn parses_plain_text_response() {
        let raw = json!({
            "choices": [{"finish_reason": "stop", "message": {"content": "done"}}],
            "usage": {"prompt_tokens": 3, "completion_tokens": 1}
        });
        let r = parse_response(&raw).unwrap();
        assert!(r.tool_calls.is_empty());
        assert_eq!(r.text, "done");
    }

    // ---- SSE streaming parser ----

    /// A canonical text-only stream: three content deltas, a finish frame, a terminal usage
    /// frame (stream_options.include_usage), then [DONE].
    fn text_sse() -> &'static str {
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\
         data: {\"choices\":[{\"delta\":{\"content\":\"lo \"}}]}\n\
         data: {\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\
         data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\
         data: {\"choices\":[],\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":3}}\n\
         data: [DONE]\n"
    }

    #[test]
    fn stream_parses_text_deltas_in_one_read() {
        let mut st = StreamState::new();
        let deltas = st.push(text_sse().as_bytes());
        assert_eq!(
            deltas,
            vec![
                StreamDelta::Text("Hel".into()),
                StreamDelta::Text("lo ".into()),
                StreamDelta::Text("world".into()),
            ]
        );
        assert!(st.done());
        let r = st.into_result();
        assert_eq!(r.text, "Hello world");
        assert_eq!(r.finish, "stop");
        assert_eq!(r.input_tokens, 11);
        assert_eq!(r.output_tokens, 3);
        assert!(r.tool_calls.is_empty());
    }

    #[test]
    fn stream_survives_splits_across_reads() {
        // Feed the exact same bytes one byte at a time — lines (and a multi-byte char) are
        // split at every possible boundary; the accumulated result must be identical.
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"caf\u{00e9}\"}}]}\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\" ok\"}}]}\n\
                   data: [DONE]\n";
        let mut st = StreamState::new();
        let mut text = String::new();
        for b in sse.as_bytes() {
            for d in st.push(&[*b]) {
                if let StreamDelta::Text(t) = d {
                    text.push_str(&t);
                }
            }
        }
        assert!(st.done());
        assert_eq!(text, "caf\u{00e9} ok");
        assert_eq!(st.into_result().text, "caf\u{00e9} ok");
    }

    #[test]
    fn stream_accumulates_tool_call_fragments() {
        // Tool-call name + argument fragments arrive split across frames, keyed by index.
        let sse = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_x\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"pa\"}}]}}]}\n\
                   data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"th\\\":\\\"a.py\\\"}\"}}]}}]}\n\
                   data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\
                   data: [DONE]\n";
        let mut st = StreamState::new();
        st.push(sse.as_bytes());
        let r = st.into_result();
        assert!(r.text.is_empty());
        assert_eq!(r.tool_calls.len(), 1);
        assert_eq!(r.tool_calls[0].id, "call_x");
        assert_eq!(r.tool_calls[0].name, "read_file");
        assert_eq!(r.tool_calls[0].arguments, "{\"path\":\"a.py\"}");
        assert_eq!(r.finish, "tool_calls");
    }

    #[test]
    fn stream_index_collision_on_reused_index_splits_into_separate_calls() {
        // B3/Fix1: upstream reuses index 0 for two distinct calls carrying different ids.
        // Pre-fix this concatenated both into one mangled call; post-fix they split cleanly.
        let sse = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.py\\\"}\"}}]}}]}\n\
                   data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_b\",\"function\":{\"name\":\"edit_file\",\"arguments\":\"{\\\"path\\\":\\\"b.py\\\"}\"}}]}}]}\n\
                   data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\
                   data: [DONE]\n";
        let mut st = StreamState::new();
        st.push(sse.as_bytes());
        let r = st.into_result();
        assert_eq!(r.tool_calls.len(), 2, "two distinct calls must NOT merge");
        assert_eq!(r.tool_calls[0].name, "read_file");
        assert_eq!(r.tool_calls[0].arguments, "{\"path\":\"a.py\"}");
        assert_eq!(r.tool_calls[1].name, "edit_file");
        assert_eq!(r.tool_calls[1].arguments, "{\"path\":\"b.py\"}");
    }

    #[test]
    fn stream_index_collision_on_name_boundary_splits_heterogeneous() {
        // B3/Fix1: no ids carried, but a second complete name arrives at a slot that already
        // has a name — a new call reusing the index. In well-formed streaming a name appears
        // ONLY on a call's first delta, so this is definitive evidence of a second call.
        let sse = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.py\\\"}\"}}]}}]}\n\
                   data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"b.py\\\"}\"}}]}}]}\n\
                   data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\
                   data: [DONE]\n";
        let mut st = StreamState::new();
        st.push(sse.as_bytes());
        let r = st.into_result();
        assert_eq!(
            r.tool_calls.len(),
            2,
            "heterogeneous same-index calls must split"
        );
        assert_eq!(r.tool_calls[0].arguments, "{\"path\":\"a.py\"}");
        assert_eq!(r.tool_calls[1].arguments, "{\"path\":\"b.py\"}");
        assert_eq!(r.tool_calls[0].name, "read_file");
        assert_eq!(r.tool_calls[1].name, "read_file");
    }

    #[test]
    fn stream_idle_secs_defaults_floors_and_overrides() {
        assert_eq!(stream_idle_secs(None), 300);
        assert_eq!(stream_idle_secs(Some("garbage")), 300);
        assert_eq!(stream_idle_secs(Some("600")), 600);
        // Floor: a typo ("1") must not make every stream die instantly.
        assert_eq!(stream_idle_secs(Some("1")), 10);
    }

    #[test]
    fn stream_caps_a_neverending_line_instead_of_buffering_it() {
        // A stream:true request answered with one giant newline-free body must not buffer
        // unboundedly; it flags overflow and the caller fails the stream.
        let mut st = StreamState::new();
        let chunk = vec![b'x'; 1024 * 1024];
        for _ in 0..9 {
            assert!(st.push(&chunk).is_empty());
        }
        assert!(st.overflowed());
        assert!(st.buf.is_empty(), "overflowed buffer must be released");
        // Well-formed lines still cap-check cleanly (no overflow flagged).
        let mut ok = StreamState::new();
        ok.push(text_sse().as_bytes());
        assert!(!ok.overflowed());
    }

    #[test]
    fn stream_clamps_absurd_tool_call_index() {
        // One malformed frame with a huge index must not allocate 100 G slots — it clamps to
        // an append, and the call still comes out whole.
        let sse = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":100000000000,\"id\":\"call_a\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.py\\\"}\"}}]}}]}\n\
                   data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\
                   data: [DONE]\n";
        let mut st = StreamState::new();
        st.push(sse.as_bytes());
        let r = st.into_result();
        assert_eq!(r.tool_calls.len(), 1);
        assert_eq!(r.tool_calls[0].name, "read_file");
    }

    #[test]
    fn stream_infers_finish_when_absent() {
        // No finish_reason, no usage frame — text still accumulates; finish defaults to "stop".
        let mut st = StreamState::new();
        st.push(b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n");
        assert!(!st.done());
        let r = st.into_result();
        assert_eq!(r.text, "hi");
        assert_eq!(r.finish, "stop");
    }
}
