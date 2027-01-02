"""Draft a scoped workflow without scheduling jobs or staging writes."""

import re
import time
from datetime import datetime, timedelta
from functools import lru_cache
from zoneinfo import ZoneInfo, available_timezones

import goals
import life_ai
import life_writes
import limits

_CHOICE_WORD = r"(?:또는|아니면|혹은|이거나|거나|이나|나|이랑|랑|와|과|하고|그리고|및)"
_DATE_PARTICLE = r"(?:에서|에|으?로|부터|까지|이)?(?:은|는|도|이|가)?"
_DAY = re.compile(
    rf"(?<![가-힣])(?:모레|{life_ai._DATE})(?=(?:{_DATE_PARTICLE}|{_CHOICE_WORD}|말고|오전|오후)(?![가-힣]))",
    re.IGNORECASE,
)
_WEEKDAY = r"(?:\s*\(\s*[월화수목금토일](?:요일)?\s*\)|\s+[월화수목금토일]요일)"
_DATE_DETAIL = rf"(?:{_WEEKDAY})?{_DATE_PARTICLE}"
_DAY_WITH_PARTICLE = re.compile(
    rf"{_DAY.pattern}{_DATE_DETAIL}(?![가-힣])|{_DAY.pattern}", re.IGNORECASE
)
_CLOCK = re.compile(
    r"(?<![0-9])(?:오전\s*|오후\s*)?[0-9]{1,2}(?::[0-9]{2}|시(?!간|즌)(?:\s*[0-9]{1,2}분|\s*반)?)"
)
_CLOCK_CHOICE = (
    rf"{_CLOCK.pattern}(?:\s*(?:부터|에서|[-~–—])\s*{_CLOCK.pattern}(?:\s*까지)?)?"
)
_CHOICE_JOIN = rf"\s*(?:[,，/／]\s*(?:{_CHOICE_WORD})?|{_CHOICE_WORD})\s*"


def _alternatives(pattern):
    return re.compile(rf"{pattern}(?:{_CHOICE_JOIN}{pattern})+", re.IGNORECASE)


_DURATION_VALUE = r"(?<![0-9])(?:(한|두|[0-9]{1,2})\s*시간(?:\s*([0-9]{1,2})\s*분)?|([0-9]{1,3})\s*분)"
_DURATION = re.compile(_DURATION_VALUE + r"\s*동안")

# Leave a shared clock after a list of dates for the clock parser.
# Only consume the trailing time if earlier dates had their own slots.
_REJECTION = r"(?:대신(?:에)?|아니라|아니고|아닌|아님|말고)"
_DATE_JOIN = rf"(?:{_CHOICE_JOIN}|\s*{_REJECTION}\s*|\s*(?:부터|에서|[-~～–—·])\s*|\s+(?=[0-9]{{1,2}}일(?![가-힣])))"
# When replacing a rejected slot, consume durations only when the clock
# or duration is marked. A bare "1시간 운동" can be the user's title.
_SLOT_LENGTH = rf"{_DURATION_VALUE}(?:\s*반)?"
_LENGTH_MARK = r"(?:동안|간)(?![가-힣])"
_DATE_SLOT = (
    rf"{_CLOCK_CHOICE}(?:\s*(?:부터\s*{_SLOT_LENGTH}(?:\s*{_LENGTH_MARK})?"
    rf"|{_SLOT_LENGTH}\s*{_LENGTH_MARK}))?"
)
_DATE_OPTION = re.compile(rf"{_DAY.pattern}|[0-9]{{1,2}}일", re.IGNORECASE)
# Relative periods are alternatives, not concrete dates. Ask for an
# explicit day before constructing a write, even when a clock is present.
_PERIOD_OPTION = (
    r"(?:(?:이번|다음)\s*(?:주말|주(?:\s*[월화수목금토일]요일)?|달(?:\s*[0-9]{1,2}일)?)"
    r"|주말|주중|평일|[월화수목금토일]요일)"
)
_DATE_SET = re.compile(
    rf"{_DAY.pattern}{_DATE_DETAIL}"
    rf"(?:(?:\s*{_DATE_SLOT})?{_DATE_JOIN}(?:{_DATE_OPTION.pattern}|(?P<period>{_PERIOD_OPTION})){_DATE_DETAIL})+",
    re.IGNORECASE,
)
_CLOCK_CHOICES = _alternatives(_DATE_SLOT)
_REPLACED_CLOCK = re.compile(_DATE_SLOT)
_DURATION_CHOICES = _alternatives(rf"{_SLOT_LENGTH}(?:\s*{_LENGTH_MARK})?")
_CHOICE_SUFFIX = re.compile(
    r"^\s*(?:사이|(?:(?:둘|셋|두\s*날)\s*)?중)(?:에서|에)?"
    r"(?:\s*(?:(?:가능한|편한|좋은)\s*(?:날짜|날|시간|하루)|하나|하루|"
    r"아무\s*(?:날짜|날|하루|시간)(?:이나|나)?)(?:에|로)?)?(?=\s|$)"
)
_KOREAN_ZONE = (
    r"(?:(?:미국|유럽|호주|캐나다)\s*)?"
    # Frequency modifiers introduce a title, not a regional time label.
    r"(?!(?:일간|주간|월간|분기별|연간)\s+시간\s)[가-힣A-Za-z]{2,32}?\s*"
    # A trailing "시간" before the event noun belongs to the title.
    r"(?:(?:현지\s*)?(?:표준|일광\s*절약|서머)\s*시(?:간|각)?|"
    r"현지\s*시(?:간|각)|시각|시간(?!\s*(?:일정|약속|관리\b|$)))"
    r"(?:대)?(?:\s*기준)?(?:으로는|으로|로|에)?"
)
_ZONE = (
    r"(?:[A-Za-z_]+(?:/[A-Za-z_0-9+-]+)+|[A-Za-z]{2,6}(?=부터|까지)|"
    r"UTC|GMT|KST|AEST|AEDT|[AP]\.?M\.?|PST|PDT|EST|EDT|CST|CDT|MST|MDT|JST|CET|CEST|Z)"
    r"(?![A-Za-z])(?:\s*[+-]\d{1,2}(?::?\d{2})?)?"
)


