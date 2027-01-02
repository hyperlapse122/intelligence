"""Draft a scoped workflow without scheduling jobs or staging writes."""

import re
import time
from datetime import datetime, timedelta
from zoneinfo import ZoneInfo

import goals
import life_ai
import limits

_DAY = re.compile(r"모레|" + life_ai._DATE, re.IGNORECASE)
_CLOCK = re.compile(
    r"(?<![0-9])(?:오전\s*|오후\s*)?[0-9]{1,2}(?::[0-9]{2}|시(?!간)(?:\s*[0-9]{1,2}분|\s*반)?)"
)
_DURATION = re.compile(
    r"(?<![0-9])(?:(한|두|[0-9]{1,2})\s*시간|([0-9]{1,3})\s*분)\s*동안"
)
_CREATE = re.compile(
    r"(?:추가|등록|잡아|만들어|넣어|예약)\s*(?:해|해\s*줘|해\s*주세요|해줘요|줘|주세요|해요|하기)?[.! ]*$"
)
_STOP = re.compile(r"말고|하지\s*마|취소|삭제|빼\s*줘|반복|매주|매일")


def _targets(app, team):
    if team is not None:
        return []
    try:
        app.guard("external", None)
    except PermissionError:
        return []
    return sorted(
        name
        for name, target in app.config.get("targets", {}).items()
        if target.get("owner") == "person:" + app.person and target.get("calendar_id")
    )


def _interval(day, clocks, duration, zone):
    if not day or len(clocks) != (1 if duration else 2):
        return None
    today = datetime.fromtimestamp(time.time(), ZoneInfo(zone)).date()
    try:
        date = today + timedelta(days=2) if day == "모레" else life_ai._day(day, today)
        first = re.sub(r"시\s*반", "시 30분", clocks[0])
        if re.match(r"[1-9]시|1[01]시", first):
            return None
        start = life_ai._instant(date, first, zone)
        if start is None:
            return None
        if duration:
            hours, minutes = duration
            count = (
                int(minutes)
                if minutes
                else 60 * int({"한": 1, "두": 2}.get(hours, hours))
            )
            if 0 < count < 1440:
                return start, start + count * 60
            return None
        last = re.sub(r"시\s*반", "시 30분", clocks[1])
        if first.startswith("오후") and re.match(r"(?:[1-9]|1[01])(?:시|:)", last):
            last = "오후 " + last
        end = life_ai._instant(date, last, zone)
    except (ValueError, OverflowError):
        return None
    if end is not None and start < end:
        return start, end


def _prior_event(previous, targets, zone):
    write = previous.get("write") if previous else None
    if (
        not isinstance(write, dict)
        or set(write) != {"name", "action"}
        or write["name"] not in targets
    ):
        return None
    action = write.get("action")
    if (
        not isinstance(action, dict)
        or set(action) != {"kind", "verb", "title", "start", "end"}
        or action["kind"] != "event"
        or action["verb"] != "create"
        or not life_ai._plain_text(action["title"], 4096)
        or type(action["start"]) is not int
        or type(action["end"]) is not int
        or action["start"] >= action["end"]
    ):
        return None
    try:
        for key in ("start", "end"):
            datetime.fromtimestamp(action[key], ZoneInfo(zone))
    except (OverflowError, ValueError, OSError):
        return None
    return write


