# Behavior ledger

[behaviors.tsv](behaviors.tsv) lists the behaviors of Orbit that were tested at commit `3623108`, before the
[restructuring](../../../docs/architecture/README.md), and seven client features that had no test. Each row has one
owner, so that a rewrite cannot lose a behavior without anyone noticing.

| Column | Meaning |
| --- | --- |
| `id` | Stable name of the row. It is never reused. |
| `source` | The test at commit `3623108` that proved the behavior, or the code of a feature without a test. One test can prove several rows. |
| `behavior` | What a user or caller could observe at that commit. |
| `security` | The protection it belongs to, or `none`. |
| `pr` | The pull requests of the [delivery plan](../../../docs/architecture/delivery.md) that bring it, `01` to `35`. |
| `state` | `open`, `test:<name>` or `removed:<item>`. |
| `runs_on` | Where the new test runs: `vectors` (shared test data on every runtime), `contract` (HTTP tests on both servers), `connector`, `harness`, `tooling`, `web`, `desktop`, `apple` or `android`. |
| `note` | What the new test must take into account. `changes:` marks behavior that is meant to differ from the `behavior` column. |

## States

- `open`: no new test proves it yet.
- `test:<name>`: the named test proves it. Separate several with a space, for example `test:a test:b`, when a row needs
  more than one platform.
- `removed:<item>`: the behavior went on purpose. The item of [approved-changes.md](approved-changes.md) lists the id of
  the row.

The last pull request in `pr` closes the row. An owner that finishes only its part leaves the row open.

## Check

```sh
python3 scripts/check_ledger.py --base origin/main [--final] [REPORT ...]
```

`--base` compares with the merge base. A row of the base cannot vanish, a closed row cannot become open again, and `source`, `behavior` and
`security` stay as they are. Write a planned difference into `note`.
`--final` also refuses open rows.

Every `test:` name must have passed in one of the reports. A renamed test does not count. Neither does a test that was
skipped or failed in any of the reports. A report without a passed test is an error. Two formats are read:

- **JUnit XML** (`*.xml`). The name is `<classname>::<name>`. Node reports the file instead of a class, so the name of
  a Node test is `<file>::<title>` with the path from the repository root, for example
  `harness/tests/native-tests.mjs::a locked timer blocks its session only and rollback allows replay`.
- **`cargo test` output**, saved with `cargo test 2>&1 | tee report.txt` in a shell with `pipefail`. The name is
  `<test binary>::<test path>`, for example `orbit_rules::merge::tests::same_line_asks`. Cargo does not print the package, so the file name of an
  integration test that a row names must be unique in the repository. Run ignored tests with `--include-ignored`.

The [test vectors](vectors/README.md) have one Rust test for each file, for example `vectors::merge_risky` for
`merge-risky.json`. `rows` in a case of that file names the rows that the case covers.

The storage contract has its own runner. The `platform` job turns its lines into JUnit XML with the name
`platform-contract::<postgres or d1>::<case>`. A row names the case once for each database.

The `ledger` job of CI downloads the reports of the other jobs and runs this check. A job of an `app.toml` writes its
reports into `$RUNNER_TEMP/reports`, and CI uploads that folder for every app. A job without a report there leaves its
rows unproven, so the check fails. The Apple job writes none yet.
