"""Typed personal records and approval-backed daily plans."""

import re
from calendar import monthrange
from collections import Counter, defaultdict
from datetime import date, datetime, time, timedelta
from decimal import Decimal
from math import isfinite
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

from health_import import measurement_time, preview_records
from life import digest, identifier


def _text(value):
    if (
        not isinstance(value, str)
        or not value.strip()
        or len(value) > 512
        or not value.strip().isprintable()
    ):
        raise ValueError("Expected text of up to 512 characters")
    return value.strip()


def _date(value):
    if not isinstance(value, str) or not re.fullmatch(
        r"[0-9]{4}-[0-9]{2}-[0-9]{2}", value
    ):
        raise ValueError("Expected a date in YYYY-MM-DD format")
    return date.fromisoformat(value).isoformat()


def _zone(value):
    zone = _text(value)
    try:
        return ZoneInfo(zone).key
    except ZoneInfoNotFoundError:
        raise ValueError("Unknown time zone") from None


def _number(value):
    if (
        type(value) not in (float, int)
        or not -1e15 <= value <= 1e15
        or not isfinite(value)
    ):
        raise ValueError("Expected a finite measurement between -1e15 and 1e15")
    return value


def _minutes(value):
    if type(value) is not int or not 1 <= value <= 1440:
        raise ValueError("Expected a duration of 1 to 1440 minutes")
    return value


def _amount(value):
    if type(value) not in (str, int, float):
        raise ValueError("Expected a nonnegative amount with up to six decimal places")
    amount = format(Decimal(str(value)), "f") if type(value) is float else str(value)
    if not re.fullmatch(r"[0-9]{1,12}(?:\.[0-9]{1,6})?", amount):
        raise ValueError("Expected a nonnegative amount with up to six decimal places")
    return amount


def _currency(value):
    if not isinstance(value, str) or not re.fullmatch(r"[A-Z]{3}", value):
        raise ValueError("Expected a three-letter uppercase currency code")
    return value


def _cadence(value):
    if value not in ("weekly", "monthly", "yearly"):
        raise ValueError("Choose a weekly, monthly, or yearly cadence")
    return value


def _fields(required, **optional):
    return required, optional


RECORD_FIELDS = {
    "habit": _fields({"name": _text}),
    "habit_log": _fields({"habit_id": identifier, "date": _date}),
    "health": _fields(
        {"date": _date, "metric": _text, "value": _number, "unit": _text},
        measured_at=measurement_time,
    ),
    "exercise": _fields({"date": _date, "activity": _text, "minutes": _minutes}),
    "expense": _fields(
        {"date": _date, "name": _text, "amount": _amount, "currency": _currency}
    ),
    "subscription": _fields(
        {
            "name": _text,
            "amount": _amount,
            "currency": _currency,
            "cadence": _cadence,
            "next_date": _date,
        }
    ),
    "trip": _fields(
        {"location": _text, "zone": _zone, "start_date": _date, "end_date": _date}
    ),
    "contact": _fields(
        {"name": _text, "relationship": _text}, email=_text, phone=_text, birthday=_date
    ),
    "goal": _fields({"name": _text, "action": _text}, target_date=_date),
}


def _kind(value):
    if not isinstance(value, str) or value not in RECORD_FIELDS:
        raise ValueError("Unknown personal record kind")
    return value


def _record(raw):
    if not isinstance(raw, dict) or not {"kind", "id"} <= raw.keys():
        raise ValueError("Record kind and ID are required")
    kind = _kind(raw.get("kind"))
    key = identifier(raw.get("id"))
    required, optional = RECORD_FIELDS[kind]
    fields = raw.keys() - {"kind", "id"}
    if required.keys() - fields or fields - required.keys() - optional.keys():
        raise ValueError("Record fields don't match its kind")
    record = {"kind": kind, "id": key}
    for name, parse in (required | optional).items():
        if name in raw:
            record[name] = parse(raw[name])
    if "measured_at" in record and record["date"] != record["measured_at"][:10]:
        raise ValueError("Measurement date does not match time")
    return record


def _save(records, item):
    kind, key = item["kind"], item["id"]
    entries = records.setdefault(kind, {})
    if kind == "habit_log" and item["habit_id"] not in records.get("habit", {}):
        raise ValueError("Habit not found")
    if kind == "trip":
        start, end = item["start_date"], item["end_date"]
        if end < start:
            raise ValueError("Trip ends before it starts")
        if any(
            trip["start_date"] <= end and start <= trip["end_date"]
            for other, trip in entries.items()
            if other != key
        ):
            raise ValueError("Trip overlaps another saved trip")
    # A browser can return 60.0 as 60. Keep unchanged measurements
    # byte-stable for outstanding previews on other devices.
    if kind == "health" and entries.get(key) == item:
        return entries[key]
    entries[key] = item
    return item


