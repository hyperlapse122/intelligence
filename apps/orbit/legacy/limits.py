"""Bound work and cached data using an operator-controlled account profile."""

MAX_EVENTS = 256

_RANGES = {
    # Minimum, default, maximum
    "events": (0, 21, MAX_EVENTS),
    "budget": (1, 24, 512),
    "result_count": (0, 16, 100),
    "result_bytes": (1, 512 * 1024, 2 * 1024 * 1024),
    "result_ttl": (1, 86400, 30 * 86400),
    "offline_seconds": (0, 86400, 86400),
}


def get(config):
    """Return the validated integer limits for this account."""
    overrides = config.get("limits", {})
    if not isinstance(overrides, dict) or overrides.keys() - _RANGES.keys():
        raise ValueError("Invalid account limits")
    policy = {}
    for key, (minimum, default, maximum) in _RANGES.items():
        value = overrides.get(key, default)
        if type(value) is not int or not minimum <= value <= maximum:
            raise ValueError(f"Invalid value for account limit {key}")
        policy[key] = value
    return policy
