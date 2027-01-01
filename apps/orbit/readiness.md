# Organization readiness checks

`readiness.inspect_config(config)` checks an already loaded workspace server configuration. It reads the configured directory and account JSON files and checks the current process environment. It makes no network calls and does not modify files. Run it in the same environment as the server.

The result is a list of dictionaries with `level` (`error` or `warning`), `code`, and, for account-specific findings, `account`. Codes identify the condition without including subjects, paths, environment variable names, or their values. Account identifiers are included where available, so treat the result as organizational data. An empty list means these checks found no problems; it does not validate provider settings, credentials, permissions, or remote access.

Errors cover unreadable or malformed files and structures, missing or mismatched account bindings, invalid or duplicate identity subjects, absent or incomplete provider settings, no active administrator, unknown team members, and invalid or missing credential variables. Root `token_env` and `key_env` must be present and point to a printable ASCII token of at least 32 characters and a 32-byte hexadecimal key, respectively. Root credentials must be distinct across accounts, including when different variable names hold the same value. Warnings identify inactive administrators, active users without subjects, and repeated team members. Entra subjects must be canonical lowercase UUID strings. Google subjects must be nonempty printable strings without leading or trailing whitespace. The checker compares directory paths exactly as the login code does. Shared feed keys and other nested credentials may be reused across accounts. Nested credential values are checked for presence, but their formats and ownership are not validated. Configured provider secrets are checked for presence, not validity. The checker does not verify that secrets are random or that credentials grant access.

Run from the installed root with the account environment loaded.

```sh
venv/bin/python deploy/sources/workspace.py organization.json --check
venv/bin/python deploy/sources/workspace.py organization.json --azure-cli --rebuild-graph --team eng
venv/bin/python deploy/sources/workspace.py personal.json --rebuild-graph
```

The offline check prints JSON findings and exits with 1 for errors or 0 for warnings alone or a clean result. Invalid command syntax or unreadable configuration exits with 2. It cannot confirm that the configured key decrypts existing data.

Rebuilding uses the signed-in Entra account for an organization. Omit the team for personal scope. The command reads permitted sources, may call the configured extraction model and prints counts and a truncation flag. Neither mode starts a listener. An authentication failure on existing data requires the original key. Rebuilding cannot recover a lost key.
