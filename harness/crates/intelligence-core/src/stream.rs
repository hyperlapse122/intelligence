//! Incremental text completions of either provider. Deltas are provisional until commit.
use crate::provider::{self, Provider};
use serde_json::{Value, json};

/// Framing takes far more room than the text, which has its own limit.
const RAW_LIMIT: usize = 4 * 1024 * 1024;

pub struct Completion {
    provider: Provider,
    pending: Vec<u8>,
    size: usize,
    text: String,
    stopped: bool,
    done: bool,
    usage: Value,
    model: Value,
}

impl Completion {
    pub fn new(provider: Provider) -> Self {
        Self {
            provider,
            pending: Vec::new(),
            size: 0,
            text: String::new(),
            stopped: false,
            done: false,
            usage: Value::Null,
            model: Value::Null,
        }
    }

    fn event(&mut self, event: &Value) -> Result<(), &'static str> {
        match event["type"].as_str() {
            Some("message_start") => {
                self.model = event["message"]["model"].clone();
                self.usage = event["message"]["usage"].clone();
            }
            Some("content_block_start") if event["content_block"]["type"] == "tool_use" => {
                return Err("Unexpected stream action");
            }
            Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                self.text.push_str(
                    event["delta"]["text"]
                        .as_str()
                        .ok_or("Invalid stream data")?,
                );
            }
            Some("message_delta") => {
                // Totals are cumulative. Keep the earlier value of any field this event leaves out.
                if let (Some(saved), Some(new)) =
                    (self.usage.as_object_mut(), event["usage"].as_object())
                {
                    saved.extend(
                        new.iter()
                            .filter(|(_, v)| !v.is_null())
                            .map(|(k, v)| (k.clone(), v.clone())),
                    );
                }
                if provider::stop(&event["delta"]["stop_reason"])? != "stop" {
                    return Err("Incomplete answer");
                }
                self.stopped = true;
            }
            Some("message_stop") => {
                self.usage = provider::usage(&self.usage);
                self.done = true;
            }
            Some("error") => return Err("Provider stream error"),
            // Reasoning, pings and event types added later.
            _ => {}
        }
        if self.text.len() > 65536 {
            return Err("Answer too large");
        }
        Ok(())
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<String, &'static str> {
        self.size = self
            .size
            .checked_add(bytes.len())
            .ok_or("Stream overflow")?;
        if self.size > RAW_LIMIT {
            return Err("Stream too large");
        }
        let before = self.text.len();
        for &byte in bytes {
            if byte != b'\n' {
                self.pending.push(byte);
                continue;
            }
            let line = std::mem::take(&mut self.pending);
            let line = std::str::from_utf8(&line)
                .map_err(|_| "Invalid stream encoding")?
                .trim();
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            let anthropic = self.provider == Provider::Anthropic;
            if anthropic && line.starts_with("event:") {
                continue;
            }
            let data = line.strip_prefix("data:").ok_or("Invalid event")?.trim();
            if self.done {
                return Err("Extra stream data");
            }
            if data == "[DONE]" {
                self.done = true;
                continue;
            }
            let chunk: Value = serde_json::from_str(data).map_err(|_| "Invalid stream data")?;
            if anthropic {
                self.event(&chunk)?;
                continue;
            }
            if !chunk["error"].is_null() {
                return Err("Provider stream error");
            }
            if !chunk["usage"].is_null() {
                self.usage = chunk["usage"].clone()
            }
            if chunk["model"].is_string() {
                self.model = chunk["model"].clone()
            }
            let choices = chunk["choices"].as_array().ok_or("Missing choices")?;
            if choices.is_empty() {
                continue;
            }
            let c = &choices[0];
            let empty = c["delta"]["content"].as_str().is_none_or(str::is_empty);
            if self.stopped
                && empty
                && c["delta"]["tool_calls"].is_null()
                && c["finish_reason"] != "error"
            {
                continue; // A last chunk may repeat the choice to carry usage.
            }
            if self.stopped
                || choices.len() != 1
                || !c["delta"]["tool_calls"].is_null()
                || !c["delta"]["function_call"].is_null()
            {
                return Err("Unexpected stream action");
            }
            if let Some(text) = c["delta"]["content"].as_str() {
                self.text.push_str(text)
            }
            if self.text.len() > 65536 {
                return Err("Answer too large");
            }
            if !c["finish_reason"].is_null() {
                if c["finish_reason"] != "stop" {
                    return Err("Incomplete answer");
                }
                self.stopped = true;
            }
        }
        Ok(self.text[before..].into())
    }

    pub fn finish(self) -> Result<Value, &'static str> {
        if !self.stopped || !self.done || !self.pending.is_empty() || self.text.trim().is_empty() {
            return Err("Interrupted stream");
        }
        Ok(
            json!({"model":self.model,"usage":self.usage,"choices":[{"message":{"role":"assistant","content":self.text},"finish_reason":"stop"}]}),
        )
    }
}

#[test]
fn split_utf8_is_live_but_incomplete_data_never_commits() {
    let event = "data: {\"choices\":[{\"delta\":{\"content\":\"안녕\"}}]}\r\n\r\n";
    let mut decoder = Completion::new(Provider::OpenRouter);
    let mut text = String::new();
    for b in event.as_bytes() {
        text += &decoder.push(&[*b]).unwrap()
    }
    assert_eq!(text, "안녕");
    assert!(decoder.finish().is_err());
    let mut decoder = Completion::new(Provider::OpenRouter);
    decoder.push(event.as_bytes()).unwrap();
    decoder
        .push(
            b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        )
        .unwrap();
    assert_eq!(
        decoder.finish().unwrap()["choices"][0]["message"]["content"],
        text
    );
}
