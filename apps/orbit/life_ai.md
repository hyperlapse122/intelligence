# Life summaries and dated proposals

`life_ai.py` summarizes a schedule report and extracts dated proposals from
email or notes. The caller authenticates the person, filters inputs to that
person's authorized data, reviews proposals, and handles persistence.

## Python API

`summarize(config, report) -> str` returns a plain-text summary. It uses Korean
when a report title contains Hangul and English otherwise. The local summary
includes counts and up to three priority titles.

`analyze(report) -> dict` computes both lists locally.

- `conflicts` contains `{"start": int, "end": int, "items": [row, row]}` for
  each pair of overlapping agenda events. The times describe their overlap.
  An event ending when another starts creates no conflict. Tasks have no
  duration and contribute no conflicts.
- `priorities` contains copies of the report rows with a `reason` field.
  Overdue rows come first with `"overdue"`, then pending approval rows with
  `"pending_approval"`, then agenda rows with `"upcoming"`. Within a group,
  rows are ordered by start time, with input order breaking ties.

A report has Unix-second `start` and `end` bounds and four lists named
`agenda`, `overdue`, `completed`, and `pending_approvals`. Each row has
`title`, `start`, `end`, and `origin`. Tasks have `end: null`, and completion
rows have an additional Unix-second `completed_at`. The host can supply a
count as `pending_approvals` when individual approval rows are unavailable.
The count appears in the summary.

`extract(config, documents, now, zone) -> list` accepts documents from the
caller in the following shape.

```python
{
    "source": "personal-mail",
    "item": "message-123",
    "generation": 7,
    "title": "Budget review",
    "text": "Submit the budget by tomorrow at 5 pm.",
}
```

Pass `now` as Unix seconds and `zone` as an IANA name such as `Asia/Seoul`.
Each proposal contains exactly `source: str`, `item: str`,
`generation: int`, `title: str`, `start: int`, and `end: int | None`.
The first three fields identify the supplied document version. The remaining
fields describe the proposed task or event. Times are whole Unix seconds.
Tasks have `end: None`, and an event's end is strictly after its start.
Identical proposals appear once. Results are sorted by start, end, document
identity, and title, with a task's missing end sorting before an event end.

## Local extraction

The local parser looks for dates and times on individual lines of a document's
title and text. It ignores lines quoted with `>`. Use ISO dates, Korean
calendar dates, or the relative terms `today`, `tomorrow`, `오늘`, and
`내일`. Korean month and day without a year use the current local year.
The parser accepts ISO timestamps with explicit offsets, 24-hour clocks,
English `am` and `pm`, and Korean `오전` and `오후`.

- `Planning 2027-01-03 09:00-10:00` gives an event in the supplied zone.
- `팀 회의 1월 3일 오후 2시부터 오후 3시까지` gives an event in the supplied zone.
- `Submit the budget by tomorrow at 5 pm` gives a task. A date-only deadline
  uses local midnight.

Events need explicit start and end times. Tasks need a recognized action or
deadline word. The parser skips invalid times, ambiguous local times such as
repeated daylight saving hours, and same-day time ranges that run backward.
Specify both dates for a range that crosses midnight.

## Optional model

Omit `ai` or pass `{}` to run locally. An application that enables a model
supplies its own OpenAI-compatible Chat Completions endpoint and model.

```python
config = {
    "ai": {
        "endpoint": "https://model.example/v1/chat/completions",
        "model": "configured-model",
        "token_env": "LIFE_AI_TOKEN",
    },
}
```

A URL with a root path or `/v1` expands to `/v1/chat/completions`.
The client uses HTTPS for remote endpoints. It accepts HTTP for `localhost`
and loopback IP literals. Each request goes directly to its configured host
with a 10-second socket timeout. Redirects, URL credentials, and fragments
are rejected. If `token_env` is set, the client reads a bearer token from
that environment variable and falls back locally when it is missing or invalid.

The model receives caller-authorized report or document data in its request.
The client supplies no tools, and treats model output as text or proposal data.
It checks extraction results for the expected fields, supplied document
identity and generation, valid times, and bounded titles. Model suggestions
still need caller review. An invalid response triggers the local fallback
for the whole request. A valid empty extraction returns an empty list.
Transport errors, responses with tool calls, and request or response bodies
over 1 MiB also trigger the local fallback.
