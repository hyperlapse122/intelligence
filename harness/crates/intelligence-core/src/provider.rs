//! Wire formats of the providers a route may name. Pure: the host owns the request and the key.
//!
//! The run engine speaks chat completions. `encode` turns its request into the provider's request and
//! `reply` turns the answer back. Reasoning travels as an opaque `replay` on the assistant message.
use crate::usage::Usage;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Anthropic,
    OpenRouter,
}

/// Bytes of a reply that a host reads. The longest text fits with escapes and reasoning.
pub const REPLY_LIMIT: usize = 1024 * 1024;

/// The code of AI Gateway for a request that it passed on without getting an answer.
const NO_ANSWER: u32 = 2005;

/// What came of a model call. A provider also charges for calls without an answer, so what it
/// reported as used stands apart from how the call ended.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reply {
    pub usage: Usage,
    pub end: End,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum End {
    /// The assistant message of chat completions.
    Answered(Value),
    /// The model ran, but it declined, was cut off or broke the protocol.
    Rejected(String),
    /// An error status that does not speak of an answer.
    Failed(String),
    /// No model ran, but another one may.
    Busy(String),
    /// A model may have run, and charged for it, but its whole answer did not arrive.
    Uncertain,
}
impl From<End> for Reply {
    fn from(end: End) -> Self {
        let usage = Usage::default();
        Self { usage, end }
    }
}

/// The kinds of error that each provider documents. Any other text in their place could quote the
/// prompt or a key.
const ANTHROPIC_ERRORS: [&str; 11] = [
    "invalid_request_error",
    "authentication_error",
    "billing_error",
    "permission_error",
    "not_found_error",
    "conflict_error",
    "request_too_large",
    "rate_limit_error",
    "api_error",
    "timeout_error",
    "overloaded_error",
];
const OPENROUTER_ERRORS: [&str; 27] = [
    "context_length_exceeded",
    "max_tokens_exceeded",
    "token_limit_exceeded",
    "string_too_long",
    "authentication",
    "permission_denied",
    "payment_required",
    "rate_limit_exceeded",
    "provider_overloaded",
    "provider_unavailable",
    "invalid_request",
    "invalid_prompt",
    "not_found",
    "precondition_failed",
    "payload_too_large",
    "unprocessable",
    "content_policy_violation",
    "refusal",
    "invalid_image",
    "image_too_large",
    "image_too_small",
    "unsupported_image_format",
    "image_not_found",
    "image_download_failed",
    "server",
    "timeout",
    "unmapped",
];

/// The fields in which OpenRouter returns reasoning, the most exact one first.
const REASONING: [&str; 3] = ["reasoning_details", "reasoning", "reasoning_content"];

/// OpenRouter may forward a prompt only to endpoints that do not collect user data. It allows
/// the others unless a request says otherwise, so every request body carries this.
fn openrouter_policy() -> Value {
    json!({"data_collection":"deny"})
}

/// The path of [`embedding`] below the address of OpenRouter, the only provider with embeddings.
pub const EMBEDDINGS: &str = "embeddings";

/// `dimensions` asks for a shorter vector than the model returns by itself.
pub fn embedding(model: &str, input: &str, dimensions: Option<u32>) -> Value {
    let mut body = json!({"model":model,"input":input,"encoding_format":"float","provider":openrouter_policy()});
    if let Some(dimensions) = dimensions {
        body["dimensions"] = json!(dimensions);
    }
    body
}