def _delete(records, plans, kind, key):
    if kind == "habit" and any(
        item["habit_id"] == key for item in records.get("habit_log", {}).values()
    ):
        raise ValueError("Remove the habit's logs first")
    if kind == "goal" and any(plan["goal_id"] == key for plan in plans.values()):
        raise ValueError("Goal is linked to a Life proposal")
    return {"deleted": records.get(kind, {}).pop(key, None) is not None}


def _subscription_day(item, day):
    anchor = date.fromisoformat(item["next_date"])
    if anchor >= day:
        return anchor
    if item["cadence"] == "weekly":
        weeks = ((day - anchor).days + 6) // 7
        return anchor + timedelta(weeks=weeks)

    stride = 12 if item["cadence"] == "yearly" else 1
    months = (day.year - anchor.year) * 12 + day.month - anchor.month
    periods = months // stride
    while True:
        year, month0 = divmod(
            anchor.year * 12 + anchor.month - 1 + periods * stride, 12
        )
        month = month0 + 1
        renewal = date(year, month, min(anchor.day, monthrange(year, month)[1]))
        if renewal >= day:
            return renewal
        periods += 1


def _trip_on(records, day):
    return next(
        (
            item
            for item in records.get("trip", {}).values()
            if item["start_date"] <= day <= item["end_date"]
        ),
        None,
    )


def _habits(habits, logs, day):
    dates_by_habit = defaultdict(set)
    for log in logs:
        logged = date.fromisoformat(log["date"])
        if logged <= day:
            dates_by_habit[log["habit_id"]].add(logged)
    result = []
    for habit in habits:
        dates = dates_by_habit[habit["id"]]
        recent = [logged for logged in dates if (day - logged).days < 28]
        weekdays = Counter(logged.weekday() for logged in recent)
        streak = 0
        ordinal = day.toordinal()
        while ordinal and date.fromordinal(ordinal) in dates:
            streak += 1
            ordinal -= 1
        result.append(
            dict(
                habit,
                completed_today=day in dates,
                streak=streak,
                completed_last_7_days=sum((day - logged).days < 7 for logged in recent),
                weekday_counts=[weekdays[index] for index in range(7)],
            )
        )
    return result


def _summary(records, plans, day, home_zone):
    day_text = day.isoformat()

    def entries(kind):
        return sorted(records.get(kind, {}).values(), key=lambda item: item["id"])

    health = {}

    def measured(item):
        stamp = item.get("measured_at")
        if not stamp:
            return (item["date"],)
        # datetime truncates to microseconds. Compare the offset-aware
        # second and the full fractional part without floating-point loss.
        second = datetime.fromisoformat(stamp).replace(microsecond=0)
        fraction = re.search(r"\.\d+", stamp)
        return item["date"], second, Decimal(fraction[0]) if fraction else Decimal(0)

    for item in sorted(entries("health"), key=measured):
        if item["date"] <= day_text:
            health[(item["metric"], item["unit"])] = item
    exercise = [
        item
        for item in entries("exercise")
        if 0 <= (day - date.fromisoformat(item["date"])).days < 7
    ]
    spending = defaultdict(Decimal)
    for item in entries("expense"):
        if item["date"][:7] == day_text[:7] and item["date"] <= day_text:
            spending[item["currency"]] += Decimal(item["amount"])
    subscriptions = []
    for item in entries("subscription"):
        try:
            renewal = _subscription_day(item, day)
        except (OverflowError, ValueError):
            continue  # The next billing date is outside the calendar.
        if (renewal - day).days < 30:
            subscriptions.append(dict(item, renewal_date=renewal.isoformat()))
    trip = _trip_on(records, day_text)
    return {
        "date": day_text,
        "habits": _habits(entries("habit"), entries("habit_log"), day),
        "health": [health[key] for key in sorted(health)],
        "exercise": {
            "sessions": exercise,
            "minutes": sum(item["minutes"] for item in exercise),
        },
        "spending": {
            key: format(value, "f") for key, value in sorted(spending.items())
        },
        "subscriptions": sorted(subscriptions, key=lambda item: item["renewal_date"]),
        "travel": trip,
        "zone": trip["zone"] if trip else home_zone,
        "contacts": entries("contact"),
        "goals": entries("goal"),
        "plans": sorted(
            (plan for plan in plans.values() if plan["date"] == day_text),
            key=lambda plan: (plan["time"], plan["id"]),
        ),
    }


