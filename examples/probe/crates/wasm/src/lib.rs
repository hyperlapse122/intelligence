//! The note functions for a browser.
use wasm_bindgen::prelude::*;

#[wasm_bindgen(getter_with_clone)]
pub struct Save {
    pub request: String,
    pub text: String,
    pub version: u32,
}
#[wasm_bindgen(getter_with_clone)]
pub struct Note {
    pub text: String,
    pub version: u32,
    pub summary: Option<String>,
}

#[wasm_bindgen(js_name = writeSave)]
pub fn write_save(request: String, text: String, version: u32) -> Result<String, JsError> {
    let save = probe_notes::Save {
        request,
        text,
        version,
    };
    Ok(probe_notes::write_save(save)?)
}
#[wasm_bindgen(js_name = readSave)]
pub fn read_save(body: &str) -> Result<Save, JsError> {
    let save = probe_notes::read_save(body)?;
    Ok(Save {
        request: save.request,
        text: save.text,
        version: save.version,
    })
}
#[wasm_bindgen(js_name = readNote)]
pub fn read_note(body: &str) -> Result<Note, JsError> {
    let note = probe_notes::read_note(body)?;
    Ok(Note {
        text: note.text,
        version: note.version,
        summary: note.summary,
    })
}
