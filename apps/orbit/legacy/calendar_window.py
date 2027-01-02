"""Convert provider event times to unambiguous Unix-second windows."""

import re
from datetime import datetime
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError


def timestamp(value, zone=None):
    if not isinstance(value, str):
        return None
    # fromisoformat truncates Graph's seventh fractional digit. Check
    # the original seconds and offset before parsing loses that precision.
    if re.search(r"[.,]0*[1-9]", value):
        return None
    try:
        parsed = datetime.fromisoformat(value)
        if parsed.tzinfo is None:
            if not isinstance(zone, str) or not zone:
                return None
            tz = ZoneInfo(zone)
            first = parsed.replace(tzinfo=tz, fold=0)
            second = parsed.replace(tzinfo=tz, fold=1)
            if first.utcoffset() != second.utcoffset():
                return None
            parsed = first
        seconds = parsed.timestamp()
        if not seconds.is_integer():
            return None
        return int(seconds)
    except (ValueError, OverflowError, OSError, ZoneInfoNotFoundError):
        return None


def window(start, end, start_zone=None, end_zone=None):
    a = timestamp(start, start_zone)
    b = timestamp(end, end_zone)
    return (
        [a, b]
        if a is not None and b is not None and 0 <= a < b <= 253402300799
        else None
    )


def icloud(text):
    match = re.fullmatch(
        r"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ) - (\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ)",
        text.partition("\n")[0],
    )
    return window(*match.groups()) if match else None