def _plan_request(body):
    goal_id = identifier(body.get("goal_id"))
    day = _date(body.get("date"))
    clock = body.get("time")
    if not isinstance(clock, str) or not re.fullmatch(r"[0-9]{2}:[0-9]{2}", clock):
        raise ValueError("Expected time in HH:MM format")
    time.fromisoformat(clock)
    minutes = _minutes(body.get("minutes", 30))
    request = {"goal_id": goal_id, "date": day, "time": clock, "minutes": minutes}
    operation = identifier(body.get("operation", digest(["personal-plan", request])))
    return operation, request


def _plan(app, state, records, plans, operation, request):
    operation = state.get("personal_plan_aliases", {}).get(operation, operation)
    if operation in plans:
        saved = plans[operation]
        if any(saved[key] != value for key, value in request.items()):
            raise ValueError("Plan operation already used")
        pending = app._host(state, "pending")
        return {**saved, "pending": pending.get(operation) == saved["change"]}
    goal = records.get("goal", {}).get(request["goal_id"])
    if goal is None:
        raise ValueError("Goal not found")
    trip = _trip_on(records, request["date"])
    zone = ZoneInfo(trip["zone"] if trip else app.zone)
    local = datetime.fromisoformat(f"{request['date']}T{request['time']}")
    candidates = set()
    try:
        for fold in (0, 1):
            stamp = int(local.replace(tzinfo=zone, fold=fold).timestamp())
            if datetime.fromtimestamp(stamp, zone).replace(tzinfo=None) == local:
                candidates.add(stamp)
    except (OverflowError, ValueError):
        raise ValueError("Time is outside the supported calendar") from None
    if len(candidates) != 1:
        raise ValueError("Choose a time outside the clock change")
    start = candidates.pop()
    end = start + request["minutes"] * 60
    change = {
        "Create": {
            "title": goal["action"],
            "start": start,
            "end": end,
            "repeat": "Once",
            "zone": zone.key,
        }
    }
    pending = app._host(state, "pending")
    for key, proposal in pending.items():
        if (
            proposal == change
            and key in plans
            and all(plans[key][k] == v for k, v in request.items())
        ):
            state.setdefault("personal_plan_aliases", {})[operation] = key
            return {**plans[key], "pending": True}
    app._host(state, "propose", id=operation, change=change)
    plan = dict(
        request,
        id=operation,
        change=change,
        location=trip["location"] if trip else None,
        zone=zone.key,
    )
    plans[operation] = plan
    return {**plan, "pending": True}


def _record_response(rows, deleted):
    generations = {
        f"{row['kind']}:{row['id']}": generation
        for row in rows
        if (generation := deleted.get(digest([row["kind"], row["id"]])))
    }
    return {
        "items": rows,
        **({"generations": generations} if generations else {}),
    }