# Zone labels may precede the range or follow a Korean time particle.
# Remove the entire token on correction before interpreting offset digits.
@lru_cache(maxsize=1)
def _zone_marker(year):
    # Match the abbreviations used by the installed zone database in
    # both seasons without interpreting arbitrary Latin titles as zones.
    names = set()
    for name in available_timezones():
        zone = ZoneInfo(name)
        for month in (1, 7):
            label = datetime(year, month, 1, tzinfo=zone).tzname()
            if label and label.isascii() and label.isalpha() and label.isupper():
                names.add(label)
    # Parentheses explicitly mark a zone. Keep bare words such as "eat",
    # "cat" and "west" available in event titles.
    catalog = "|".join(sorted(names))
    offset = r"[+−-]\d{1,2}(?::?\d{2})?(?![\d:시])"
    return re.compile(
        rf"\(\s*(?:{_KOREAN_ZONE}|[가-힣A-Za-z][가-힣A-Za-z ]{{0,48}}\s+시(?:간|각))\s*\)|"
        # Compound labels after a time range (country and city) are one unit.
        rf"(?<=\d:\d\d)\s+(?:[가-힣A-Za-z]{{2,24}}\s+){{1,2}}{_KOREAN_ZONE}(?![가-힣])|"
        rf"(?<![가-힣])(?!(?:시|분|반)?(?:부터|까지)\s){_KOREAN_ZONE}(?![가-힣])|"
        # A bare minus followed by a clock can delimit a valid time range.
        rf"\(\s*{offset}\s*\)|(?<=까지)\s*{offset}|(?<!\w)[+−-]\d{{4}}(?!\d)|"
        rf"(?<![A-Za-z])(?:\(\s*{_ZONE}\s*\)|{_ZONE}|"
        rf"\(\s*(?:{catalog})\s*\)|(?-i:{catalog})(?![A-Za-z]))",
        re.IGNORECASE,
    )


_UNSUPPORTED_CLOCK = re.compile(
    r"(?:[0-9]|[:.,]\d+|\s*(?:[+-]\d{4}|[+-]\d{1,2}(?![:0-9시])|[+]\d{1,2}:\d{2}|\d+초))"
)

_RENAME = re.compile(
    r"(?:일정\s*)?제목[을은]?\s+(.+?)(?:으로|로)\s*(?:바꿔|변경해)\s*(?:줘|주세요)?[.!]?"
)
_CREATE = re.compile(
    r"(?:추가|등록|잡아|만들어|넣어|예약)\s*(?:해|해\s*줘|해\s*주세요|해줘요|줘|주세요|해요|하기)?[.! ]*$"
)
_REMOVE = re.compile(
    r"(?:일정|캘린더|예약|추가|등록|약속|회의|미팅|전부|모두|전체|초안|에서|[을를은는]\s*)*"
    r"\s*(?:취소|삭제|빼|제거|하지\s*마(?:세요)?)(?:해)?\s*(?:줘|주세요|요)?[.!]?"
)
_STOP = re.compile(r"말고|하지\s*마|취소|삭제|제거|빼\s*줘|반복|매주|매일")


def _stops_calendar(text):
    # Between two dates or times, 말고 rejects the first option only.
    if "말고" in text:
        for pattern in (_DATE_SET, _REJECTED_TIME):
            text = pattern.sub(lambda m: m[0].replace("말고", "대신"), text)
    return _STOP.search(text)


_TIME_OPTION = rf"(?:{_DATE_SLOT}|오전|오후|아침|점심|저녁)"
_REJECTED_TIME = re.compile(
    rf"{_TIME_OPTION}{_DATE_PARTICLE}\s*{_REJECTION}\s*{_TIME_OPTION}{_DATE_PARTICLE}(?![가-힣])"
)
_REJECTED_START = re.compile(
    rf"(?:{_DAY.pattern}{_DATE_DETAIL}|{_TIME_OPTION}{_DATE_PARTICLE})\s*{_REJECTION}"
)


def _unresolved_replacement(line):
    # If a rejected value has no parseable alternative, replaying this
    # line must not supply either the rejected value or a corrupted title.
    if not _REJECTED_START.search(line):
        return False
    remaining = _REJECTED_TIME.sub(" ", _DATE_SET.sub(" ", line))
    return bool(_REJECTED_START.search(remaining))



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


def target_groups(app, targets):
    """Expose only visible alias names, never provider configuration."""
    canonical = {}
    groups = {}
    for name in targets:
        key = goals._encoded(life_writes.event_destination(app.config["targets"][name]))
        groups[name] = canonical.setdefault(key, name)
    return groups


def _calendar_date(day, zone):
    today = datetime.fromtimestamp(time.time(), ZoneInfo(zone)).date()
    return today + timedelta(days=2) if day == "모레" else life_ai._day(day, today)