impl Provider {
    pub const ANTHROPIC_VERSION: &str = "2026-10-21";
    /// The address for a host that calls the provider itself. A gateway has its own.
    pub fn address(self) -> &'static str {
        match self {
            Self::Anthropic => "https://api.anthropic.com",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
        }
    }
    /// The path of a completion below the address of the provider or its gateway.
    pub fn completions(self) -> &'static str {
        match self {
            Self::Anthropic => "v1/messages",
            Self::OpenRouter => "chat/completions",
        }
    }

    /// `body` is the engine's request after `Target::prepare`.
    pub fn encode(self, body: &Value) -> Result<Value, &'static str> {
        const BAD: &str = "Invalid completion request";
        let model = body["model"].as_str().ok_or(BAD)?;
        let limit = body["max_tokens"].as_u64().ok_or(BAD)?;
        let messages = body["messages"].as_array().ok_or(BAD)?;
        let effort = &body["reasoning_effort"];
        let mut out = json!({"model":model,"stream":body["stream"]});
        match self {
            Self::Anthropic => {
                out["max_tokens"] = json!(limit);
                let (system, turns) = turns(messages)?;
                if !system.is_empty() {
                    out["system"] = json!(system);
                }
                out["messages"] = json!(turns);
                if !effort.is_null() {
                    out["output_config"] = json!({"effort":effort});
                }
                if let Some(tools) = body["tools"].as_array() {
                    out["tools"] = tools
                        .iter()
                        .map(|t| {
                            let f = &t["function"];
                            json!({"name":f["name"],"description":f["description"],"input_schema":f["parameters"]})
                        })
                        .collect();
                    // Each step of a tool loop sends the whole history again.
                    out["cache_control"] = json!({"type":"ephemeral"});
                }
                if body["tool_choice"] == "none" {
                    out["tool_choice"] = json!({"type":"none"});
                }
            }
            Self::OpenRouter => {
                // Reasoning is only valid for the model that wrote it.
                let same = messages
                    .iter()
                    .filter_map(|m| m.get("replay"))
                    .all(|r| r["provider"] == json!(self) && r["model"] == model);
                out["messages"] = messages
                    .iter()
                    .map(|m| {
                        let mut m = m.clone();
                        let replay = m.as_object_mut().and_then(|m| m.remove("replay"));
                        if let Some(fields) = replay.filter(|_| same) {
                            for (name, value) in fields["data"].as_object().into_iter().flatten() {
                                m[name] = value.clone();
                            }
                        }
                        m
                    })
                    .collect();
                out["max_completion_tokens"] = json!(limit);
                out["provider"] = openrouter_policy();
                if !effort.is_null() {
                    out["reasoning"] = json!({"effort":effort});
                }
                for key in ["tools", "tool_choice"] {
                    if !body[key].is_null() {
                        out[key] = body[key].clone();
                    }
                }
            }
        }
        Ok(out)
    }

    /// Reads what arrived of a reply. `model` is the requested model. The reply may name a dated or
    /// upstream variant.
    pub fn reply(self, model: &str, status: u16, body: &[u8]) -> Reply {
        let body: Value = serde_json::from_slice(body).unwrap_or_default();
        if !(200..300).contains(&status) {
            return self.refused(status, &body).into();
        }
        Reply {
            usage: self.usage(&body["model"], &body["usage"]),
            end: match self {
                Self::Anthropic => self.message(model, &body),
                Self::OpenRouter => self.choice(model, &body),
            },
        }
    }

    /// An error status, without the provider's message, which may quote the prompt.
    fn refused(self, status: u16, body: &Value) -> End {
        let (kind, known) = match self {
            Self::Anthropic => (&body["error"]["type"], &ANTHROPIC_ERRORS[..]),
            Self::OpenRouter => (
                &body["error"]["metadata"]["error_type"],
                &OPENROUTER_ERRORS[..],
            ),
        };
        let kind = known.iter().find(|known| *kind == **known);
        let gateway = [&body["error"], &body["errors"]];
        let mut codes = gateway.into_iter().filter_map(Value::as_array).flatten();
        if codes.any(|error| error["code"] == NO_ANSWER) {
            return End::Uncertain;
        }
        match (status, kind) {
            // The model may have answered although this came back.
            (408 | 504 | 524, _) | (_, Some(&("timeout_error" | "timeout"))) => End::Uncertain,
            _ => {
                let mut reason = format!("Upstream returned HTTP {status}");
                if let Some(kind) = kind {
                    reason += &format!(" ({kind})");
                }
                // After any other server error a model may have run.
                match status {
                    429 | 503 | 529 => End::Busy(reason),
                    _ => End::Failed(reason),
                }
            }
        }
    }

    fn message(self, model: &str, reply: &Value) -> End {
        let Some(blocks) = reply["content"].as_array() else {
            return End::Uncertain;
        };
        let finish = match self.stop(&reply["stop_reason"]) {
            Ok(finish) => finish,
            Err(reason) => return End::Rejected(reason.into()),
        };
        let text: String = blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect();
        let mut message = json!({"role":"assistant","content":text});
        if finish == "tool_calls" {
            message["tool_calls"] = blocks
                .iter()
                .filter(|b| b["type"] == "tool_use")
                .map(|b| json!({"id":b["id"],"type":"function","function":{"name":b["name"],"arguments":b["input"].to_string()}}))
                .collect();
            message["replay"] = json!({"provider":self,"model":model,"data":blocks});
        }
        End::Answered(message)
    }

    fn choice(self, model: &str, reply: &Value) -> End {
        let choice = &reply["choices"][0];
        // OpenRouter sends the status as soon as a provider accepts the request and reports every
        // later error in here.
        if !choice["message"].is_object()
            || !reply["error"].is_null()
            || !choice["error"].is_null()
            || choice["finish_reason"] == "error"
        {
            return End::Uncertain;
        }
        if let Err(reason) = self.stop(&choice["finish_reason"]) {
            return End::Rejected(reason.into());
        }
        let mut message = choice["message"].clone();
        let reasoning = REASONING.iter().find(|name| match &message[**name] {
            Value::Array(details) => !details.is_empty(),
            Value::String(text) => !text.is_empty(),
            _ => false,
        });
        if let Some(name) = reasoning.filter(|_| message["tool_calls"].is_array()) {
            let data = json!({*name: message[*name]});
            message["replay"] = json!({"provider":self,"model":model,"data":data});
        }
        End::Answered(message)
    }

    /// The finish reason of chat completions, or why there is no answer to use.
    pub(crate) fn stop(self, reason: &Value) -> Result<&'static str, &'static str> {
        match (self, reason.as_str().unwrap_or_default()) {
            (Self::Anthropic, "end_turn" | "stop_sequence") | (Self::OpenRouter, "stop") => {
                Ok("stop")
            }
            (Self::Anthropic, "tool_use") | (Self::OpenRouter, "tool_calls") => Ok("tool_calls"),
            (Self::Anthropic, "max_tokens" | "model_context_window_exceeded")
            | (Self::OpenRouter, "length") => Err("truncated completion"),
            (Self::Anthropic, "refusal") | (Self::OpenRouter, "content_filter") => {
                Err("The model declined the request")
            }
            _ => Err("Unknown stop reason"),
        }
    }

    pub(crate) fn usage(self, model: &Value, usage: &Value) -> Usage {
        let model = model.as_str().map(|m| m.chars().take(128).collect());
        let count = |name: &str| usage[name].as_u64();
        match self {
            Self::Anthropic => {
                let Some(output) = count("output_tokens") else {
                    return Usage {
                        model,
                        ..Usage::default()
                    };
                };
                let read = count("cache_read_input_tokens").unwrap_or(0);
                let write = count("cache_creation_input_tokens").unwrap_or(0);
                // `input_tokens` leaves out cached tokens.
                let input = [count("input_tokens").unwrap_or(0), read, write]
                    .into_iter()
                    .fold(0, u64::saturating_add);
                Usage {
                    model,
                    prompt_tokens: Some(input),
                    completion_tokens: Some(output),
                    total_tokens: Some(input.saturating_add(output)),
                    cache_read_tokens: Some(read),
                    cache_write_tokens: Some(write),
                }
            }
            Self::OpenRouter => {
                let cached = &usage["prompt_tokens_details"];
                Usage {
                    model,
                    prompt_tokens: count("prompt_tokens"),
                    completion_tokens: count("completion_tokens"),
                    total_tokens: count("total_tokens"),
                    cache_read_tokens: cached["cached_tokens"].as_u64(),
                    cache_write_tokens: cached["cache_write_tokens"].as_u64(),
                }
            }
        }
    }
}