def _health_batch(state, records, items, legacy_ids, body):
    deleted = state.get("deleted_personal_ids", {})
    keys = {(row["kind"], row["id"]) for row in items}
    if type(body.get("keep_separate", False)) is not bool:
        raise ValueError("Expected a boolean import choice")
    prior = [records.get(row["kind"], {}).get(row["id"]) for row in items]
    # Older imports discarded the source URI. Only offer to link an
    # exact, unambiguous match, never infer identity from a value alone.
    health = records.get("health", {})
    matches = {}
    for row, old in zip(items, prior, strict=True):
        legacy = legacy_ids.get(row["id"])
        if not legacy or legacy not in health:
            continue
        candidate = dict(row, id=legacy)
        # Early FHIR imports retained only the date. Never ignore a stored
        # timestamp or link without presenting the source choice.
        if "measured_at" not in health[legacy]:
            candidate.pop("measured_at", None)
        if (
            old is None
            and ("health", legacy) not in keys
            and health[legacy] == candidate
        ):
            matches[row["id"]] = legacy
    counts = Counter(matches.values())
    matches = {key: old for key, old in matches.items() if counts[old] == 1}
    bindings = [
        [
            # JSON clients may round-trip an integral 60.0 as 60.
            dict(row, value=int(row["value"]))
            if isinstance(row.get("value"), float) and row["value"].is_integer()
            else row,
            old,
            deleted.get(digest([row["kind"], row["id"]]), 0),
        ]
        for row, old in zip(items, prior, strict=True)
    ]
    if matches:
        bindings.append(
            [
                [
                    key,
                    legacy,
                    health[legacy],
                    deleted.get(digest(["health", legacy]), 0),
                ]
                for key, legacy in sorted(matches.items())
            ]
        )
    version = digest(bindings)
    if body["op"] == "preview_health":
        return {
            "items": [
                dict(row, legacy_id=matches[row["id"]]) if row["id"] in matches else row
                for row in items
            ],
            "version": version,
            "existing": [
                old is not None or row["id"] in matches
                for row, old in zip(items, prior, strict=True)
            ],
        }
    separate = body.get("keep_separate", False)
    receipts = state.get("health_link_receipts", {})

    def receipt():
        generations = state.get("deleted_personal_ids", {})
        sources = [
            [
                key,
                legacy,
                health.get(legacy),
                generations.get(digest(["health", legacy]), 0),
                generations.get(digest(["health", key]), 0),
            ]
            for key, legacy in sorted(legacy_ids.items())
        ]
        return digest([body["version"], separate, sources])

    # A restored row can be byte-for-byte identical to a previous one.
    # Keep one confirmed batch receipt per record, scoped to its generation.
    markers = [digest([row["kind"], row["id"]]) for row in items]
    confirmations = state.get("health_import_receipts", {})

    def confirmation():
        return digest(
            [receipt(), [(marker, deleted.get(marker, 0)) for marker in markers]]
        )

    if "version" in body and body["version"] != version:
        if prior == items and (
            confirmation() in {confirmations.get(marker) for marker in markers}
            or (
                # Earlier clients could lose the response to an initial
                # insert before the server stored confirmation receipts.
                # Acknowledge only that exact all-new preview without writing.
                not legacy_ids
                and not matches
                and not separate
                and all(
                    marker not in confirmations and not deleted.get(marker)
                    for marker in markers
                )
                and body["version"]
                == digest([[row, None, 0] for row, _, _ in bindings])
            )
            or (
                legacy_ids
                and not any(marker in confirmations for marker in markers)
                and {receipts.get(k) for k in legacy_ids} == {receipt()}
            )
        ):
            return _record_response(items, deleted)
        raise FileExistsError("Preview outdated")
    if legacy_ids != matches:
        raise FileExistsError("Preview outdated")
    if not separate:
        for legacy in matches.values():
            del health[legacy]
            marker = digest(["health", legacy])
            state.setdefault("deleted_personal_ids", {})[marker] = (
                deleted.get(marker, 0) + 1
            )
            state.get("personal_delete_receipts", {}).pop(marker, None)
    if "version" in body:
        # Each changed row witnesses the whole batch. A no-op overlap must
        # not evict a previous receipt. A no-op's own preview remains valid.
        changed = [
            marker
            for marker, old, new in zip(markers, prior, items, strict=True)
            if old != new
        ]
        if changed:
            for marker, old, new in zip(markers, prior, items, strict=True):
                if old is not None and old != new:
                    deleted = state.setdefault("deleted_personal_ids", {})
                    deleted[marker] = deleted.get(marker, 0) + 1
                    state.get("personal_save_receipts", {}).pop(marker, None)
                    state.get("personal_delete_receipts", {}).pop(marker, None)
            state.setdefault("health_import_receipts", {}).update(
                dict.fromkeys(changed, confirmation())
            )
    else:
        for old, new in zip(prior, items, strict=True):
            if old is None and digest([new["kind"], new["id"]]) in deleted:
                raise FileExistsError("Preview required to restore a measurement")
            if old and old != new:
                raise FileExistsError("Preview required before replacing a measurement")
    return _record_response([_save(records, item) for item in items], deleted)


