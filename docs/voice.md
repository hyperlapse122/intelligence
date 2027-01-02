# 한국AI통신 voice bridge

The optional Rust voice bridge shares a private SQLite journal with the operator. Run one account and one 070 line per journal. The Rust Worker and native server do not host this application.

Add an absolute, persistent `call_store` file path, a separate `webhook_secret` from the carrier and an HTTPS `callback_origin` without a path or trailing slash to the [KAT settings](integrations.md). Keep the handle secret stable and at least 32 bytes long. Omit `voice_url`, `agent_id`, `call_flow_id` and `status_url`. The adapter prepares both callback URLs before requesting a call. Restrict access to the journal since it stores phone numbers.

Generate a reviewed announcement via the authenticated `intelligence` gateway.
The bridge plays the same announcement for each authorized call on the instance.

In `harness`, run `cargo run --locked -p intelligence-voice --bin voice-bridge`. Set INTELLIGENCE_VOICE_CONFIG to the path of the private settings file. Supply CLOUDFLARE_ACCOUNT_ID and AI_GATEWAY_TOKEN via the secret store. Set INTELLIGENCE_VOICE_ANNOUNCEMENT to the reviewed text.

Keep BYOK-only mode enabled and configure the default ElevenLabs key. The gateway
returns 8 kHz μ-law audio. The bridge sends a random playback mark after the
last frame and discards received audio. The bidirectional model simulator is
restricted to loopback.

Keep the TLS origin fixed. Disable request URL logging at the proxy and bridge because callback paths and one-use media URLs contain credentials. Keep model and carrier secrets out of prompts.

The bridge checks [signed requests](https://platform.koreaaitel.com/docs/webhooks/signature-verification), records [status events](https://platform.koreaaitel.com/docs/webhooks/status) and binds the [stream](https://platform.koreaaitel.com/docs/build/stream) to the prepared call. It relays 20 ms mono PCMU frames at 8 kHz without storing audio. A matching playback mark only confirms a media event. It cannot establish human consent or a completed booking.

If a dial response is lost, use `intelligence_integrations::recover_kat` from the trusted operator. A missing result leaves the operation unresolved. Reconcile with the carrier before any new attempt. Never automatically redial.

In `harness`, run `cargo test --locked -p intelligence-voice` for local checks.

## Live Korean dialogue

Use the same signed callback journal and per-call URLs for dialogue. Choose one
mode per bridge. For a call with explicit consent to send audio for inference,
configure the authenticated intelligence gateway with its OpenAI default key
and BYOK-only mode. Pass a fresh bridge the operator-reviewed instructions.

Omit INTELLIGENCE_VOICE_ANNOUNCEMENT and set INTELLIGENCE_VOICE_INSTRUCTIONS to the approved dialogue instructions.

Each authenticated media stream opens its own [Cloudflare Realtime WebSocket](https://developers.cloudflare.com/ai-gateway/usage/websockets-api/realtime-api/)
to OpenAI gpt-realtime-mini. The session uses 8 kHz PCMU in both directions,
with server-side voice activity detection and no input transcription or tools.
Audio flows to the provider in real time. Keep carrier recording disabled.
The bridge keeps audio in bounded memory and does not persist transcripts.

Speech start clears queued playback and sends the model a truncation request
based on frames already sent to the carrier. Network delay can make this an
overestimate of what the listener heard. Playback marks are unique per reply.
The optional synchronous `notify` callback receives only lifecycle labels.
A session is limited to 60 seconds. Errors close the stream without redialing
or falling back to another provider.

## Booking evidence

A completed KAT call or a playback mark cannot confirm a reservation.
`intelligence_voice::evidence::Evidence` accepts evidence from a
separately trusted booking system through an operator adapter. This is a
local evidence format. KAT does not emit these events. Use a distinct random
secret of at least 32 bytes. Never provide it to a model or caller.

Pass the derived KAT operation ID, exact JSON bytes and lowercase HMAC-SHA256
hex signature to `accept`. The signed fields are `issuer`, `account`, `call`,
`status`, `revision`, `issued`, `expires` and `reference`. Use Unix seconds,
an opaque stable reference and increasing revisions. Submit within five
minutes of issuance. The maximum lifetime is 24 hours. Updates cannot extend
the deadline. Use `offered`, `confirmed` and `cancelled` as distinct states.

Read `status(operation, now)` before reporting an outcome. Only a current
`confirmed` result supports a confirmation. The journal stores a keyed digest
of the reference. Run `purge(now)` periodically to redact expired records. A tombstone prevents replay.
These operations do not cancel a real booking or erase the carrier journal.
