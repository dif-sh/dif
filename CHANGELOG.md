# Changelog

This file starts at v0.13.0. For earlier versions, see the
[GitHub releases](https://github.com/dif-sh/dif/releases).

## v0.13.0

The first release of dif analytics in the CLI. All changes are additive under
`cli-contract/1`. The file formats, the `results:` snapshot, `dif results` and the
connector protocol are in [docs/analytics-contract.md](docs/analytics-contract.md).

### Added

- `dif results <experiment>` shows the numbers and the verdict for one experiment.
  `--json` gives one object. It reads from the source that `data_source` in
  `dif/config.yaml` names: `hosted` (the default), `dif-db` or `connector`.
  `dif validate` reports `E022` for a `data_source` that `dif results` cannot
  read. (#94)
- `dif conclude --results` writes a `results:` snapshot into the experiment front
  matter, with the `definition_commit` of the metric files. `--results-file <path>`
  reads the snapshot from a `dif results --json` file, or from stdin with `-`.
  Without these flags, `dif conclude` makes no network call, as before. (#94)
- Metric files `dif/metrics/<id>.yaml` (`count`, `unique_users`, `sum`,
  `conversion`, `ratio`), `dif/goals.yaml` and `dif/observations/*.md`.
  `dif validate` checks them with the new codes `E014` to `E021` and `W007` to
  `W009`. `dif init` creates empty `dif/metrics/` and `dif/observations/` folders. (#90)
- `dif build` types `dif.track()` from `dif/tracking-plan.yaml`. A plan event can
  give each prop a type (`string`, `number`, `boolean`). A wrong event name, an
  unplanned prop or a wrong prop type fails the type check. Without a plan, the
  output does not change. (#85)
- `dif site check` adds `dashboard_url` to its JSON. When events arrived, the human
  output gives the count and the link to claim the project. (#87)
- `--agents codex` for `dif init`. It writes the `AGENTS.md` block and
  `.agents/skills/dif-*`. `cursor` and `copilot` also write `.agents/skills/`. (#89)
- New crate `dif-stats` (`MIT OR Apache-2.0`): lift, intervals, sample size, sample
  ratio check and verdict from per-variant counts and sums. Shared test vectors are
  in `cli/crates/dif-stats/tests/vectors`. (#88)
- `dif-stats` builds to WebAssembly for JavaScript (`cli/crates/dif-stats-wasm`,
  built by `scripts/build-stats-wasm.sh`). (#91)
- A reference Postgres connector for `dif-connector/1` in
  `examples/connectors/postgres`, and a guide to write a connector for another store
  in `docs/custom-connectors.md`. (#93)
- The `docs/analytics-contract.md` specification. (#86)
- New skill `dif-record-observation`. It writes an observation file and runs
  `dif validate`. `dif init` installs it. (#92)
- For the `dif-db` source, `dif results` adds a caveat when dif-db did not count
  track events older than the tenant horizon. It gives the number of these events. (#99)

### Changed

- The agent files (`AGENTS.md`, `CLAUDE.md`, the Cursor rule and the Copilot block)
  start with dif analytics: add it, read results, then flags and experiments. (#89)
- `dif-conclude-experiment` reads results with `dif results --json` and concludes
  with `dif conclude --results`. `dif-triage-experiments` uses `dif results` for its
  freshness check. (#92)
- User-facing copy says "dif analytics", not "dif Cloud": the README, the `dif-docs`
  skill, the `dif connect --url` help and the comment that `dif` writes above the
  events block in `dif/config.yaml`. Commands, flags, JSON, routes and environment
  variables do not change. (#95)
- `W006` applies only to a metric reference that has no metric file. `dif build` no
  longer adds metric ids as untyped track events. (#90)
- The SDK warning for an HTTP 402 answer gives the free limit of 1,000,000 events a
  month. (#84)

### Fixed

- `dif results` gave the caveat "Conversions count events within 24h of first
  exposure." for every metric. For the `dif-db` and `connector` sources it now gives
  the `window_days` of each metric file. (#96)
- The `next_action.command` from `dif results` now includes `--results`, as the
  contract shows. (#96)
- For an experiment that is already concluded, `dif results` from the `dif-db` and
  `connector` sources gave a `conclude` next action. Now `next_action.kind` is
  `wait`, with no `command` or `file`, and `decision_draft` is `null`. `dif-stats`
  `VerdictInput` has a new `concluded` field. The WASM `assess` takes an optional
  `concluded` key, `false` by default. (#98)
- `dif conclude --results --results-file <path> --json` printed the usage error as
  text on stderr. Now it prints `{"ok":false,"error":"usage",...}` and exits 2. (#98)
- The Postgres connector wrote an empty reason on stderr when it could not connect
  to Postgres. Now it gives the reason of each failed connection. (#98)

### Known issues

- For an experiment that is already concluded, `dif results` from the `hosted`
  source still gives a `conclude` next action and names
  `dif/experiments/active/<id>.md`. The `dif-db` and `connector` sources are correct.
- `dif conclude <id> --json` for an unknown id gives a sentence in `error`, not a
  code such as `experiment_not_found`.
- `data_source: dif-db` needs a dif-db that serves `POST /v1/results`. On a
  self-hosted dif-db, a metric with a `filter` or a `sum` over a property needs a
  tenant that stores event properties. A filter on the event's own `currency` field
  matches nothing. Track events older than the tenant horizon (7 days by default)
  are dropped, so their metrics show 0 (`dif results` gives a caveat, #99). Use a
  connector for these cases.