def _choice_dates(days, zone):
    # A leading year applies to the following shorthand dates. Preserve
    # each full date so that choices across New Year remain distinguishable.
    choices = []
    year = None
    for value in days:
        if choices and re.fullmatch(r"[0-9]{1,2}일", value):
            try:
                choices.append(choices[-1].replace(day=int(value[:-1])))
            except ValueError:
                pass
            continue
        korean = life_ai._KOREAN_DATE.fullmatch(value)
        if re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", value):
            year = value[:4] + "년"
        elif not korean:
            # A relative day like tomorrow may cross New Year, but it
            # does not qualify a separate month/day phrase.
            year = None
        elif korean[1]:
            year = korean[1]
        elif year:
            value = f"{year} {value}"
        try:
            resolved = _calendar_date(value, zone)
        except (ValueError, OverflowError):
            continue
        choices.append(resolved)
    return choices


def _interval(day, clocks, duration, zone, seconds, end_days):
    if not day or len(clocks) != (1 if duration else 2):
        return None
    try:
        date = _calendar_date(day, zone)
        first = re.sub(r"시\s*반", "시 30분", clocks[0])
        if re.match(r"[1-9]시|1[01]시", first):
            return None
        start = life_ai._instant(date, first, zone)
        if start is None:
            return None
        start += seconds[0]
        if duration:
            hours, extra, minutes = duration
            if extra and int(extra) >= 60:
                return None
            count = (
                int(minutes)
                if minutes
                else 60 * int({"한": 1, "두": 2}.get(hours, hours)) + int(extra or 0)
            )
            if 0 < count < 1440:
                return start, start + count * 60
            return None
        last = re.sub(r"시\s*반", "시 30분", clocks[1])
        if first.startswith("오후") and re.match(r"(?:[1-9]|1[01])(?:시|:)", last):
            last = "오후 " + last
        end = life_ai._instant(date + timedelta(days=end_days), last, zone)
    except (ValueError, OverflowError):
        return None
    if end is not None and start < end + seconds[1]:
        return start, end + seconds[1]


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


def _literal_pattern(targets):
    quoted = r"""“[^”\n]+”|‘[^’\n]+’|"[^"\n]+"|'[^'\n]+'"""
    aliases = "|".join(re.escape(t) for t in sorted(targets, key=len, reverse=True))
    if aliases:
        quoted += rf"|(?<!\S)(?P<alias>{aliases})(?=\s*캘린더(?:에|로))"
    return re.compile(quoted)


def _object_particle(text, index):
    # After a Hangul syllable with no final consonant the particle is 를.
    # Thus the 을 in 가을, 마을 or 노을 belongs to the noun itself.
    if index and text[index] == "을" and "가" <= text[index - 1] <= "힣":
        return (ord(text[index - 1]) - ord("가")) % 28 != 0
    return True


def _calendar_literals(line, targets):
    # Plain-text validation excludes the markers. Mask literal spans before
    # scanning for commands, dates and times, then restore them by position.
    quoted = []

    def protect(match):
        quoted.append(f'"{match[0]}"' if match.lastgroup == "alias" else match[0])
        return "\x00"

    line = _literal_pattern(targets).sub(protect, line)
    alias = None
    clause = re.search(r"(?<!\S)일정[을를]\s+(.+?)\s*캘린더(?:에|로)", line)
    if clause:
        start, end = clause.span(1)
        offset = line[:start].count("\x00")
        count = clause[1].count("\x00")
        alias = _restore_titles(clause[1], quoted[offset : offset + count])
        if clause[1] == "\x00":
            alias = alias[1:-1].strip()
        del quoted[offset : offset + count]
        line = line[:start] + "\x01 " + line[end:]
    return line, quoted, alias


def _restore_titles(text, quoted):
    pieces = iter(quoted)
    return re.sub("\x00", lambda _: next(pieces), text)


