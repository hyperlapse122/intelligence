# Test vectors

These cases describe what every Orbit client does in the same way. Rust runs them in
`crates/client/tests/vectors.rs`, with one test for each file. A binding for another language runs
the same files through its own interface and fails when it ran no case.

A file is `{"define": {…}, "cases": […]}`. Names are unique in a file. `rows` lists the entries of
the behavior ledger that the case covers.

## Pure functions

`{"name", "call", "input", "output"}`. The output must be equal. A function that can fail gives
`{"ok": value}` or `{"error": reason}`. The calls are `merge`, `resolve`, `command_url`,
`read_reply`, `read_event`, `limits`, `events_per_goal`, `features`, `allows_offline_search`,
`timestamp`, `check_goal`, `terms` and `rank`.

## Reducer

`{"name", "from", "steps"}`. The steps start with an empty client, or with the client at the end of
the earlier case `from` in the same file. Each step has:

- `at`: the time in Unix milliseconds. The random id of the step is the same number, padded with
  zeros to 32 digits.
- `event`: the event to apply.
- `effects`: every effect, in order.
- `state`: fields of the client after the event.
- `reads`: questions to the client, such as `{"call": "search", "space", "query", "output"}`. `at`
  asks for another time. The calls are `readable`, `draft`, `search`, `answer_deadline`, `teams` and
  `next_deadline`.

In `effects`, `state` and `reads`, an expected object names only the fields that matter.
`"$only": true` in an object means that it has no other fields. `null` also matches a missing field.
Arrays have to be complete.

## Shorthand

A runner replaces these before it reads the case:

- `{"$text": [[part, count], …]}` is the text with each part repeated.
- `{"$use": name, …}` is the value under `define`, with the other fields laid over it. Objects are
  combined, and everything else is replaced.