fn turns(messages: &[Value]) -> Result<(String, Vec<Value>), &'static str> {
    const BAD: &str = "Invalid completion request";
    let mut system = String::new();
    let mut turns: Vec<Value> = Vec::new();
    let mut results = false;
    for m in messages {
        let content = &m["content"];
        let tool = m["role"] == "tool";
        match m["role"].as_str() {
            Some("system") => system.push_str(content.as_str().ok_or(BAD)?),
            Some("tool") => {
                let block =
                    json!({"type":"tool_result","tool_use_id":m["tool_call_id"],"content":content});
                // Results of parallel calls belong in one user message.
                match turns.last_mut().filter(|_| results) {
                    Some(last) => last["content"].as_array_mut().ok_or(BAD)?.push(block),
                    None => turns.push(json!({"role":"user","content":[block]})),
                }
            }
            Some("user") => turns.push(json!({"role":"user","content":content})),
            Some("assistant") => {
                let content = match (m.get("replay"), m["tool_calls"].as_array()) {
                    (Some(r), _) if r["provider"] == json!(Provider::Anthropic) => {
                        r["data"].clone()
                    }
                    (_, Some(calls)) => {
                        let text = content
                            .as_str()
                            .map(|text| Ok(json!({"type":"text","text":text})));
                        text.into_iter()
                            .chain(calls.iter().map(call))
                            .collect::<Result<_, _>>()?
                    }
                    _ => content.clone(),
                };
                turns.push(json!({"role":"assistant","content":content}));
            }
            _ => return Err(BAD),
        }
        results = tool;
    }
    Ok((system, turns))
}

fn call(call: &Value) -> Result<Value, &'static str> {
    let f = &call["function"];
    let input: Map<String, Value> = f["arguments"]
        .as_str()
        .and_then(|a| serde_json::from_str(a).ok())
        .ok_or("Invalid completion request")?;
    Ok(json!({"type":"tool_use","id":call["id"],"name":f["name"],"input":input}))
}
