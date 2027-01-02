//! Incremental text completions of either provider. Deltas are provisional until commit.
use crate::{
    TEXT_LIMIT,
    provider::{End, Provider, Reply},
};
use serde_json::{Map, Value, json};

/// Only the current line and the text are kept, so the whole stream may be far longer. A chunk of
/// one token takes some hundred bytes, and reasoning comes in such chunks too.
const LINE_LIMIT: usize = 256 * 1024;
const STREAM_LIMIT: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Open,
    /// The end marker of the provider arrived. What comes later, a broken connection included,
    /// changes nothing.
    Complete,
    /// The provider reported an error, or sent what nobody can read.
    Lost,
}

pub struct Completion {
    provider: Provider,
    pending: Vec<u8>,
    size: usize,
    text: String,
    phase: Phase,
    stop: Value,
    /// Why the answer is of no use. The rest is still read for its usage.
    fault: Option<&'static str>,
    usage: Map<String, Value>,
    model: Value,
}

impl Completion {
    pub fn new(provider: Provider) -> Self {
        Self {
            provider,
            pending: Vec::new(),
            size: 0,
            text: String::new(),
            phase: Phase::Open,
            stop: Value::Null,
            fault: None,
            usage: Map::new(),
            model: Value::Null,
        }
    }

    /// Whether the host can stop reading.
    pub fn ended(&self) -> bool {
        self.phase != Phase::Open
    }

    /// Returns the new text.
    pub fn push(&mut self, bytes: &[u8]) -> String {
        let before = self.text.len();
        self.size = self.size.saturating_add(bytes.len());
        if self.size > STREAM_LIMIT {
            self.phase = Phase::Lost;
        }
        for &byte in bytes {
            if self.ended() {
                break;
            }
            if byte != b'\n' {
                self.pending.push(byte);
                if self.pending.len() > LINE_LIMIT {
                    self.phase = Phase::Lost;
                }
                continue;
            }
            let line = std::mem::take(&mut self.pending);
            self.phase = self.line(&line).unwrap_or(Phase::Lost);
        }
        self.text[before..].into()
    }

    fn line(&mut self, line: &[u8]) -> Option<Phase> {
        // Comments and the names of events say nothing that the data does not.
        let Some(data) = std::str::from_utf8(line).ok()?.strip_prefix("data:") else {
            return Some(Phase::Open);
        };
        if self.provider == Provider::OpenRouter && data.trim() == "[DONE]" {
            return Some(Phase::Complete);
        }
        let event: Value = serde_json::from_str(data).ok()?;
        match self.provider {
            Provider::Anthropic => self.event(&event),
            Provider::OpenRouter => self.chunk(&event),
        }
    }

    fn event(&mut self, event: &Value) -> Option<Phase> {
        match event["type"].as_str()? {
            "message_start" => {
                self.model = event["message"]["model"].clone();
                self.used(&event["message"]["usage"]);
            }
            "content_block_start" if event["content_block"]["type"] == "tool_use" => {
                self.fault = Some("Unexpected stream action");
            }
            "content_block_delta" if event["delta"]["type"] == "text_delta" => {
                self.write(event["delta"]["text"].as_str()?);
            }
            "message_delta" => {
                self.used(&event["usage"]);
                self.stopped(&event["delta"]["stop_reason"]);
            }
            "message_stop" => return Some(Phase::Complete),
            "error" => return None,
            // Reasoning, pings and event types added later.
            _ => {}
        }
        Some(Phase::Open)
    }

    fn chunk(&mut self, chunk: &Value) -> Option<Phase> {
        self.used(&chunk["usage"]);
        if chunk["model"].is_string() {
            self.model = chunk["model"].clone();
        }
        let choices = chunk["choices"].as_array()?;
        let choice = &chunk["choices"][0];
        if !chunk["error"].is_null()
            || !choice["error"].is_null()
            || choice["finish_reason"] == "error"
        {
            return None;
        }
        let delta = &choice["delta"];
        if choices.len() > 1 || !delta["tool_calls"].is_null() || !delta["function_call"].is_null()
        {
            self.fault = Some("Unexpected stream action");
        }
        self.write(delta["content"].as_str().unwrap_or_default());
        self.stopped(&choice["finish_reason"]);
        Some(Phase::Open)
    }

    /// Totals are cumulative. A field that is left out keeps its earlier value.
    fn used(&mut self, usage: &Value) {
        let fields = usage.as_object().into_iter().flatten();
        for (name, value) in fields.filter(|(_, value)| !value.is_null()) {
            self.usage.insert(name.clone(), value.clone());
        }
    }

    fn write(&mut self, text: &str) {
        if !text.is_empty() && !self.stop.is_null() {
            self.fault = Some("Unexpected stream action");
        } else if self.text.len() + text.len() > TEXT_LIMIT {
            self.fault = Some("Answer too large");
        } else if self.fault.is_none() {
            self.text.push_str(text);
        }
    }

    fn stopped(&mut self, reason: &Value) {
        if !reason.is_null() {
            self.stop = reason.clone();
        }
    }

    pub fn finish(mut self) -> Reply {
        // The last line may have lost only its line break.
        self.push(b"\n");
        let usage = self.provider.usage(&self.model, &Value::Object(self.usage));
        let end = if self.phase != Phase::Complete {
            End::Uncertain
        } else {
            match self.fault.map_or(self.provider.stop(&self.stop), Err) {
                Ok("stop") if !self.text.trim().is_empty() => {
                    End::Answered(json!({"role":"assistant","content":self.text}))
                }
                Ok("stop") => End::Rejected("missing or oversized answer".into()),
                Ok(_) => End::Rejected("Unexpected stream action".into()),
                Err(reason) => End::Rejected(reason.into()),
            }
        };
        Reply { usage, end }
    }
}

#[test]
fn split_utf8_is_live_but_incomplete_data_never_commits() {
    let event = "data: {\"choices\":[{\"delta\":{\"content\":\"안녕\"}}]}\r\n\r\n";
    let mut decoder = Completion::new(Provider::OpenRouter);
    let mut text = String::new();
    for b in event.as_bytes() {
        text += &decoder.push(&[*b])
    }
    assert_eq!(text, "안녕");
    assert!(matches!(decoder.finish().end, End::Uncertain));
    let mut decoder = Completion::new(Provider::OpenRouter);
    decoder.push(event.as_bytes());
    decoder.push(
        b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
    );
    assert!(matches!(decoder.finish().end, End::Answered(m) if m["content"] == text));
}
