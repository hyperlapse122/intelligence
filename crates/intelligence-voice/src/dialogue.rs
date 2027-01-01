//! State transitions for one bounded PCMU conversation.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::VecDeque;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidFrame,
    Provider,
    Overflow,
}

pub fn session(instructions: &str) -> Value {
    json!({"type":"realtime","output_modalities":["audio"],"instructions":instructions,"tools":[],"tool_choice":"none","max_output_tokens":256,"audio":{"input":{"format":{"type":"audio/pcmu"},"transcription":null,"turn_detection":{"type":"server_vad","threshold":0.55,"prefix_padding_ms":300,"silence_duration_ms":500,"create_response":true,"interrupt_response":true}},"output":{"format":{"type":"audio/pcmu"},"voice":"marin"}}})
}

#[derive(Default)]
pub struct Dialogue {
    chunk: Option<u64>,
    active: Option<String>,
    item: Option<String>,
    sent: usize,
    speaking: bool,
    tail: Vec<u8>,
    frames: VecDeque<Option<Vec<u8>>>,
    mark: Option<String>,
}
impl Dialogue {
    pub fn inbound(&mut self, chunk: u64, payload: &str) -> Result<Value, Error> {
        if self.chunk.is_some_and(|old| chunk <= old)
            || STANDARD
                .decode(payload)
                .map_err(|_| Error::InvalidFrame)?
                .len()
                != 160
        {
            return Err(Error::InvalidFrame);
        }
        self.chunk = Some(chunk);
        Ok(json!({"type":"input_audio_buffer.append","audio":payload}))
    }
    pub fn speech_started(&mut self) -> Vec<Value> {
        self.speaking = true;
        self.active = None;
        self.mark = None;
        self.tail.clear();
        self.frames.clear();
        let mut actions = Vec::new();
        if let Some(item) = self.item.take() {
            actions.push(json!({"event":"clear"}));
            actions.push(json!({"type":"conversation.item.truncate","item_id":item,"content_index":0,"audio_end_ms":self.sent/8}));
        }
        self.sent = 0;
        actions
    }
    pub fn speech_stopped(&mut self) {
        self.speaking = false;
    }
    pub fn response(&mut self, id: &str) {
        if !self.speaking {
            self.active = Some(id.into());
        }
    }
    pub fn audio(&mut self, response: &str, item: &str, payload: &str) -> Result<(), Error> {
        if self.active.as_deref() != Some(response) {
            return Ok(());
        }
        if self.item.as_deref().is_some_and(|i| i != item) {
            return Err(Error::InvalidFrame);
        }
        self.item.get_or_insert_with(|| item.into());
        self.tail
            .extend(STANDARD.decode(payload).map_err(|_| Error::InvalidFrame)?);
        if self.tail.len() > 160000 {
            return Err(Error::Overflow);
        }
        while self.tail.len() >= 160 {
            if self.frames.len() >= 1000 {
                return Err(Error::Overflow);
            }
            self.frames
                .push_back(Some(self.tail.drain(..160).collect()));
        }
        Ok(())
    }
    pub fn audio_done(&mut self, response: &str) -> Result<(), Error> {
        if self.active.as_deref() != Some(response) || self.item.is_none() {
            return Ok(());
        }
        if self.frames.len() > 998 {
            return Err(Error::Overflow);
        }
        if !self.tail.is_empty() {
            self.frames.push_back(Some(std::mem::take(&mut self.tail)));
        }
        self.frames.push_back(None);
        self.active = None;
        Ok(())
    }
    /// Caller paces each frame by 20 ms and provides a cryptographically random mark.
    pub fn next_packet(&mut self, mark: &str) -> Option<Value> {
        match self.frames.pop_front()? {
            Some(mut frame) => {
                self.sent += frame.len();
                frame.resize(160, 0xff);
                Some(json!({"event":"media","media":{"payload":STANDARD.encode(frame)}}))
            }
            None => {
                self.mark = Some(mark.into());
                Some(json!({"event":"mark","mark":{"name":mark}}))
            }
        }
    }
    pub fn acknowledged(&mut self, mark: &str) -> bool {
        if self.mark.as_deref() == Some(mark) {
            self.mark = None;
            self.item = None;
            true
        } else {
            false
        }
    }
}
