//! Incremental OpenAI-compatible text completions. Deltas are provisional until commit.
use serde_json::{Value, json};

#[derive(Default)]
pub struct Completion {
    pending: Vec<u8>,
    size: usize,
    text: String,
    stopped: bool,
    done: bool,
    usage: Value,
    model: Value,
}

impl Completion {
    pub fn push(&mut self, bytes: &[u8]) -> Result<String, &'static str> {
        self.size = self
            .size
            .checked_add(bytes.len())
            .ok_or("Stream overflow")?;
        if self.size > 262144 {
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
            let data = line.strip_prefix("data:").ok_or("Invalid event")?.trim();
            if self.done {
                return Err("Extra stream data");
            }
            if data == "[DONE]" {
                self.done = true;
                continue;
            }
            let chunk: Value = serde_json::from_str(data).map_err(|_| "Invalid stream data")?;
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
    let mut decoder = Completion::default();
    let mut text = String::new();
    for b in event.as_bytes() {
        text += &decoder.push(&[*b]).unwrap()
    }
    assert_eq!(text, "안녕");
    assert!(decoder.finish().is_err());
    let mut decoder = Completion::default();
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
