# Service adapters

Call `intelligence_integrations::execute(&config, name, &arguments, key).await?` with one tenant's trusted configuration after approval. Use a stable, unique operation key. Journal the result before replying. A transport failure can occur after an effect. Reconcile it before dispatching again. The function returns JSON text on success and a Rust error on failure.

The operator supplies the following dictionary. Omit unused services. Replace the example values at runtime and keep secrets out of the model context and repository. Each token belongs to its own service. Only tests should use HTTP on numeric loopback addresses. The client rejects redirects.

```rust
let config = serde_json::json!({
    "tenant": "demo",
    "phone_provider": "kat",
    "kat": {
        "token": koreaaitel_api_key,
        "account_id": koreaaitel_account_id,
        "from": "07000000000",
        "destinations": ["01000000000"],
        "handle_secret": tenant_kat_secret,
    },
    "telnyx": {
        "token": telnyx_key,
        "connection_id": connection_id,
        "from": "+12025550101",
        "destinations": ["+12025550100"],
        "handle_secret": tenant_secret,
    },
    "github": {"token": github_token, "repository": "owner/repo"},
    "devices": {
        "tablet": {
            "origin": "https://companion.example",
            "token": pairing_token,
            "session_id": session_id,
            "expires_at_ms": lease_end,
            "actions": {
                "open": {
                    "action": {"kind": "launch", "packageName": "example.app"},
                    "postcondition": {"kind": "foreground-package", "packageName": "example.app"},
                }
            },
        }
    },
});
```

## Calls through 한국AI통신

The default provider is [한국AI통신](https://platform.koreaaitel.com/docs/getting-started)
from Teamrunners. Only `https://api.koreaaitel.com` is accepted for live
KAT calls. The separate KAT Cloud service is unsupported. The example numbers
are placeholders. Replace them only with an authorized 070 number and
consenting destinations. The operator provisions the line separately.

The same three phone tools work on either carrier. Omit `phone_provider` or
set it to `kat` for 한국AI통신. Set it to `telnyx` only to use Telnyx. You can
omit the unused provider configuration. The runner never switches carriers
after a failed request. Keep the original provider and account configured
when using a call handle. Each provider needs a distinct random handle secret
of at least 32 bytes.

`phone_call` normalizes Korean domestic or +82 numbers and checks the approved
destination list. [Create call](https://platform.koreaaitel.com/docs/api/calls/createCall)
uses a quoted, stable idempotency key, disables recording and gives the
recipient 30 seconds to answer. A queued result does not mean someone answered.
Without a call journal or route field, the SDK agent already linked to the line must handle the
call. Alternatively set exactly one of `agent_id`, `call_flow_id` or an HTTPS
`voice_url`. Only a managed agent with `send_purpose` explicitly true receives
the approved purpose as a call instruction. An optional HTTPS `status_url`
receives provider events. The operator supplies and authenticates that endpoint.
Configure the maximum connected duration and AI disclosure in your voice app.

Use the signed ID for [status](https://platform.koreaaitel.com/docs/api/calls/getCall)
and [hangup](https://platform.koreaaitel.com/docs/api/calls/updateCall).
An unexpected identity, recording state, HTTP error or interrupted request
requires reconciliation. Inspect the carrier record before any further attempt.
For signed callbacks and two-way media, configure the optional [voice bridge](voice.md). Number provisioning remains external.

## Calls through Telnyx

`phone_call` takes an allowlisted E.164 `to` number and a `purpose` for the approval record. The adapter dials through Telnyx Call Control with a 30-second answer timeout and a 300-second call limit. The configured application handles audio. The adapter keeps the purpose local. A submitted call gives no evidence of an answer or booking.

Use the returned `id` for `phone_status` or `phone_cancel`. The ID contains the carrier ID and a signature. Keep a distinct random secret of at least 32 bytes per tenant and connection. Rotating it invalidates outstanding IDs. Status reports `is_alive`. Cancellation reports acceptance of the hangup request.

## Paired control

`device_action` selects a configured `device` and named `action`. Supply an existing paired gateway that accepts a CompanionCommand at `POST /control` and returns a CompanionOutcome. This HTTPS binding requires a gateway implementation. The adapter does not pair devices. Refresh the session and command templates from trusted device observations. The lease must expire within 120 seconds of dispatch.

The gateway must bind the token to the device and session, check current permissions, foreground and observation freshness, and verify the postcondition locally. The adapter checks the returned session and operation IDs. Only a verified outcome with an observation ID counts as verification.

## Public capability reports

`github_issue` accepts a capability phrase in `title`, such as `export files`, and a fixed reason in `body`, such as `unsupported format`. The permitted phrases and reasons follow Think's capability schema. Free text fails before a request. The GitHub token needs issue read and write access to the configured repository.

The adapter checks open and closed issues, skips pull requests and returns a matching URL before attempting creation. It stops after 100 full pages or five open capability reports. Serialize writes per repository to prevent concurrent scans from filing duplicates.

## Verification

In `harness`, run `cargo test --locked -p intelligence-integrations` with local service simulators.
