use std::time::Instant;

use axum::{
    extract::Request,
    http::{HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use intelligence_core::trace::{HEADER, TraceId, TraceResult, operation};

pub(super) async fn request(mut request: Request, next: Next) -> Response {
    let trace = request
        .headers()
        .get(HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(TraceId::parse)
        .or_else(|| {
            let mut bytes = [0; 16];
            getrandom::getrandom(&mut bytes).ok()?;
            Some(TraceId::from_bytes(bytes))
        });
    let Some(trace) = trace else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let operation = operation(request.method().as_str(), request.uri().path());
    let start = Instant::now();
    request.extensions_mut().insert(trace.clone());
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        HEADER,
        HeaderValue::from_str(trace.as_str()).expect("trace IDs are ASCII hexadecimal"),
    );
    event(
        &trace,
        "http.request",
        operation,
        TraceResult::Http(response.status().as_u16()),
        start,
    );
    response
}

pub(super) fn event(
    trace: &TraceId,
    name: &'static str,
    operation: &'static str,
    result: TraceResult,
    start: Instant,
) {
    let elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    eprintln!(
        "{}",
        trace.event("native", name, operation, result, elapsed_ms)
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};

    #[tokio::test]
    async fn trace_header_survives_errors_and_replaces_untrusted_values() {
        let router = Router::new()
            .route("/healthz", get(|| async { StatusCode::NO_CONTENT }))
            .layer(axum::middleware::from_fn(request));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let supplied = "0123456789abcdef0123456789abcdef";
        let missing = client
            .get(format!("http://{address}/unknown"))
            .header(HEADER, supplied)
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        assert_eq!(missing.headers()[HEADER], supplied);
        let health = client
            .get(format!("http://{address}/healthz"))
            .header(HEADER, "untrusted-token")
            .send()
            .await
            .unwrap();
        assert_eq!(health.status(), StatusCode::NO_CONTENT);
        assert!(TraceId::parse(health.headers()[HEADER].to_str().unwrap()).is_some());
        server.abort();
    }
}
