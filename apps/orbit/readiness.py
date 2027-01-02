"""Offline checks for an organization workspace configuration."""

import json
import os
import re
from pathlib import Path
from uuid import UUID


def _object_file(path):
    try:
        value = json.loads(Path(path).read_bytes())
        return value if isinstance(value, dict) else None
    except (OSError, ValueError, TypeError):
        return None


def _env_names(value):
    if isinstance(value, dict):
        for key, item in value.items():
            if key in ("key_env", "token_env"):
                yield item
            else:
                yield from _env_names(item)
    elif isinstance(value, list):
        for item in value:
            yield from _env_names(item)


def inspect_config(config):
    """Return redacted findings; read local configuration and environment only."""
    findings = []

    def add(level, code, account=None):
        finding = {"level": level, "code": code}
        if account is not None:
            finding["account"] = account
        findings.append(finding)

    if not isinstance(config, dict):
        add("error", "invalid_config")
        return findings
    roster = _object_file(config.get("directory_file"))
    if roster is None:
        add("error", "invalid_directory")
        return findings
    users, teams, accounts = (
        roster.get("users"),
        roster.get("teams"),
        config.get("accounts"),
    )
    if not all(isinstance(v, dict) for v in (users, teams, accounts)):
        add("error", "invalid_structure")
        return findings
    if not any(
        isinstance(u, dict) and u.get("active") is True and u.get("admin") is True
        for u in users.values()
    ):
        add("error", "no_active_admin")
    subjects = {"entra": {}, "google": {}}
    for person, user in users.items():
        if not isinstance(user, dict):
            add("error", "invalid_user", person)
            continue
        if user.get("admin") is True and user.get("active") is not True:
            add("warning", "inactive_admin", person)
        if person not in accounts:
            add("error", "user_without_account", person)
        for provider, seen in subjects.items():
            if provider not in user:
                continue
            if provider not in config:
                add("error", "missing_" + provider + "_config", person)
            subject = user[provider]
            valid = (
                isinstance(subject, str)
                and bool(subject)
                and subject == subject.strip()
                and subject.isprintable()
            )
            if valid and provider == "entra":
                try:
                    valid = str(UUID(subject)) == subject
                except ValueError:
                    valid = False
            if not valid:
                add("error", "invalid_" + provider + "_subject", person)
            elif subject in seen:
                add("error", "duplicate_" + provider + "_subject", person)
                add("error", "duplicate_" + provider + "_subject", seen[subject])
            else:
                seen[subject] = person
        if user.get("active") is True and not any(p in user for p in subjects):
            add("warning", "user_without_subject", person)
    for team in teams.values():
        if not isinstance(team, dict) or not isinstance(team.get("members"), list):
            add("error", "invalid_team")
            continue
        members = team["members"]
        if any(
            not isinstance(member, str) or member not in users for member in members
        ):
            add("error", "unknown_team_member")
        if len([m for m in members if isinstance(m, str)]) != len(
            {m for m in members if isinstance(m, str)}
        ):
            add("warning", "duplicate_team_member")
    for provider in ("entra", "google"):
        if provider not in config:
            continue
        settings = config[provider]
        fields = (
            ("tenant", "client_id")
            if provider == "entra"
            else ("client_id", "domain", "secret_env")
        )
        if not isinstance(settings, dict) or any(
            not isinstance(settings.get(k), str) or not settings[k].strip()
            for k in fields
        ):
            add("error", "invalid_" + provider + "_config")
        elif provider == "entra":
            try:
                UUID(settings["tenant"])
            except ValueError:
                add("error", "invalid_entra_config")
        if isinstance(settings, dict) and "secret_env" in settings:
            name = settings["secret_env"]
            if not isinstance(name, str) or not re.fullmatch(
                r"[A-Za-z_][A-Za-z0-9_]*", name
            ):
                add("error", "invalid_provider_env_name")
            elif not os.environ.get(name):
                add("error", "missing_provider_env")
    env_owners = {}
    secret_owners = {}
    for person, path in accounts.items():
        if person not in users:
            add("error", "account_without_user", person)
        profile = _object_file(path)
        if profile is None:
            add("error", "invalid_account_config", person)
            continue
        if profile.get("person") != person:
            add("error", "person_mismatch", person)
        if profile.get("directory_file") != config.get("directory_file"):
            add("error", "directory_mismatch", person)
        for field, pattern in (
            ("token_env", r"[!-~]{32,}"),
            ("key_env", r"[0-9a-fA-F]{64}"),
        ):
            if field not in profile:
                add("error", "missing_" + field, person)
                continue
            name = profile[field]
            if not isinstance(name, str) or not re.fullmatch(
                r"[A-Za-z_][A-Za-z0-9_]*", name
            ):
                continue
            value = os.environ.get(name)
            if not value:
                continue
            if not re.fullmatch(pattern, value):
                add("error", "invalid_" + field.removesuffix("_env"), person)
            # Hex keys are byte values, so case differences do not make them distinct.
            secret = value.lower() if field == "key_env" else value
            marker = (field, secret)
            if marker in secret_owners and secret_owners[marker] != person:
                add("error", "reused_" + field.removesuffix("_env"), person)
                add(
                    "error",
                    "reused_" + field.removesuffix("_env"),
                    secret_owners[marker],
                )
            else:
                secret_owners[marker] = person
            marker = (field, name)
            if marker in env_owners and env_owners[marker] != person:
                add("error", "reused_env", person)
                add("error", "reused_env", env_owners[marker])
            else:
                env_owners[marker] = person
        for name in _env_names(profile):
            if not isinstance(name, str) or not re.fullmatch(
                r"[A-Za-z_][A-Za-z0-9_]*", name
            ):
                add("error", "invalid_env_name", person)
                continue
            if not os.environ.get(name):
                add("error", "missing_env", person)
    return list(
        {(f["level"], f["code"], f.get("account")): f for f in findings}.values()
    )
