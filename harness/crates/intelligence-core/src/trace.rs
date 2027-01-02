//! Shared request correlation and the trace log schema.
use serde_json::{Value, json};

pub const HEADER: &str = "x-trace-id";

#[derive(Clone)]
pub struct TraceId(String);

impl TraceId {
    pub fn parse(value: &str) -> Option<Self> {
        (value.len() == 32
            && value
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            && value.bytes().any(|byte| byte != b'0'))
        .then(|| Self(value.into()))
    }

    pub fn from_bytes(value: [u8; 16]) -> Self {
        let value = u128::from_be_bytes(value).max(1);
        Self(format!("{value:032x}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn event(
        &self,
        service: &'static str,
        event: &'static str,
        operation: &'static str,
        result: TraceResult,
        elapsed_ms: u64,
    ) -> Value {
        let (status, outcome) = match result {
            TraceResult::Http(status) if (200..300).contains(&status) => (Some(status), "ok"),
            TraceResult::Http(status) if status < 500 => (Some(status), "rejected"),
            TraceResult::Http(status) => (Some(status), "error"),
            TraceResult::Success => (None, "ok"),
            TraceResult::Failure => (None, "error"),
        };
        json!({
            "trace_id": self.as_str(),
            "service": service,
            "event": event,
            "operation": operation,
            "status": status,
            "outcome": outcome,
            "elapsed_ms": elapsed_ms,
        })
    }
}

#[derive(Clone, Copy)]
pub enum TraceResult {
    Http(u16),
    Success,
    Failure,
}

/// Classify a request without retaining an identifier, URL, or arbitrary method.
pub fn operation(method: &str, path: &str) -> &'static str {
    match (method, path) {
        ("GET", "/health" | "/healthz") => return "health",
        ("GET", "/readyz") => return "ready",
        _ => {}
    }
    let Some(tail) = path.strip_prefix("/runs/") else {
        return "unmatched";
    };
    match (method, tail.split_once('/')) {
        ("GET", None) if !tail.is_empty() => "run.read",
        ("POST", None) if !tail.is_empty() => "run.create",
        ("DELETE", None) if !tail.is_empty() => "run.delete",
        ("POST", Some((id, action))) if !id.is_empty() => match action {
            "step" => "run.step",
            "approve" => "run.approve",
            "cancel" => "run.cancel",
            "compact" => "run.compact",
            "retry" => "run.retry",
            "reject" => "run.reject",
            "receipt" => "run.receipt",
            _ => "unmatched",
        },
        _ => "unmatched",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_canonical_nonzero_identifiers() {
        let supplied = "0123456789abcdef0123456789abcdef";
        assert_eq!(TraceId::parse(supplied).unwrap().as_str(), supplied);
        for invalid in [
            "",
            "request-secret",
            &supplied.to_uppercase(),
            &"0".repeat(32),
            &"a".repeat(33),
        ] {
            assert!(TraceId::parse(invalid).is_none());
        }
        assert!(TraceId::parse(TraceId::from_bytes([0; 16]).as_str()).is_some());
    }

    #[test]
    fn record_excludes_url_components_and_unknown_methods() {
        let trace = TraceId::from_bytes([3; 16]);
        let route = operation("POST", "/runs/private-id/step");
        let event = trace.event("native", "http.request", route, TraceResult::Http(412), 10);
        assert_eq!(event["operation"], "run.step");
        assert_eq!(event["outcome"], "rejected");
        assert_eq!(event["status"], 412);
        assert!(!event.to_string().contains("private-id"));
        assert_eq!(operation("POST", "/runs/id/secret-action"), "unmatched");
        assert_eq!(operation("DELETE", "/runs/id"), "run.delete");
        assert_eq!(operation("TOKEN", "/runs/id"), "unmatched");
    }
}
