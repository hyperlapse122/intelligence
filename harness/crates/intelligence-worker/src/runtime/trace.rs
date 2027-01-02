use intelligence_core::trace::{HEADER, TraceId, TraceResult};
use worker::js_sys::{Date, Function, Reflect, Uint8Array, global};
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::{Request, Result};

pub(super) fn request_id(request: &Request) -> Result<TraceId> {
    if let Some(trace) = request
        .headers()
        .get(HEADER)?
        .as_deref()
        .and_then(TraceId::parse)
    {
        return Ok(trace);
    }

    let crypto = Reflect::get(&global(), &JsValue::from_str("crypto"))?;
    let random =
        Reflect::get(&crypto, &JsValue::from_str("getRandomValues"))?.dyn_into::<Function>()?;
    let array = Uint8Array::new_with_length(16);
    random.call1(&crypto, &array)?;
    let mut bytes = [0; 16];
    array.copy_to(&mut bytes);
    Ok(TraceId::from_bytes(bytes))
}

pub(super) fn now() -> f64 {
    Date::now()
}

pub(super) fn event(
    trace: &TraceId,
    event: &'static str,
    operation: &'static str,
    result: TraceResult,
    start: f64,
) {
    let elapsed_ms = (now() - start).max(0.0) as u64;
    worker::console_log!(
        "{}",
        trace.event("worker", event, operation, result, elapsed_ms)
    );
}
