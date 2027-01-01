# Request tracing

Native and the Rust Worker return an `X-Trace-Id` header on HTTP responses,
including rejected requests. Supply an opaque ID of 32 lowercase hexadecimal
characters to correlate requests across a trusted client or proxy. When the
header is missing, malformed, or all zeroes, the host generates a new ID.
Trace IDs carry no authorization and clients should treat them as public.

## Log records

Native writes one JSON object per event to standard error. The Worker writes
the same schema to its console logs.

| Field | Meaning |
| --- | --- |
| `trace_id` | Request correlation ID. |
| `service` | `native` or `worker`. |
| `event` | `http.request`, `effect.completed`, or `http.upstream`. |
| `operation` | Fixed route or operation such as `run.step`, `model.primary`, or `tool`. Unknown routes use `unmatched`. |
| `status` | Numeric HTTP status when one was received, otherwise null. |
| `outcome` | `ok`, `rejected` for HTTP 3xx or 4xx, or `error` for HTTP 5xx or a failed effect or transport. |
| `elapsed_ms` | Wall time in milliseconds for the logged operation. An upstream event stops when response headers arrive. |

Filter the logs by the response's trace ID. A step may return HTTP 200 after
recording a failed run, so inspect the effect outcome as well as the request
status. An upstream fallback produces its own event under the same trace ID.

The schema records fixed operation names, HTTP status, outcomes, timings, and
the correlation ID. It omits bearer tokens, tenant and run IDs, raw URLs,
query strings, prompts, bodies, tool inputs and outputs, and dependency
exception strings. Platform access logs have separate settings.

## Propagation

Native forwards `X-Trace-Id` to the configured model, fallback model,
embedding, and search endpoints. The Worker forwards it to the configured AI
Gateway. Browse targets receive no trace header. Database operations and
Worker storage bindings contribute to request or effect time. The Agent stores the latest successful drive check’s trace ID and sends it on scheduled reads and steps. These records can be collected as
structured logs without an OpenTelemetry exporter.