def dispatch(app, team, body):
    if team is not None:
        raise PermissionError("Personal scope required")
    op = body.get("op") if isinstance(body, dict) else None
    if op not in (
        "list",
        "save",
        "delete",
        "preview_health",
        "import_health",
        "summary",
        "plan",
    ):
        raise ValueError("Unknown personal insights operation")
    app.require("read", "local")
    if op == "summary":
        app.require("analyze")
        day = (
            date.fromisoformat(_date(body["date"]))
            if "date" in body
            else datetime.now(ZoneInfo(app.zone)).date()
        )
    elif op == "save":
        item = _record(body.get("record"))
    elif op in ("list", "delete"):
        kind = _kind(body.get("kind")) if op == "delete" or "kind" in body else None
        key = identifier(body.get("id")) if op == "delete" else None
    elif op in ("preview_health", "import_health"):
        legacy_ids = {}
        raw = (
            preview_records(body.get("text"), legacy_ids=legacy_ids)
            if op == "preview_health" and "records" not in body
            else body.get("records")
        )
        if not isinstance(raw, list) or not 1 <= len(raw) <= 500:
            raise ValueError("Import 1 to 500 health or exercise records")
        if op == "import_health":
            raw = [dict(row) if isinstance(row, dict) else row for row in raw]
            for row in raw:
                if isinstance(row, dict) and "legacy_id" in row:
                    if row.get("kind") != "health" or "version" not in body:
                        raise ValueError("Expected a reviewed measurement")
                    legacy_ids[identifier(row.get("id"))] = identifier(
                        row.pop("legacy_id")
                    )
        items = [_record(item) for item in raw]
        keys = {(item["kind"], item["id"]) for item in items}
        if len(keys) != len(items) or any(
            kind not in {"health", "exercise"} for kind, _ in keys
        ):
            raise ValueError("Import requires distinct health or exercise records")
    elif op == "plan":
        operation, request = _plan_request(body)

    with app.edit("personal_insights_" + op) as state:
        if op in ("summary", "list", "preview_health"):
            records = state.get("personal_records", {})
            plans = state.get("personal_plans", {})
        else:
            records = state.setdefault("personal_records", {})
            plans = state.setdefault("personal_plans", {})
        deleted = state.get("deleted_personal_ids", {})
        if op == "list":
            rows = [
                item
                for name in sorted(records)
                if kind is None or name == kind
                for _, item in sorted(records[name].items())
            ]
            return _record_response(rows, deleted)
        if op in ("save", "delete"):
            expected_generation = body.get("generation", 0)
            if type(expected_generation) is not int or expected_generation < 0:
                raise ValueError("Invalid record generation")
        if op == "save":
            current = records.get(item["kind"], {}).get(item["id"])
            marker = digest([item["kind"], item["id"]])
            generation = deleted.get(marker, 0)
            receipt = digest(
                [expected_generation, "expected" in body, body.get("expected"), item]
            )

            def response(record, version):
                if body.get("include_generation") is True:
                    return {"record": record, "generation": version}
                return record

            if current is None and generation:
                raise FileExistsError("Record deleted. Choose a new ID")
            if generation != expected_generation:
                if (
                    current == item
                    and generation == expected_generation + 1
                    and state.get("personal_save_receipts", {}).get(marker) == receipt
                ):
                    return response(current, generation)
                raise FileExistsError("Record changed. Refresh before editing")
            if "expected" in body and current != body["expected"] and current != item:
                raise FileExistsError("Record changed")
            saved = _save(records, item)
            if current is not None and current != saved:
                # Keep the persisted generation key compatible with older
                # snapshots. Every edit must also invalidate stale A→B→A saves.
                state.setdefault("deleted_personal_ids", {})[marker] = generation + 1
                state.setdefault("personal_save_receipts", {})[marker] = receipt
                state.get("personal_delete_receipts", {}).pop(marker, None)
            return response(saved, state.get("deleted_personal_ids", {}).get(marker, 0))
        if op == "delete":
            current = records.get(kind, {}).get(key)
            marker = digest([kind, key])
            receipts = state.get("personal_delete_receipts", {})
            generation = deleted.get(marker, 0)
            if (
                "expected" not in body
                and current is not None
                and generation != expected_generation
            ):
                raise FileExistsError("Record restored. Refresh before deleting")
            if "expected" in body:
                if expected_generation != generation:
                    if (
                        expected_generation == generation - 1
                        and receipts.get(marker) == digest(body["expected"])
                        and (current is None or current == body["expected"])
                    ):
                        return {
                            "deleted": True,
                            **({"restored": True} if current else {}),
                        }
                    raise FileExistsError("Record restored. Refresh before deleting")
                if current != body["expected"]:
                    raise FileExistsError("Record changed")
            result = _delete(records, plans, kind, key)
            if result["deleted"]:
                state.setdefault("deleted_personal_ids", {})[marker] = (
                    deleted.get(marker, 0) + 1
                )
                state.get("personal_save_receipts", {}).pop(marker, None)
                # Keep only the last confirmed deletion, without retaining its contents.
                if "expected" in body:
                    state.setdefault("personal_delete_receipts", {})[marker] = digest(
                        body["expected"]
                    )
                else:
                    receipts.pop(marker, None)
            return result
        if op in ("preview_health", "import_health"):
            return _health_batch(state, records, items, legacy_ids, body)
        if op == "summary":
            return _summary(records, plans, day, app.zone)
        return _plan(app, state, records, plans, operation, request)