def _calendar(query, targets, zone, team, previous, message):
    # Keep the reviewed form's absolute times across midnight. Replay text
    # only when resolving incomplete requests without a usable event.
    prior = _prior_event(previous, targets, zone)
    step_only = (
        re.search(r"추천|통합|요약|정리|검토|제안|우선순위|단계", message)
        and not re.search(r"일정|캘린더|제목", message)
        and not _DAY.search(message)
        and not _CLOCK.search(message)
    )
    if previous and step_only and not prior:
        return None, None
    lines = [] if step_only and prior else (message if prior else query).splitlines()
    requests = [
        i
        for i, line in enumerate(lines)
        if _CREATE.search(line) and re.search(r"일정|캘린더|회의|미팅|약속", line)
    ]
    if len(requests) > 1:
        return (
            None,
            "일정을 한 번에 하나씩 등록해 주세요. 먼저 추가할 일정을 다시 알려 주세요.",
        )
    index = requests[0] if requests else None
    if index is None and not prior:
        return None, None
    if team is not None:
        return None, "팀에서는 조회만 할 수 있어요. 일정은 개인 공간에서 추가해 주세요."
    if not targets:
        return (
            None,
            "일정을 추가할 수 있는 개인 캘린더가 없어요. 연결과 권한을 확인해 주세요.",
        )

    day = name = title = duration = None
    clocks = []
    interval = None
    if index is None:
        action = prior["action"]
        name, title = prior["name"], action["title"]
        interval = action["start"], action["end"]
        begin = datetime.fromtimestamp(action["start"], ZoneInfo(zone))
        finish = datetime.fromtimestamp(action["end"], ZoneInfo(zone))
        day = begin.date().isoformat()
        clocks = [begin.strftime("%H:%M"), finish.strftime("%H:%M")]
    for i, line in enumerate(lines[index:], start=int(index is None)):
        if i and _STEP_EDIT.search(line) and not re.search(r"캘린더|일정", line):
            continue
        if _STOP.search(line):
            return None, "일정 추가를 초안에서 뺐어요."
        rename = re.fullmatch(
            r"(?:일정\s*)?제목[을은]?\s+(.+?)(?:으로|로)\s*(?:바꿔|변경해)\s*(?:줘|주세요)?[.!]?",
            line,
        )
        if i and rename:
            title = rename[1].strip(" ‘“’”\"'")
            continue
        if not i:
            line = re.split(
                r"(?:확인하고|조회하고|찾아보고|검색하고|정리하고|알아보고)\s+", line
            )[-1]
        days = _DAY.findall(line)
        durations = _DURATION.findall(line)
        line = _DURATION.sub(" ", line)
        matches = list(_CLOCK.finditer(line))
        times = [match[0] for match in matches]
        if len(matches) == 2 and not re.fullmatch(
            r"\s*(?:부터|[-~–—])\s*", line[matches[0].end() : matches[1].start()]
        ):
            return None, "시작 시간과 종료 시간을 하나씩 알려 주세요."
        if days or durations or times:
            interval = None
        if len(days) > 1 or len(times) > 2 or len(durations) > 1:
            return None, "한 번에 일정 하나의 날짜와 시간을 알려 주세요."
        if days:
            day = days[0]
        if times:
            clocks = times
            if len(times) == 2:
                duration = None
        if durations:
            duration = durations[0]
        rest = _CLOCK.sub(" ", _DAY.sub(" ", _CREATE.sub("", line)))
        found = [
            t
            for t in targets
            if re.search(r"(?<!\w)" + re.escape(t) + r"(?=\s|에|으?로|$)", rest)
        ]
        if len(found) > 1:
            return None, "캘린더를 하나만 골라 주세요."
        if found:
            name = found[0]
            rest = rest.replace(name, " ", 1)
        elif re.search(r"\S+\s*캘린더에", rest):
            return None, "연결된 캘린더 이름을 알려 주세요."
        rest = re.sub(
            r"캘린더(?:에|로)?|일정[을를]?|부터|까지로?|[~–—]|(?:^|\s)(?:에|으?로|바꿔\s*줘|변경해\s*줘)(?=\s|$)",
            " ",
            rest,
        )
        rest = " ".join(rest.split()).strip(" -,.")
        if not i:
            title = re.sub(r"[을를]$", "", rest).strip(" ‘“’”\"'")
        elif rest:
            return (
                None,
                "일정 추가를 보류했어요. 새 일정의 제목과 시간을 함께 알려 주세요.",
            )
    if not name and len(targets) != 1:
        return None, "어느 캘린더에 추가할까요? " + ", ".join(targets)
    if not title:
        return None, "추가할 일정의 제목과 시간을 함께 알려 주세요."
    interval = interval or _interval(day, clocks, duration, zone)
    if not interval:
        return (
            None,
            "날짜와 시작·종료 시간을 알려 주세요. 예를 들어 내일 오후 3시부터 4시까지요.",
        )
    start, end = interval
    name = name or targets[0]
    action = {
        "kind": "event",
        "verb": "create",
        "title": title,
        "start": start,
        "end": end,
    }
    begin = datetime.fromtimestamp(start, ZoneInfo(zone))
    when = begin.strftime("%Y-%m-%d %H:%M")
    finish = datetime.fromtimestamp(end, ZoneInfo(zone))
    until = finish.strftime(
        "%H:%M" if begin.date() == finish.date() else "%Y-%m-%d %H:%M"
    )
    return {"name": name, "action": action}, (
        f"{name}에 ‘{title}’ 일정을 {when}~{until}({zone})로 제안할까요? "
        "실행 후 별도로 승인해야 캘린더에 추가돼요."
    )


_STEP_EDIT = re.compile(
    r"(추천|지식 통합|통합|요약|정리)(?:\s*단계)?[을를은는도]?\s*(빼|제외|삭제|없이|제거|필요\s*없|추가|넣어)"
)


_SEPARATOR = re.compile(
    r"\s*(?:[,;\n]+|그리고\s+|(?:추가|등록)하고\s+|"
    r"(?:하고|와|과|추가해\s*줘[.!]?|등록해\s*줘[.!]?)\s+(?=(?:오늘|내일|모레|오전|오후|[0-9])))\s*"
)


