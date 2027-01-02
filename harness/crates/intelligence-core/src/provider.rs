//! Wire formats of the providers a route may name. Pure: the host owns the request and the key.
//!
//! The run engine speaks chat completions. `encode` turns its request into the provider's request and
//! `decode` turns the reply back. Reasoning blocks travel as an opaque `replay` on the assistant message.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Anthropic,
    OpenRouter,
}

/// Who may see a prompt that OpenRouter forwards: no endpoint that stores it or trains on it.
/// OpenRouter allows both unless a request says otherwise, so every request body carries this.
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
                // Reasoning details are only valid for the model that wrote them.
                let same = messages
                    .iter()
                    .filter_map(|m| m.get("replay"))
                    .all(|r| r["provider"] == json!(self) && r["model"] == model);
                out["messages"] = messages
                    .iter()
                    .map(|m| {
                        let mut m = m.clone();
                        let replay = m.as_object_mut().and_then(|m| m.remove("replay"));
                        if let Some(replay) = replay.filter(|_| same) {
                            m["reasoning_details"] = replay["data"].clone();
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

    /// `model` is the requested model. The reply may name a dated or upstream variant.
    pub fn decode(self, model: &str, reply: &Value) -> Result<Value, &'static str> {
        match self {
            Self::Anthropic => {
                let blocks = reply["content"]
                    .as_array()
                    .ok_or("Invalid completion response")?;
                let finish = stop(&reply["stop_reason"])?;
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
                Ok(
                    json!({"model":reply["model"],"usage":usage(&reply["usage"]),
                    "choices":[{"message":message,"finish_reason":finish}]}),
                )
            }
            Self::OpenRouter => {
                let choice = &reply["choices"][0];
                if !reply["error"].is_null() || !choice["error"].is_null() {
                    return Err("Provider failed after accepting the request");
                }
                match choice["finish_reason"].as_str() {
                    Some("stop" | "tool_calls" | "length") => {}
                    Some("content_filter") => return Err(DECLINED),
                    _ => return Err("Unknown stop reason"),
                }
                let mut reply = reply.clone();
                let message = &mut reply["choices"][0]["message"];
                let details = message["reasoning_details"].take();
                if details.as_array().is_some_and(|d| !d.is_empty())
                    && message["tool_calls"].is_array()
                {
                    message["replay"] = json!({"provider":self,"model":model,"data":details});
                }
                Ok(reply)
            }
        }
    }

    /// Whether the model may have answered, and charged for it, although this status came back.
    pub fn uncertain(status: u16) -> bool {
        matches!(status, 408 | 504 | 524)
    }

    /// A short reason without the provider's message, which may quote the prompt.
    pub fn failure(self, status: u16, body: &[u8]) -> String {
        let value: Value = serde_json::from_slice(body).unwrap_or_default();
        let kind = match self {
            Self::Anthropic => &value["error"]["type"],
            Self::OpenRouter => &value["error"]["metadata"]["error_type"],
        };
        match kind.as_str().filter(|k| {
            (1..=64).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        }) {
            Some(kind) => format!("Upstream returned HTTP {status} ({kind})"),
            None => format!("Upstream returned HTTP {status}"),
        }
    }
}

const DECLINED: &str = "The model declined the request";

pub(crate) fn stop(reason: &Value) -> Result<&'static str, &'static str> {
    match reason.as_str() {
        Some("end_turn" | "stop_sequence") => Ok("stop"),
        Some("tool_use") => Ok("tool_calls"),
        Some("max_tokens" | "model_context_window_exceeded") => Ok("length"),
        Some("refusal") => Err(DECLINED),
        _ => Err("Unknown stop reason"),
    }
}

/// Anthropic's `input_tokens` leaves out cached tokens.
pub(crate) fn usage(usage: &Value) -> Value {
    let Some(output) = usage["output_tokens"].as_u64() else {
        return Value::Null;
    };
    let input: u64 = [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ]
    .iter()
    .filter_map(|k| usage[*k].as_u64())
    .sum();
    json!({"prompt_tokens":input,"completion_tokens":output,"total_tokens":input + output})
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
                    (_, Some(calls)) => calls.iter().map(call).collect::<Result<_, _>>()?,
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
