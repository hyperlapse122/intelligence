"""Convert personal export files to records for the existing batch validator."""

import csv
import io
import json
import re
from datetime import datetime

from life import digest


def _csv_records(text):
    reader = csv.DictReader(io.StringIO(text, newline=""), strict=True)
    headers = reader.fieldnames or []
    allowed = {"kind", "id", "date", "metric", "value", "unit", "activity", "minutes"}
    if len(set(headers)) != len(headers) or set(headers) - allowed:
        raise ValueError("Check CSV columns")
    for row in reader:
        if None in row or None in row.values():
            raise ValueError("Check CSV row length")
        record = {k: v.strip() for k, v in row.items() if v.strip()}
        record.setdefault("kind", "exercise" if "activity" in record else "health")
        if "value" in record:
            record["value"] = float(record["value"])
        if "minutes" in record:
            record["minutes"] = int(record["minutes"])
        if "id" not in record:
            record["id"] = digest(["csv", record])
        yield record


def measurement_time(when):
    if not isinstance(when, str) or (
        not re.fullmatch(
            r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-](?:(?:0\d|1[0-3]):[0-5]\d|14:00))",
            when,
        )
        or datetime.fromisoformat(when).tzinfo is None
    ):
        raise ValueError("Include a time zone with the observation time")
    return when


def _observation(resource, *, full_url=None):
    if not isinstance(resource, dict) or resource.get("resourceType") != "Observation":
        raise ValueError("Expected a FHIR Observation")
    code = resource.get("code")
    quantity = resource.get("valueQuantity")
    when = resource.get("effectiveDateTime")
    if (
        not isinstance(code, dict)
        or not isinstance(quantity, dict)
        or "comparator" in quantity
        or not isinstance(when, str)
        or resource.get("status") in ("cancelled", "entered-in-error")
    ):
        raise ValueError("Expected a dated measurement with an exact quantity")
    metric = code.get("text")
    if not metric:
        coding = code.get("coding")
        if (
            not isinstance(coding, list)
            or not coding
            or not isinstance(coding[0], dict)
        ):
            raise ValueError("Expected a measurement code")
        metric = coding[0].get("display") or coding[0].get("code")
    if len(when) > 10:
        measurement_time(when)
    record = {
        "kind": "health",
        "date": when[:10],
        "metric": metric,
        "value": quantity.get("value"),
        "unit": quantity.get("unit") or quantity.get("code"),
    }
    if type(record["value"]) is float and record["value"].is_integer():
        record["value"] = int(record["value"])
    key = resource.get("id")
    if key is not None and (not isinstance(key, str) or not key.strip()):
        raise ValueError("Invalid observation ID")
    if full_url is not None:
        if not isinstance(full_url, str) or not re.fullmatch(
            r"[A-Za-z][A-Za-z0-9+.\-]*:\S+", full_url
        ):
            raise ValueError("Expected an absolute observation URI")
        record["id"] = digest(["fhir-full-url", full_url])
    else:
        record["id"] = digest(["fhir", key or [when, record]])
    if len(when) > 10:
        record["measured_at"] = when
    return record


def preview_records(text, *, legacy_ids=None):
    if not isinstance(text, str) or not text.strip():
        raise ValueError("Expected file text")
    text = text.removeprefix("\ufeff").lstrip()
    try:
        if not text.startswith(("[", "{")):
            return list(_csv_records(text))
        data = json.loads(text)
        if isinstance(data, list):
            return data
        if data.get("resourceType") != "Bundle":
            return [_observation(data)]
        entries = data.get("entry")
        if not isinstance(entries, list) or not all(
            isinstance(e, dict) for e in entries
        ):
            raise ValueError("Expected a list of Bundle entries")
        rows = []
        for entry in entries:
            resource = entry.get("resource")
            row = _observation(resource, full_url=entry.get("fullUrl"))
            if legacy_ids is not None and entry.get("fullUrl") is not None:
                legacy_ids[row["id"]] = _observation(resource)["id"]
            rows.append(row)
        return rows
    except (csv.Error, RecursionError, OverflowError, ValueError):
        raise ValueError("Check the health export format and values") from None
