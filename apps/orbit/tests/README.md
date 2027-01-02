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
- `removed:<item>`: the behavior went on purpose, with an approved item of
  [approved-changes.md](approved-changes.md).

The last pull request in `pr` closes the row. An owner that finishes only its part leaves the row open.

## Check

```sh
python3 scripts/check_ledger.py --base origin/main [--final] [REPORT ...]
```

`--base` compares with the merge base. A row of the base cannot vanish, and a closed row cannot become open again.
`--final` also refuses open rows.

Every `test:` name must have passed in one of the reports. A skipped, renamed or failed test does not count, and a
report without a passed test is an error. Two formats are read:

- **JUnit XML** (`*.xml`). The name is `<classname>::<name>`.
- **`cargo test` output**, saved with `cargo test 2>&1 | tee report.txt` in a shell with `pipefail`. The name is
  `<test binary>::<test path>`, for example `orbit_rules::merge::tests::same_line_asks`.