def _events(query, targets, zone, team, previous, message, limit):
    limit_reply = (
        f"일정은 최대 {limit}개까지 제안할 수 있어요. 요청을 나눠 주세요."
        if limit
        else "이 계정에서는 일정을 제안할 수 없어요. 조회할 내용만 알려 주세요."
    )
    prior = previous.get("writes") if previous else None
    if prior is not None:
        if not isinstance(prior, list) or not prior:
            return [], "일정의 대상과 시간을 확인한 뒤 다시 입력해 주세요."
        if len(prior) > limit:
            return [], limit_reply
        if not all(_prior_event({"write": w}, targets, zone) for w in prior):
            return [], "일정의 대상과 시간을 확인한 뒤 다시 입력해 주세요."
        if _STOP.search(message) and not _STEP_EDIT.search(message):
            return [], "일정 추가를 초안에서 뺐어요."
        if not _CREATE.search(message) or _STEP_EDIT.search(message):
            return (
                prior,
                "일정은 그대로 두었어요. 아래에서 각 일정을 직접 수정할 수 있어요.",
            )

    parts = [part for part in _SEPARATOR.split(message) if part]
    intent = _CREATE.search(message) and re.search(
        r"일정|캘린더|회의|미팅|약속", message
    )
    if not intent or len(parts) < 2:
        # A new request must not replay a previous batch as a single event.
        source = message if prior else query
        write, reply = _calendar(source, targets, zone, team, previous, message)
        if write and not limit:
            return [], limit_reply
        if prior and write:
            if write in prior:
                return prior, "이미 초안에 있는 일정이에요. 각 일정을 확인해 주세요."
            if len(prior) == limit:
                return prior, limit_reply
            return [
                *prior,
                write,
            ], "일정을 하나 더 제안했어요. 각 일정을 검토해 주세요."
        return [write] if write else [], reply

    # An introductory search clause can precede a list of complete events.
    if not (_CLOCK.search(parts[0]) or _DAY.search(parts[0])) and re.search(
        r"확인|조회|검색|정리|추천", parts[0]
    ):
        parts.pop(0)
    writes = list(prior or [])
    if len(writes) + len(parts) > limit:
        return [], limit_reply
    day = None
    for number, part in enumerate(parts, 1):
        if match := _DAY.search(part):
            day = match[0]
        elif day:
            part = day + " " + part
        line = _CREATE.sub("", part).strip() + " 일정 추가"
        write, reply = _calendar(line, targets, zone, team, None, line)
        if not write or write in writes:
            detail = reply if not write else "같은 일정이 두 번 들어 있어요."
            return (
                [],
                f"{number}번째 일정을 확인해 주세요. {detail} 전체 일정을 다시 알려 주세요.",
            )
        writes.append(write)
    return (
        writes,
        f"일정 {len(writes)}개를 제안했어요. 실행 후 각 일정을 따로 승인해 주세요.",
    )


def _revise_steps(previous, message, steps):
    prior = previous.get("steps") if previous else None
    if (
        isinstance(prior, list)
        and prior
        and prior[0] == "reason"
        and len(prior) <= 3
        and all(isinstance(v, str) and v in goals._FIELDS for v in prior)
        and len(set(prior)) == len(prior)
    ):
        steps = list(prior)
        for pattern, step in [
            (r"정리|종합|검토|요약|기억|통합", "consolidate"),
            (r"추천|제안|계획|우선순위|다음 할 일", "recommend"),
        ]:
            if re.search(pattern, message) and step not in steps:
                steps.append(step)
    for label, op in _STEP_EDIT.findall(message):
        step = "recommend" if label == "추천" else "consolidate"
        if op in ("추가", "넣어"):
            if step not in steps:
                steps.append(step)
        elif step in steps:
            steps.remove(step)
    return steps


def draft(app, team, body):
    app.guard("goals", team)
    message = body.get("message")
    previous = body.get("previous")
    if not life_ai._plain_text(message, 4096, multiline=True):
        raise ValueError("Invalid studio message")
    query = message.strip()
    if previous is not None:
        if not isinstance(previous, dict) or not life_ai._plain_text(
            previous.get("query"), 4096, multiline=True
        ):
            raise ValueError("Invalid studio draft")
        query = previous["query"].strip() + "\n" + query
    if len(query) > 4096 or " / 일정 추가: " in query:
        raise ValueError("Invalid studio query")

    policy = limits.get(app.config)
    targets = _targets(app, team)
    writes, reply = _events(
        query,
        targets,
        app.config.get("zone") or app.zone,
        team,
        previous,
        message.strip(),
        min(policy["events"], policy["budget"] - 1),
    )
    config = app.model_config(team)
    step_limit = min(len(goals._FIELDS), policy["budget"] - len(writes))
    steps = (
        goals._model_steps(config, "plan", query, step_limit)
        if config.get("ai")
        else None
    )
    if not steps:
        steps = ["reason"]
        if re.search(r"정리|종합|검토|요약|기억", query):
            steps.append("consolidate")
        if re.search(r"추천|제안|계획|우선순위|다음 할 일", query):
            steps.append("recommend")
    return {
        "query": query,
        "steps": _revise_steps(previous, message, steps)[:step_limit],
        "targets": targets,
        "write": writes[0] if len(writes) == 1 else None,
        **({"writes": writes} if len(writes) > 1 else {}),
        "reply": reply
        or "요청에 맞춰 조회 단계를 정했어요. 실행 전에 단계를 바꿀 수 있어요.",
    }
