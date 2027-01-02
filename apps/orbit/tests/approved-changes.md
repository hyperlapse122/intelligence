# Approved removals and changes

The owner approved these items on 2027-01-02 as part of the [target architecture](../../../docs/architecture/README.md).
A row of [behaviors.tsv](behaviors.tsv) can have the state `removed:A1` only when item A1 here lists its id. A new id in
that list needs the approval of the owner. Notes in that file refer to the B items, which remove nothing.

## A. Features that go

| Item | Feature | What remains | Rows that go |
| --- | --- | --- | --- |
| A1 | Device pairing codes and the one-time start link | Sign-in in the app. The device list, revocation per device, the limit of 20 devices and the 300-second limit stay. After a device is reported lost, other web sessions end and new sign-ins are locked. One approval, a company administrator or the personal recovery code lets in one new device. Apps ask for a new sign-in when the grant of the identity provider ends, which is a deployment setting. Until then they do not sync in the background. Before, a paired device never expired. | NAT-002 |
| A2 | Google as a way to sign in to Orbit | Google Drive, Gmail and Calendar as sources | none |
| A3 | IMAP IDLE for iCloud Mail | Polling every 5 minutes on both deployments | none |
| A4 | The word2vec file (`embedding_file`) | Text ranking and hashed vectors | CRT-034 CRT-035 |
| A5 | Single-machine install with systemd, configuration files, `install.sh`, `smoke.py` | The two deployments, settings in the database and deployment secrets, the contract tests, a readiness check. `POST /refresh` with a shared secret becomes a signed-in command. | WPO-006 RDY-004 RDY-005 |
| A6 | The embedded agent host in `crates/intelligence` and `examples/rust-consumer` | The harness and the probe app | CRT-006 CRT-014 CRT-021 CRT-022 CRT-023 CRT-024 CRT-025 CRT-026 CRT-027 CRT-028 CRT-029 CRT-040 CRT-041 CRT-042 CRT-043 CRT-044 |
| A7 | Functions no client could reach (`propose_export`, `propose_write`, `history`, `goals.status`, whole-person import) | NDJSON export | LIF-041 LIF-042 LIF-047 LIF-048 |
| A8 | Input forms, fields and data stored by older versions | Nothing. Compatibility was ruled out. | NAT-024 NAT-029 LIF-030 LIF-031 LIF-074 LIF-091 PIN-016 PIN-020 PIN-021 PIN-022 AND-044 CRT-039 |
| A9 | The typed form `/ 일정 추가: home <start> <end> <title>` (add event) | The planner understands the same request in normal Korean, and there is an event form. | NAT-028 LIF-093 LIF-094 |

## B. Behavior that changes

| Item | Change |
| --- | --- |
| B1 | Changes to different lines of a draft are merged automatically more often than before, also when lines were added or removed. Each merge is listed and can be undone. Two lines can still contradict each other afterwards, and the app cannot detect that. The same line always asks. |
| B2 | At the end of the offline period downloaded data is erased, but unsent edits stay sealed until the next sign-in. |
| B3 | The audit chain is checked at its end on each read and in full once a day. |
| B4 | Approval buttons are disabled offline, with the reason. |
| B5 | `voice-bridge` stays out of the company deployment, because it needs AI Gateway. Orbit does not use it. |
| B6 | An old or missing document row put back into the database is found at the next publication or by the daily check, not on every load. |
| B7 | A local time that occurs twice when clocks change is asked about everywhere. Before, Android took the first one and the server refused. |
| B8 | After sign-out an export stops at the next page of at most 50 records, not at the next record. |
| B9 | On the personal deployment a calendar entry, task or notification whose connection broke is marked "result unknown" and waits for the person. Before, a refused connection was retried by itself. Workers cannot tell the two apart, and retrying could send twice. |
| B10 | Someone who can read the database or a backup sees counts, sizes, statuses and due times of goals, records and approvals, but no content. Before, one sealed block per person hid these too. |
