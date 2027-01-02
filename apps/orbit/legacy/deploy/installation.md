# Installing the personal worker

Use Linux, Python 3.11+, Rust with Cargo, PostgreSQL and a dedicated user.
Run from the repository root with a new absolute directory whose parent
exists. Leave LIFE_HOST unset for a locked release build. A trusted prebuilt
executable may instead be supplied by absolute path in LIFE_HOST.

```sh
apps/orbit/legacy/deploy/install.sh /srv/brain
systemd-analyze verify /srv/brain/systemd/life@.service /srv/brain/systemd/life@.timer
```

The installer reads this repository's application sources and builds the Rust
host. It creates a virtual environment, copies the runner and generates
user units. It does not enable timers, provision databases or configure accounts.
To verify before connecting providers, set TEST_POSTGRES_DSN to a disposable
database with schema creation rights and run the command below. It uses
random credentials, creates a temporary schema and drops it on exit.

```sh
/srv/brain/venv/bin/python -B /srv/brain/deploy/sources/smoke.py
```

Use the [personal configuration](../life.md) with host set to
/srv/brain/bin/life_host. Put life.json and life.env in /srv/brain/ada
with directory mode 0700 and file mode 0600. Use the matching instance
name, separate account keys and a private database role. Keep backups of
the database and keys separately. Configure [policy](../advanced.md) before
enabling providers. Source sync and Apple or MIP helpers have their own
[setup](../README.md).

As the dedicated user, after verifying the intended destinations, run

```sh
mkdir -p ~/.config/systemd/user
cp /srv/brain/systemd/life@.* ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now life@ada.timer
systemctl --user list-timers life@ada.timer
```

Keep the user manager running for unattended execution. For an upgrade,
disable the timer, wait for the worker to finish, back up the database and
install into a fresh versioned prefix. Verify that prefix, update paths and
replace the units. To roll back, stop the new timer and restore the previous
units and compatible database backup before restarting.

For local interactive access, see [Intelligence Orbit workspace](../workspace.md).