def _calendar(
    query,
    targets,
    zone,
    team,
    previous,
    message,
    context=None,
    *,
    require_destination=False,
):
    # Keep the reviewed form's absolute times across midnight. Replay text
    # only when resolving incomplete requests without a usable event.
    prior = _prior_event(previous, targets, zone)
    step_only = (
        re.search(r"추천|통합|요약|정리|검토|제안|우선순위|단계", message)
        and not re.search(r"일정|캘린더|제목", message)
        and not (_CREATE.search(message) and re.search(r"회의|미팅|약속", message))
        and not _DAY.search(message)
        and not _CLOCK.search(message)
    )
    if previous and step_only and not prior:
        return None, None
    lines = [] if step_only and prior else (message if prior else query).splitlines()
    requests = [
        i
        for i, line in enumerate(lines)
        if _event_intent(line) and not (i and _time_followup(line, targets))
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

    date_choices = []
    day = name = title = duration = None
    explicit_destination = False
    unresolved_target = False
    clocks = []
    end_days = 0
    seconds = (0, 0)
    interval = None
    if index is None:
        action = prior["action"]
        name, title = prior["name"], action["title"]
        interval = action["start"], action["end"]
        begin = datetime.fromtimestamp(action["start"], ZoneInfo(zone))
        finish = datetime.fromtimestamp(action["end"], ZoneInfo(zone))
        end_days = (finish.date() - begin.date()).days
        seconds = begin.second, finish.second
        date_choices = [begin.date()]
        day = begin.date().isoformat()
        clocks = [begin.strftime("%H:%M"), finish.strftime("%H:%M")]

    def ambiguous(reply):
        # Do not persist alternatives as if they were accepted details.
        if context is not None and previous and not team:
            context["keep_editor"] = True
        return None, reply

    for i, line in enumerate(lines[index:], start=int(index is None)):
        line_index = (index or 0) + i
        if i and line.strip() in targets:
            name = line.strip()
            unresolved_target = False
            continue
        if i and (rename := _RENAME.fullmatch(line)):
            title = rename[1].strip(" ‘“’”\"'")
            continue
        line, quoted, alias = _calendar_literals(line, targets)
        if i and _CLOCK.search(line):
            line = _TIME_PREFIX.sub("", line)
            line = re.sub(r"(?<=까지)요[.!?。]?\s*$", "", line)
        if (
            i
            and _STEP_EDIT.search(line)
            and not _CLOCK.search(line)
            and not re.search(r"캘린더|일정", line)
        ):
            continue
        if _unresolved_replacement(line):
            return ambiguous("새 일정을 ‘모레 15:00~16:00 회의 일정 추가해 줘’처럼 날짜, 시간, 제목을 넣어 다시 요청해 주세요.")
        if _stops_calendar(line):
            if (
                i
                and not prior
                and (re.match(r"다른\s*일정", line.strip()) or "말고" in line)
            ):
                if line_index < len(lines) - 1:
                    continue
                return (
                    None,
                    "추가 중인 일정을 취소하려면 ‘일정 취소’라고 입력해 주세요.",
                )
            return None, "일정 추가를 초안에서 뺐어요."
        if not i:
            parts = re.split(
                r"(?:확인하고|조회하고|찾아보고|검색하고|정리하고|알아보고)\s+", line
            )
            line = parts[-1]
            quoted = quoted[sum(part.count("\x00") for part in parts[:-1]) :]
        # Normalize attached coordinators only between two date tokens,
        # after masking literal titles and destination names.
        line = re.sub(
            rf"((?:오늘|내일|모레|{life_ai._DATE})\s*)({_CHOICE_WORD})(?=오늘|내일|모레|[0-9])",
            r"\1\2 ",
            line,
        )
        line = line.translate(str.maketrans("〜～∼", "~~~"))
        # A day-only reply can revise the time too. Resolve it before
        # processing clocks, so a new time never lands on the old date.
        if i and date_choices and (short := re.match(r"^\s*([0-9]{1,2})일(?=\s|\(|로|에|$)", line)):
            number = int(short[1])
            matching = [d for d in date_choices if d.day == number]
            months = {(d.year, d.month) for d in matching or date_choices}
            if len(months) != 1:
                return ambiguous("연도와 월을 포함해 날짜를 다시 알려 주세요.")
            year, month = months.pop()
            line = f"{year}년 {month}월 {number}일" + line[short.end():]
        days = _DAY.findall(line)
        # Only strip zone labels on rejected alternatives being replaced.
        # New requests and the correction itself still require local times.
        if len(days) > 1 and previous and not prior and line_index < len(lines) - 1:
            normalized = _zone_marker(datetime.now().year).sub(" ", line)
            candidate = _DATE_SET.search(normalized)
            if candidate and _CLOCK.search(candidate[0]):
                line = normalized
        dated = _DATE_SET.search(line)
        if dated or len(days) > 1:
            # Replace dated alternatives as a unit. Never inherit either
            # date when a reply supplies only a time.
            if not (dated and previous and not prior and line_index < len(lines) - 1):
                return ambiguous("한 번에 일정 하나의 날짜와 시간을 알려 주세요.")
            if not dated["period"]:
                date_choices = _choice_dates(_DATE_OPTION.findall(dated[0]), zone)
            tail = line[dated.end() :]
            if _CLOCK.search(dated[0]):
                tail = re.sub(
                    rf"^\s*{_DATE_SLOT}(?:{_CHOICE_JOIN}{_DATE_SLOT})*", " ", tail
                )
            tail = _CHOICE_SUFFIX.sub(" ", tail)
            line = line[: dated.start()] + " " + tail
            days = _DAY.findall(line)
        # Record only dates consumed by this parser. A calendar choice or
        # a renamed title can also be spelled like a relative day.
        if len(days) == 1:
            day = days[0]
            if date_choices and re.fullmatch(life_ai._MONTH_DAY, day):
                _, month, number = life_ai._KOREAN_DATE.fullmatch(day).groups()
                matching = [d for d in date_choices if (d.month, d.day) == (int(month), int(number))]
                years = {d.year for d in matching or date_choices}
                if len(years) != 1:
                    return ambiguous("연도를 포함해 날짜를 다시 알려 주세요.")
                day = f"{years.pop()}년 {day}"
            if (
                previous
                and line_index < len(lines) - 1
                and previous.get("pending_date")
            ):
                day = previous["pending_date"]
            marker = re.match(_WEEKDAY, line[_DAY.search(line).end() :])
            if context is not None or marker:
                try:
                    resolved = _calendar_date(day, zone)
                    date_choices = [resolved]
                except (ValueError, OverflowError):
                    if context is not None:
                        context.pop("pending_date", None)
                    if marker and line_index == len(lines) - 1:
                        return ambiguous("날짜를 다시 확인해 주세요.")
                    day = None
                else:
                    if context is not None:
                        context["pending_date"] = resolved.isoformat()
                    if marker and marker[0].strip().strip("()").strip()[0] != "월화수목금토일"[resolved.weekday()]:
                        if line_index == len(lines) - 1:
                            return ambiguous("날짜와 요일이 다릅니다. 날짜를 다시 알려 주세요.")
                        day = None
        line, zones = (
            _zone_marker(datetime.now().year).subn(" ", line)
            if _CLOCK.search(line)
            else (line, 0)
        )
        # A later choice replaces the entire set of proposed ranges.
        # Leave the shared date and title intact, including quoted words.
        alternatives = _CLOCK_CHOICES.search(line) or _REJECTED_TIME.search(line)
        if not alternatives and _CLOCK.search(line):
            alternatives = _DURATION_CHOICES.search(line)
        if alternatives:
            if not (previous and not prior and line_index < len(lines) - 1):
                return ambiguous("시작 시간과 종료 시간을 하나씩 알려 주세요.")
            tail = _CHOICE_SUFFIX.sub(" ", line[alternatives.end() :])
            line = line[: alternatives.start()] + " " + tail
        durations = _DURATION.findall(line)
        # Already consumed a marked duration. Do not bind the numeric
        # title that follows it to the same clock a second time.
        replaced = re.compile(_CLOCK_CHOICE) if durations else _REPLACED_CLOCK
        line = _DURATION.sub(" ", line)
        matches = list(_CLOCK.finditer(line))
        if len(matches) >= 3 and line[: matches[-1].start()].endswith("-"):
            line = line[: matches[-1].start() - 1] + line[matches[-1].end() :]
            matches = list(_CLOCK.finditer(line))
            zones += 1
        invalid = [
            suffix
            for m in matches
            if (suffix := _UNSUPPORTED_CLOCK.match(line, m.end()))
        ]
        bad_separator = len(matches) == 2 and not re.fullmatch(
            r"\s*(?:부터|[-~–—])\s*", line[matches[0].end() : matches[1].start()]
        )
        if invalid or zones or bad_separator:
            if not (
                previous
                and not prior
                and line_index < len(lines) - 1
                and "\n" not in message
            ):
                if invalid or zones:
                    return (
                        None,
                        "초와 시간대 표기를 빼고 설정된 시간대의 시와 분을 알려 주세요.",
                    )
                return None, "시작 시간과 종료 시간을 하나씩 알려 주세요."
            # A corrected date can precede a replacement clock in a separate
            # reply. Never combine that date with an earlier rejected time.
            clocks = []
            duration = None
            durations = []
            if i:
                # A rejected clarification cannot contribute a title or
                # destination. Keep only its date, already resolved above.
                continue
            for suffix in reversed(invalid):
                line = line[: suffix.start()] + line[suffix.end() :]
            line = replaced.sub(" ", line)
            matches = []
        times = [match[0] for match in matches]
        if days or durations or times:
            interval = None
        if len(days) > 1 or len(times) > 2 or len(durations) > 1:
            return ambiguous("한 번에 일정 하나의 날짜와 시간을 알려 주세요.")
        if times:
            seconds = (0, 0)
            end_days = 0
            clocks = times
            if len(times) == 2:
                duration = None
        if durations:
            duration = durations[0]
        title_clock = replaced if previous and line_index < len(lines) - 1 else _CLOCK
        rest = title_clock.sub(" ", _DAY_WITH_PARTICLE.sub(" ", _CREATE.sub("", line)))
        # An explicit destination takes precedence over incidental title words.
        markers = list(re.finditer(r"캘린더(?:에|로)", rest))
        if len(markers) > 1:
            return ambiguous("캘린더를 하나만 골라 주세요.")
        if markers:
            marker = markers[0]
            prefix = rest[: marker.start()].rstrip()
            # The object particle delimits the entire destination, including
            # spaces. A suffix alone cannot identify an unknown calendar.
            # Clock tokens have already been removed. Only leading range
            # separators belong to the time, never punctuation inside an alias.
            start = re.match(r"\s*(?:(?:부터|까지|[~–—-])\s*)*", prefix).end()
            label = prefix[start:].strip()
            if label not in targets:
                boundary = re.search(r"(?<!\S)일정[을를](?:\s+|$)", label)
                if not boundary:
                    # Use the object particle next to the destination, not
                    # one inside the title (for example 가을 운동).
                    particles = [
                        m
                        for m in re.finditer(r"[을를](?:\s+|$)", label)
                        if _object_particle(label, m.start())
                    ]
                    boundary = particles[-1] if particles else None
                if not boundary:
                    boundary = re.search(r"(?<!\S)일정(?:\s+|$)", label)
                if boundary:
                    start += boundary.end()
                    label = prefix[start:].strip()
            if alias is not None:
                label = label.replace("\x01", alias)
            if label == "\x00":
                label = quoted.pop(prefix[:start].count("\x00"))[1:-1].strip()
            if label:
                if label in targets:
                    name = label
                    explicit_destination = True
                    unresolved_target = False
                else:
                    # A later clarification can supply a connected calendar.
                    unresolved_target = True
                rest = rest[:start] + " " + rest[marker.end() :]
        else:
            found = []
            # Bare names are choices only in standalone replies (handled
            # above). A word in an event title is not a destination.
            for target in targets:
                match = re.search(
                    r"(?<!\w)" + re.escape(target) + r"(?=(?:에|으?로)(?:\s|$))", rest
                )
                if match:
                    found.append((target, match))
            if len(found) > 1:
                return ambiguous("캘린더를 하나만 골라 주세요.")
            if found:
                name, match = found[0]
                unresolved_target = False
                rest = rest[: match.start()] + " " + rest[match.end() :]
        rest = re.sub(r"캘린더(?:에|로)?", " ", rest)
        has_event_noun = _EVENT_SUFFIX.search(rest)
        if has_event_noun:
            rest = rest[: has_event_noun.start()]
        rest = re.sub(
            r"부터|까지로?|[~–—]|(?:^|\s)(?:에|으?로|바꿔\s*줘|변경해\s*줘)(?=\s|$)",
            " ",
            rest,
        )
        rest = " ".join(rest.split()).strip(" -,.")
        if i and days and re.fullmatch(r"해\s*줘[.!?]?", rest):
            rest = ""
        if quoted:
            rest = _restore_titles(rest, quoted)
        if not i:
            if not has_event_noun and rest and _object_particle(rest, len(rest) - 1):
                rest = re.sub(r"[을를]$", "", rest)
            title = rest.strip(" ‘“’”\"'")
        elif rest and not title and previous and not prior and times:
            if context is not None and line_index == len(lines) - 1:
                context["title_reply"] = True
            title = rest.strip(" ‘“’”\"'")
        elif rest:
            if context is not None and previous and not prior and not team:
                context["keep_editor"] = True
            return (
                None,
                "일정 추가를 보류했어요. 새 일정의 제목과 시간을 함께 알려 주세요.",
            )
    if unresolved_target:
        return None, "연결된 캘린더 이름을 알려 주세요. " + ", ".join(targets)
    if (require_destination and not explicit_destination) or (
        not name and len(targets) != 1
    ):
        return None, "어느 캘린더에 추가할까요? " + ", ".join(targets)
    if not title:
        return None, "추가할 일정의 제목과 시간을 함께 알려 주세요."
    interval = interval or _interval(day, clocks, duration, zone, seconds, end_days)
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
    when = begin.strftime("%Y-%m-%d %H:%M:%S" if begin.second else "%Y-%m-%d %H:%M")
    finish = datetime.fromtimestamp(end, ZoneInfo(zone))
    until = finish.strftime(
        "%H:%M" if begin.date() == finish.date() else "%Y-%m-%d %H:%M"
    )
    if finish.second:
        until += finish.strftime(":%S")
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


_TIME_PREFIX = re.compile(r"^(?:시간|일시|날짜)(?:은|는|:|：)\s*")
_EVENT_SUFFIX = re.compile(r"(?<!\S)일정(?:을|를|으로|로|에)?\s*$")


def _time_followup(text, targets):
    # Treat destination and time as clarifications only when no title remains.
    if not _CREATE.search(text) or "\n" in text:
        return False
    line, _, _ = _calendar_literals(_TIME_PREFIX.sub("", text), targets)
    if not _CLOCK.search(line):
        return False
    line, destinations = re.subn(r"[\x00\x01]\s*캘린더(?:에|로)", " ", line)
    rest = _CLOCK.sub(
        " ", _DURATION.sub(" ", _DAY_WITH_PARTICLE.sub(" ", _CREATE.sub("", line)))
    )
    for target in targets:
        rest = re.sub(
            r"(?<!\S)" + re.escape(target) + r"(?:에|으?로)(?=\s|$)", " ", rest
        )
    return bool(
        (destinations or _EVENT_SUFFIX.search(rest))
        and re.fullmatch(
            r"(?:\s|부터|까지|[-~–—])*(?:에|으?로)?\s*", _EVENT_SUFFIX.sub("", rest)
        )
    )


def _event_intent(text):
    return bool(_CREATE.search(text) and re.search(r"일정|캘린더|회의|미팅|약속", text))


def _workflow_clause(text):
    if _RENAME.fullmatch(text):
        return ""
    # Calendar creation is a separate instruction. A title can itself look
    # like a step edit, with or without an explicit 일정 noun. Retain only
    # independent leading research commands joined to the event request.
    if not _event_intent(text):
        return text
    prefix = re.match(
        r"^(.*?(?:확인|조회|찾아보|검색|정리|알아보|추천|검토|요약|추가|삭제|제외)(?:하고|고)\s+)",
        text,
    )
    return prefix[1] if prefix else ""


def _events(query, targets, zone, team, previous, message, limit, context):
    limit_reply = (
        f"일정은 최대 {limit}개까지 제안할 수 있어요. 요청을 나눠 주세요."
        if limit
        else "이 계정에서는 일정을 제안할 수 없어요. 조회할 내용만 알려 주세요."
    )
    prior = previous.get("writes") if previous else None
    # Preserve string offsets so an event separator inside a literal never
    # splits it, even when drafting several events in one message.
    literals = _literal_pattern(targets)
    instruction = literals.sub(lambda match: "\x00" * len(match[0]), message)
    intent = _event_intent(message)
    if (
        previous
        and (
            previous.get("pending_event")
            or (
                not prior
                and not previous.get("write")
                and not previous.get("calendar_cleared")
                and any(_event_intent(line) for line in previous["query"].splitlines())
            )
        )
        and _time_followup(message, targets)
    ):
        intent = False
    editing_steps = _STEP_EDIT.search(_workflow_clause(instruction))
    single = _prior_event(previous, targets, zone)
    old_write = previous.get("write") if previous else None
    if (
        not single
        and isinstance(old_write, dict)
        and isinstance(old_write.get("name"), str)
        and _prior_event(previous, [old_write["name"]], zone)
    ):
        # A retired target cannot silently fall back to a new default.
        if not team and limit:
            selection = message.strip()
            if selection not in targets:
                selection = re.sub(r"\s*캘린더(?:에|로)$", "", selection).strip()
            if selection in targets:
                context["retargeted"] = True
                return [
                    dict(old_write, name=selection)
                ], "캘린더를 변경했어요. 일정을 확인해 주세요."
            if intent and re.search(r"캘린더(?:에|로)", message):
                replacement, reply = _calendar(
                    message,
                    targets,
                    zone,
                    team,
                    None,
                    message,
                    require_destination=True,
                )
                if replacement:
                    context["retargeted"] = True
                    return [replacement], reply
        context["keep_editor"] = True
        return (
            [],
            "기존 캘린더를 사용할 수 없어요. 연결된 캘린더 이름만 입력하거나 일정을 삭제해 주세요.",
        )
    pending = previous.get("pending_event") if previous else None
    if pending and not intent and not team:
        # Pending context contains only calendar inputs, in the same order
        # as the transcript. Step edits and declined changes stay in chat.
        transcript = iter(previous["query"].splitlines())
        if not life_ai._plain_text(pending, 4096, multiline=True) or not all(
            line in transcript for line in pending.splitlines()
        ):
            raise ValueError("Invalid pending event")
        retained = prior if prior is not None else ([single] if single else [])
        if not isinstance(retained, list) or not all(
            _prior_event({"write": w}, targets, zone) for w in retained
        ):
            return [], "일정의 대상과 시간을 확인한 뒤 다시 입력해 주세요."
        if editing_steps and not _CLOCK.search(instruction):
            context["pending_event"] = pending
            return (
                retained,
                "단계를 수정했어요. 추가할 일정의 나머지 정보를 알려 주세요.",
            )
        if _REMOVE.fullmatch(message.replace(" ", "")):
            if not retained:
                context["calendar_cleared"] = True
            return retained, "추가 중이던 일정만 취소했어요."
        if _stops_calendar(instruction):
            context["pending_event"] = pending
            return (
                retained,
                "추가 중인 일정을 취소하려면 ‘일정 취소’라고 입력해 주세요.",
            )
        if len(retained) >= limit:
            context["pending_event"] = pending
            context["keep_editor"] = True
            return retained, limit_reply
        source = pending + "\n" + message
        write, reply = _calendar(
            source,
            targets,
            zone,
            team,
            {"query": pending, "pending_date": previous.get("pending_date")},
            message,
            context,
        )
        if not write:
            context["pending_event"] = source
            return retained, reply
        if write in retained:
            return retained, "이미 초안에 있는 일정이에요. 각 일정을 확인해 주세요."
        return [*retained, write], reply
    if single and limit and _RENAME.fullmatch(message):
        changed, reply = _calendar(message, targets, zone, team, previous, message)
        return [changed or single], reply
    if single and limit and editing_steps:
        return [
            single
        ], "기존 일정은 유지했어요. 일정 변경은 단계와 따로 요청해 주세요."
    if single and limit and intent and "말고" in instruction and _stops_calendar(instruction):
        # An unresolved replacement in an append must never turn the next
        # bare time into an edit of the already reviewed event.
        context["pending_event"] = message
        return [single], "기존 일정은 유지했어요. 추가할 일정의 제목과 날짜, 시간을 한 번에 알려 주세요."
    if (
        single
        and limit
        and (_stops_calendar(instruction) or (_CREATE.search(message) and not intent))
    ):
        return [
            single
        ], "기존 일정은 유지했어요. 새 일정의 날짜와 시각, 제목을 확인해 주세요."
    if prior is None and single and intent and not editing_steps:
        prior = [single]
    if prior is not None:
        if not isinstance(prior, list) or not prior:
            return [], "일정의 대상과 시간을 확인한 뒤 다시 입력해 주세요."
        if len(prior) > limit:
            return [], limit_reply
        valid = [w for w in prior if _prior_event({"write": w}, targets, zone)]
        if len(valid) != len(prior):
            return (
                valid,
                "일부 일정을 사용할 수 없어요. 대상과 시간을 다시 확인해 주세요.",
            )
        if _stops_calendar(instruction) and not editing_steps:
            # A named event or an unqualified removal must never drop a batch.
            return (
                prior,
                "기존 일정은 유지했어요. 아래에서 각 일정을 직접 수정할 수 있어요.",
            )
        if not _CREATE.search(message) or editing_steps:
            return (
                prior,
                "일정은 그대로 두었어요. 아래에서 각 일정을 직접 수정할 수 있어요.",
            )

    parts = []
    start = 0
    # A comma or conjunction between date options belongs to one request.
    # Preserve offsets so the original alternatives reach the clarification.
    boundaries = _DATE_SET.sub(
        lambda match: _DAY.match(match[0])[0].ljust(len(match[0]), "\x00"),
        instruction,
    )
    for separator in _SEPARATOR.finditer(boundaries):
        if separator.start() > start:
            parts.append(message[start : separator.start()])
        start = separator.end()
    if start < len(message):
        parts.append(message[start:])
    if not intent or len(parts) < 2:
        # A new request must not replay a previous batch as a single event.
        # A cleared editor and an incomplete request both send write=null.
        # Only replay an incomplete request when asking for missing details.
        if previous and previous.get("write") is None and not prior and not intent:
            old = previous["query"]
            # Older clients omit the explicit cleared state. Replay the last
            # correction as a follow-up, not as a new multiline request.
            before, _, last = old.rpartition("\n")
            if (
                previous.get("calendar_cleared")
                or _calendar(
                    old,
                    targets,
                    zone,
                    team,
                    {"query": before} if before else None,
                    last,
                )[0]
            ):
                return (
                    [],
                    "선택한 일정이 없어요. 새 일정의 제목과 시간을 함께 알려 주세요.",
                )
        source = message if prior or intent else query
        write, reply = _calendar(
            source, targets, zone, team, previous, message, context
        )
        if (
            not write
            and intent
            and limit
            and not team
            and not _stops_calendar(instruction)
            and (prior or (previous and previous.get("calendar_cleared")))
        ):
            context["pending_event"] = message
            # A new append can need clarification while the reviewed
            # events stay intact. Keep its question as the next edit target.
            if prior and len(prior) < limit and not previous.get("pending_event"):
                context.pop("keep_editor", None)
        if not write and single and limit:
            return [single], reply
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
        return [write] if write else (prior or []), reply

    # An introductory search clause can precede a list of complete events.
    if not (_CLOCK.search(parts[0]) or _DAY.search(parts[0])) and re.search(
        r"확인|조회|검색|정리|추천", parts[0]
    ):
        parts.pop(0)
    writes = list(prior or [])
    if len(writes) + len(parts) > limit:
        return prior or [], limit_reply
    day = None
    for number, part in enumerate(parts, 1):
        if match := _DAY.search(literals.sub(" ", part)):
            day = match[0]
        elif day:
            part = day + " " + part
        label = _CREATE.sub("", part).strip()
        line = label + (" 추가" if _EVENT_SUFFIX.search(label) else " 일정 추가")
        write, reply = _calendar(line, targets, zone, team, None, line)
        if not write or write in writes:
            detail = reply if not write else "같은 일정이 두 번 들어 있어요."
            return (
                prior or [],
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

    available = goals.available_steps(app, team)
    policy = limits.get(app.config)
    targets = _targets(app, team)
    command = message.strip().replace(" ", "")
    batch = previous.get("writes") if previous else None
    cleared = bool(
        previous
        and (batch or previous.get("write") or previous.get("pending_event"))
        and (not previous.get("pending_event") or re.search("모두|전부|전체", command))
        and _REMOVE.fullmatch(command)
        and (
            not batch
            or (isinstance(batch, list) and len(batch) == 1)
            or (
                re.search("모두|전부|전체", command)
                and not re.search("예약|약속|회의|미팅", command)
            )
        )
    )
    context = {}
    if (
        previous
        and previous.get("pending_date") is not None
        and not (
            isinstance(previous["pending_date"], str)
            and re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", previous["pending_date"])
        )
    ):
        raise ValueError("Invalid date")
    if (
        not cleared
        and previous
        and previous.get("pending_date")
        and (
            not _event_intent(message.strip())
            or _time_followup(message.strip(), targets)
        )
    ):
        context["pending_date"] = previous["pending_date"]
    event_limit = min(policy["events"], policy["budget"] - 1)
    edited_count = (
        len(batch)
        if isinstance(batch, list)
        else int(bool(previous and previous.get("write")))
    )
    if cleared:
        writes, reply = [], "일정 추가를 초안에서 뺐어요."
    elif not team and edited_count > event_limit:
        context["keep_editor"] = True
        writes, reply = (
            [],
            (
                f"현재 일정 한도는 {event_limit}개예요. 편집 중인 일정은 그대로 두었어요. "
                "일정 수를 줄인 뒤 다시 요청하세요."
            ),
        )
    else:
        writes, reply = _events(
            query,
            targets,
            app.config.get("zone") or app.zone,
            team,
            previous,
            message.strip(),
            event_limit,
            context,
        )
    if context.get("keep_editor") and previous:
        query = previous["query"]
        for key in ("pending_event", "pending_date"):
            context.pop(key, None)
            if previous.get(key):
                context[key] = previous[key]
    if writes and not context.get("pending_event"):
        context.pop("pending_date", None)
    config = app.model_config(team)
    step_limit = min(len(goals._FIELDS), policy["budget"] - len(writes))
    steps = (
        goals._model_steps(config, "plan", query, step_limit)
        if config.get("ai") and not context.get("keep_editor")
        else None
    )
    literals = _literal_pattern(targets)

    def workflow_text(text):
        return "\n".join(
            _workflow_clause(line) for line in literals.sub(" ", text).splitlines()
        )

    instruction = workflow_text(query)
    if not steps:
        steps = ["reason"]
        if re.search(r"정리|종합|검토|요약|기억", instruction):
            steps.append("consolidate")
        if re.search(r"추천|제안|계획|우선순위|다음 할 일", instruction):
            steps.append("recommend")
    edit = "" if context.pop("title_reply", False) else workflow_text(message)
    requested = _revise_steps(previous, edit, steps)
    selected = [step for step in requested if step in available]
    if len(selected) > step_limit and not context.get("keep_editor"):
        if previous:
            context = {"keep_editor": True}
            for key in ("pending_date", "pending_event"):
                if previous.get(key):
                    context[key] = previous[key]
            query = previous["query"]
            if writes != (batch or [previous.get("write")]):
                writes = []
            selected = [
                step
                for step in _revise_steps(previous, "", ["reason"])
                if step in available
            ]
            step_limit = policy["budget"] - len(writes)
            reply = "일정과 실행 단계를 합한 한도를 초과해 변경하지 않았어요. 일정이나 단계를 줄여 주세요."
        else:
            reply = (
                (reply or "")
                + " 실행 한도에 맞춰 일부 단계를 제외했어요. 실행 순서를 확인해 주세요."
            ).strip()
    elif len(selected) != len(requested):
        reply = (
            (reply or "") + " 권한이 없는 단계는 제외했어요. 실행 순서를 확인해 주세요."
        ).strip()
    return {
        "query": query,
        "available_steps": available,
        **context,
        "steps": selected[:step_limit],
        "targets": targets,
        "target_groups": target_groups(app, targets),
        **({"calendar_cleared": True} if cleared else {}),
        "write": writes[0] if len(writes) == 1 else None,
        **({"writes": writes} if len(writes) > 1 else {}),
        "reply": reply
        or "요청에 맞춰 조회 단계를 정했어요. 실행 전에 단계를 바꿀 수 있어요.",
    }
