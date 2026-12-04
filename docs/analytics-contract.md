# dif analytics contract (v1)

Status: draft for review. Additive under `cli-contract/1` (see [cli-contract.md](cli-contract.md), Change rule 1).

This file fixes the parts that other code depends on:

1. The files `dif/metrics/<id>.yaml`, `dif/goals.yaml` and `dif/observations/<YYYY-MM-DD>-<slug>.md`, and how an experiment refers to a metric.
2. The results snapshot that `dif conclude` writes into an experiment file.
3. `dif results <experiment>`: JSON output, human output, errors.
4. The `data_source` setting in `dif/config.yaml`.
5. The custom connector protocol, `dif-connector/1`.

Rules that apply to every part:

- Each new file has `version: 1`. A reader refuses another version. It does not guess.
- The YAML files and the observation front matter refuse unknown keys.
- Consumers of JSON ignore fields they do not know.
- All times are RFC 3339 in UTC, for example `2026-12-04T09:30:00Z`. All dates are `YYYY-MM-DD` in UTC. A range is half-open: `start <= ts < end`.
- Events stay in `dif/tracking-plan.yaml`. Learnings stay in surface files. Neither format changes.

---

## 1. Files

### 1.1 Metric: `dif/metrics/<id>.yaml`

One file defines one metric. There are five kinds and no raw SQL.

| Key | Type | Used by | Rule |
|---|---|---|---|
| `version` | integer | all | Required. Must be `1`. |
| `id` | string | all | Required. Equal to the file name without `.yaml`. Matches `^[a-z][a-z0-9_-]{0,63}$`. |
| `name` | string | all | Optional. A title for people. |
| `description` | string | all | Optional. |
| `kind` | string | all | Required. `count`, `unique_users`, `sum`, `conversion` or `ratio`. |
| `direction` | string | all | Required. `increase` or `decrease`: the change that is good. |
| `event` | string | all but `ratio` | Required. An event name. It follows the tracking plan's name rule, but a built-in name that starts with `$` (`$pageview`) is allowed. |
| `filter` | list | all but `ratio` | Optional. See "Filter". |
| `value` | string | `sum` | Required for `sum`. The event property to add up. Not allowed on `count`, `unique_users`, `conversion`. |
| `window_days` | integer | `count`, `sum`, `conversion`, `ratio` | 1 to 90. Required for `conversion`. Optional for `count`, `sum`, `ratio`. Not allowed on `unique_users`. |
| `numerator`, `denominator` | mapping | `ratio` | Both required for `ratio`. Not allowed on other kinds. Each has `event` (required), `filter` (optional) and `value` (optional). With `value` the part is a sum of that property. Without it the part is a count of events. |

**Filter.** A list of one-key mappings, the same form as an experiment's `audience.include`. The key is an event property. The value is a string, a number or a boolean, or a list of them. An event matches when every entry matches. A scalar matches an equal property value. A list matches when one of its values is equal. The comparison is exact and case-sensitive. A missing property never matches.

**What each kind measures.** In an experiment the unit is a user in the cohort (section 5.3). `t0` is the user's first exposure. The user's events count when `t0 <= ts < min(t0 + window_days, range end)`. Without `window_days` the bound is the range end.

| Kind | Value for one user in an experiment | Reported per variant | Value for a period (goals) |
|---|---|---|---|
| `count` | Number of matching events. | Mean per user. | Number of matching events. |
| `unique_users` | 1 when there is a matching event, else 0. | Fraction of users, 0 to 1. | Number of different users with a matching event. |
| `sum` | Sum of `value` over matching events. An event with no numeric `value` adds 0. | Mean per user. | Sum of `value`. |
| `conversion` | 1 when there is a matching event in `window_days` after `t0`, else 0. | Fraction of users, 0 to 1. | Not defined. A goal cannot use it. |
| `ratio` | A numerator value and a denominator value, each as `count` or `sum` above. | Sum of numerators over sum of denominators. | Numerator total over denominator total. |

Examples, one per kind:

```yaml
# dif/metrics/completed_checkout.yaml
version: 1
id: completed_checkout
name: Completed checkout
kind: conversion
event: completed_checkout
window_days: 7
direction: increase
```

```yaml
# dif/metrics/pricing_views.yaml
version: 1
id: pricing_views
kind: count
event: $pageview
filter:
  - path: /pricing
direction: increase
```

```yaml
# dif/metrics/buyers.yaml
version: 1
id: buyers
kind: unique_users
event: completed_checkout
filter:
  - currency: [usd, eur]
direction: increase
```

```yaml
# dif/metrics/revenue.yaml
version: 1
id: revenue
kind: sum
event: completed_checkout
value: amount
window_days: 14
direction: increase
```

```yaml
# dif/metrics/refund_rate.yaml
version: 1
id: refund_rate
description: Refunded amount over ordered amount.
kind: ratio
numerator:
  event: refund_issued
  value: amount
denominator:
  event: completed_checkout
  value: amount
direction: decrease
```

### 1.2 Experiment metric references

`metrics.primary` and each entry of `metrics.guardrails` in an experiment file is a metric id. It resolves to `dif/metrics/<id>.yaml`. The value stays a plain string, so old experiment files do not change form.

- A draft or active experiment whose reference has no metric file is an error (`E017`) when the workspace has at least one metric file (`dif/metrics/*.yaml`).
- In a workspace with no metric file the same case is a warning (`W007`), so a workspace from before this contract still passes `dif validate`.
- The rule looks only at files, not at folders. Git does not keep an empty folder, so a local checkout, a fresh clone, CI and the cloud sync all see the same result.
- `dif init` writes no metric file. A re-run of `dif init` in an old workspace does not change `W007` to `E017`. The first metric file that a person adds does.
- Concluded and archived experiments are not checked.
- `W006` (metric missing from the tracking plan) applies only to a reference with no metric file. A reference that resolves is checked through the metric's own `event` (`W008`).
- An id listed twice counts once. If it is the primary, it is not also a guardrail.
- The first entry of `variants` is the control.
- A guardrail is harmed when it moves against its metric's `direction`.

### 1.3 Goals: `dif/goals.yaml`

One optional file.

| Key | Type | Rule |
|---|---|---|
| `version` | integer | Required. Must be `1`. |
| `goals` | list | Required. Can be empty. |
| `goals[].id` | string | Required. Unique in the file. Matches `^[a-z][a-z0-9_-]{0,63}$`. |
| `goals[].metric` | string | Required. A metric id with a file. Its kind is not `conversion`. |
| `goals[].target` | number | Required. Finite. The metric's value for one `period`. |
| `goals[].period` | string | Required. `day`, `week` or `month`. Weeks start on Monday. Periods are in UTC. |
| `goals[].by` | date | Optional. The date by which the target must be met. |
| `goals[].owner` | string | Optional. An email, same rule as an experiment's `owner`. |
| `goals[].note` | string | Optional. |

A goal is met in a period when the value is at or above `target` for a metric with `direction: increase`, and at or below it for `decrease`. The metric's `window_days` has no effect on a goal.

```yaml
# dif/goals.yaml
version: 1
goals:
  - id: weekly-buyers
    metric: buyers
    target: 1200
    period: week
    by: 2027-03-31
    owner: growth@example.com
    note: Board target for Q1.
  - id: refund-rate-ceiling
    metric: refund_rate
    target: 0.02
    period: month
```

### 1.4 Observation: `dif/observations/<YYYY-MM-DD>-<slug>.md`

One file is one dated note about the data: YAML front matter, then prose. `<slug>` matches `^[a-z0-9]+(-[a-z0-9]+)*$`.

| Front matter key | Type | Rule |
|---|---|---|
| `version` | integer | Required. Must be `1`. |
| `date` | date | Required. Equal to the date in the file name. |
| `title` | string | Required. Not empty. One line. |
| `author` | string | Optional. An email, or the name of the agent or tool that wrote the note. |
| `metrics` | list of strings | Optional. Metric ids. Each has a file. |
| `surfaces` | list of strings | Optional. Surface ids. Each has a file. |
| `experiments` | list of strings | Optional. Experiment ids, active or concluded. |
| `period` | mapping | Optional. `start` and `end` dates, both required, `start <= end`. The days the note is about, both included. |

The body is Markdown and must not be empty. It has no fixed sections.

```markdown
---
version: 1
date: 2026-12-04
title: Mobile checkout conversion fell after the address form change
author: dif-record-observation
metrics: [completed_checkout]
surfaces: [checkout]
experiments: [checkout-cta-urgency]
period:
  start: 2026-11-24
  end: 2026-11-30
---

Completed checkouts on mobile fell from 5.1% to 4.3% of exposed users in the
week of 24 November. Desktop did not move. The fall starts on the day the
inline address form shipped.

Next: test the old address form against the new one on mobile only.
```

### 1.5 Validation

`dif validate` reports these. Errors fail validation. Warnings do not.

| Code | When | Example |
|---|---|---|
| `E014` | A metric file does not parse: bad YAML, unknown key, missing required key, wrong type, unknown `kind` or `direction`, `version` not `1`. | `kind: funnel`; `version: 2`; `owner: x` |
| `E015` | A metric `id` breaks the id rule or is not equal to the file name. | `id: Revenue`; `id: revenue` in `dif/metrics/rev.yaml` |
| `E016` | A key does not fit the kind, or a value is out of range. | `kind: sum` with no `value`; `kind: conversion` with no `window_days`; `window_days: 0` or `120`; `window_days` on `unique_users`; `numerator` on `count`; `event` on `ratio`; an empty `filter` list; a filter entry with two keys or a mapping value; an `event` that breaks the name rule |
| `E017` | A draft or active experiment refers to a metric with no file, and at least one `dif/metrics/*.yaml` file exists. | `primary: checkout_started` with no `dif/metrics/checkout_started.yaml` |
| `E018` | `dif/goals.yaml` does not parse: bad YAML, unknown key, missing required key, wrong type, unknown `period`, `version` not `1`. | `period: quarter` |
| `E019` | A goal is not valid: its id breaks the id rule or is used twice, its metric has no file, its metric is a `conversion`, or its `owner` is not an email. | `metric: completed_checkout` where that metric is a conversion |
| `E020` | An observation is not valid: the file name breaks the pattern, the front matter does not parse or has an unknown or missing key, `version` is not `1`, `date` is not the file name's date, `title` is empty, `period.start` is after `period.end`, or the body is empty. | `2026-12-4-drop.md`; `date: 2026-12-05` in `2026-12-04-drop.md` |
| `E021` | An observation refers to a metric, surface or experiment that does not exist. | `surfaces: [chekout]` |
| `E022` | `data_source` in `dif/config.yaml` is not valid (section 4). | `type: warehouse`; `type: dif-db` with no `url` |
| `W007` | A draft or active experiment refers to a metric with no file, and no `dif/metrics/*.yaml` file exists. | An old workspace. |
| `W008` | A metric's `event` (or a ratio part's) is not in `dif/tracking-plan.yaml` and does not start with `$`. Only when the plan file exists. | `event: checkout_done` when the plan has `completed_checkout` |
| `W009` | A `value` or a filter key is not in the `props` of its planned event. Only when the event is in the plan. | `value: total` when the plan lists `props: [amount]` |

A file with `E014`, `E018` or `E020` is not checked further. Other files still are.

---

## 2. Results snapshot

`dif conclude` writes a snapshot only when it has results to write. Two new optional flags give it the results:

| Flag | Meaning |
|---|---|
| `--results` | Read the results from the data source, as `dif results <id>` does. This makes network calls or runs the connector. For the hosted source it needs login. |
| `--results-file <path>` | Read a saved `dif results <id> --json` object from a file. `-` is stdin. No network. |

The flags cannot be combined (`usage`, exit 2). With neither flag `dif conclude` works as before: no network, no snapshot. If the results cannot be read, `dif conclude` changes no file and returns the `dif results` error. A results object for another experiment is `results_mismatch` (exit 2).

The snapshot must name the commit of the definition that was used. `dif conclude` takes `definition_commit` and `definition_dirty` from the results object (section 3.1), from `--results` or from the file. It does not compute them again at conclude time. It refuses with `metric_definition_uncommitted` (exit 2), and changes no file, when a metric in the object has `definition_dirty: true`, or has `definition_commit: null` and the workspace is in a git repo. `metric` names the first such metric.

The snapshot is a `results:` key in the experiment's front matter. Field names and units are those of section 3.

| Key | Type | Meaning |
|---|---|---|
| `results.version` | integer | `1`. |
| `results.source` | string | `hosted`, `dif-db` or `connector`. |
| `results.generated_at` | time | When the results were computed. |
| `results.range` | mapping | `start` and `end` times of the data that was read. |
| `results.verdict` | string | The verdict (section 3.2). |
| `results.srm` | mapping | `p_value` (number or null) and `tripped` (boolean). |
| `results.arms[]` | list | `id` and `users` for each variant, control first. `users` is the sample size. |
| `results.metrics[]` | list | Primary first, then guardrails in file order. |
| `results.metrics[].id`, `.role`, `.kind`, `.status` | string | As in section 3. |
| `results.metrics[].definition_commit` | string or null | The `definition_commit` of the results object (section 3.1). `null` only when the workspace is not in a git repo. |
| `results.metrics[].arms[]` | list | `id` and `value` for each variant. Each treatment also has `lift`, `ci95`, `p_value` and `significant`. |

```yaml
---
id: checkout-cta-urgency
status: concluded
# … the other experiment keys do not change …
concluded: 2026-12-04
results:
  version: 1
  source: hosted
  generated_at: 2026-12-04T09:30:00Z
  range:
    start: 2026-11-01T00:00:00Z
    end: 2026-12-04T09:30:00Z
  verdict: ship
  srm:
    p_value: 0.5377
    tripped: false
  arms:
    - { id: control, users: 10480 }
    - { id: variant_a, users: 10391 }
  metrics:
    - id: completed_checkout
      role: primary
      kind: conversion
      status: analyzed
      definition_commit: 3f2a9c1d5e7b8a6f4c2d1e0f9a8b7c6d5e4f3a2b
      arms:
        - { id: control, value: 0.05 }
        - { id: variant_a, value: 0.054, lift: 8.0, ci95: [1.2, 14.8], p_value: 0.0207, significant: true }
    - id: refund_rate
      role: guardrail
      kind: ratio
      status: analyzed
      definition_commit: 9b8a7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b
      arms:
        - { id: control, value: 0.0181 }
        - { id: variant_a, value: 0.0179, lift: -1.1, ci95: [-9.6, 7.4], p_value: 0.7984, significant: false }
---
```

`dif validate` does not check the block beyond YAML syntax. A reader ignores a block whose `version` it does not know. The `dif conclude --json` object adds `results_written: boolean`.

---

## 3. `dif results <experiment>`

```
dif results <experiment> [--from <date>] [--to <date>] [--project <slug>] [--json]
```

It reads the experiment (active or concluded) and its metric files from the workspace, gets per-variant numbers from the data source (section 4), and prints the statistics. `dif-stats` does the math for the `dif-db` and `connector` sources. The hosted source runs the same `dif-stats` on the server.

**Range.** `start` is 00:00 UTC on the experiment's `created` date. `end` is now for an active experiment, and 00:00 UTC on the day after `concluded` for a concluded one. `--from` and `--to` are dates that replace them; `--to` is included as a whole day. The hosted source can start later (at activation or the last weight change). `range` in the output is what was used.

**Project.** `--project` applies only to the hosted source. The slug resolves as in cli-contract section 8.

### 3.1 JSON output

One object (cli-contract section 1). Success:

```json
{
  "ok": true,
  "experiment": "checkout-cta-urgency",
  "source": { "type": "hosted", "url": "https://cloud.dif.sh", "synced_commit": "3f2a9c1d5e7b8a6f4c2d1e0f9a8b7c6d5e4f3a2b" },
  "generated_at": "2026-12-04T09:30:00Z",
  "range": { "start": "2026-11-01T00:00:00Z", "end": "2026-12-04T09:30:00Z" },
  "days": 33,
  "kind": "experiment",
  "control": "control",
  "arms": [
    { "id": "control", "weight": 50, "users": 10480 },
    { "id": "variant_a", "weight": 50, "users": 10391 }
  ],
  "contaminated_users": 12,
  "srm": { "p_value": 0.5377, "tripped": false },
  "metrics": [
    {
      "id": "completed_checkout",
      "role": "primary",
      "kind": "conversion",
      "direction": "increase",
      "definition_commit": "3f2a9c1d5e7b8a6f4c2d1e0f9a8b7c6d5e4f3a2b",
      "definition_dirty": false,
      "status": "analyzed",
      "arms": [
        { "id": "control", "users": 10480, "users_with_value": 524, "value": 0.05 },
        { "id": "variant_a", "users": 10391, "users_with_value": 561, "value": 0.054,
          "lift": 8.0, "ci95": [1.2, 14.8], "p_value": 0.0207, "significant": true, "harm": false }
      ]
    }
  ],
  "verdict": "ship",
  "reasons": ["variant_a +8.0% completed_checkout (95% CI +1.2% to +14.8%), p=0.021."],
  "next_action": { "kind": "conclude", "summary": "Conclude and ship variant_a.", "command": "dif conclude checkout-cta-urgency --results --decision '…'" },
  "decision_draft": "Shipped variant_a. +8.0% completed_checkout …",
  "caveats": [],
  "progress": { "per_arm_min": 10391, "required_per_arm": 9800, "eta_days": 0 },
  "dashboard_url": "https://cloud.dif.sh/acme-shop/experiments/checkout-cta-urgency"
}
```

| Field | Type | Meaning |
|---|---|---|
| `experiment` | string | The experiment id. |
| `source.type` | string | `hosted`, `dif-db` or `connector`. |
| `source.url` | string or null | The cloud or dif-db base URL. `null` for a connector. |
| `source.synced_commit` | string or null | Hosted only: the repo commit the server's definitions came from. Else `null`. |
| `generated_at` | time | When the statistics were computed. |
| `range` | object | `start` and `end` of the data that was read. |
| `days` | integer | Whole days in `range`. |
| `kind` | string | `experiment`, or `rollout` for two variants with a treatment weight below 50. |
| `control` | string | The control variant's id. |
| `arms[]` | list | In file order. `weight` is 0 to 100. `users` is the number of users in the cohort. |
| `contaminated_users` | integer | Users seen in more than one variant. They are left out of every number. |
| `srm.p_value` | number or null | Chi-square test of `users` against the weights. `null` with no users. |
| `srm.tripped` | boolean | `true` when the split is wrong enough to distrust the results. |
| `metrics[]` | list | Primary first, then guardrails in file order. |
| `metrics[].role` | string | `primary` or `guardrail`. |
| `metrics[].kind`, `.direction` | string | From the metric file. |
| `metrics[].definition_commit` | string or null | Full SHA of the last commit that changed `dif/metrics/<id>.yaml`, at or before the base commit: `git log -1 --format=%H <base> -- <file>`. The base is `source.synced_commit` for the hosted source and `HEAD` for the others. `null` when not in a git repo, when the file has no commit at or before the base, or when the base commit is null or not in the local repo. |
| `metrics[].definition_dirty` | boolean | `true` when the definition that computed the numbers can differ from the file at `definition_commit`. For `dif-db` and `connector`: the working-tree file is untracked or differs from the file at `definition_commit`. For hosted: the file at `source.synced_commit` differs from the file at `HEAD` or in the working tree, or `synced_commit` is null or not in the local repo. When it is `true` for hosted, `caveats` has a line that names the metric and says the cloud has not synced the local definition. |
| `metrics[].status` | string | `analyzed`, `insufficient_data` or `not_analyzed`. When it is `not_analyzed`, `reason` (string) says why. |
| `metrics[].arms[]` | list | In file order, control first. Empty when `not_analyzed`. |
| `…arms[].users` | integer | Users in the cohort for this variant. |
| `…arms[].users_with_value` | integer | Users whose value is not 0. For a ratio: whose denominator is not 0. |
| `…arms[].value` | number or null | The per-variant figure of section 1.1: a mean, a fraction (0 to 1) or a ratio. `null` when it cannot be computed. |
| `…arms[].lift` | number or null | Treatments only. Percent change against control: `8.0` is +8%. One decimal place. `null` when control's value is 0 or missing. |
| `…arms[].ci95` | `[number, number]` or null | Treatments only. 95% interval of `lift`, in percent. One decimal place. |
| `…arms[].p_value` | number or null | Treatments only. Two-sided. Four decimal places. |
| `…arms[].significant` | boolean | Treatments only. |
| `…arms[].harm` | boolean | Treatments only. `true` when the variant moved the metric against `direction` strongly enough to stop. |
| `verdict` | string | See 3.2. |
| `reasons` | list of strings | Why the verdict was given. Text for people. |
| `next_action` | object | `kind` is `fix_instrumentation`, `set_weights`, `set_metric_direction`, `conclude` or `wait`. `summary` is text. `weights` (variant id to 0–100), `command` and `file` are optional. |
| `decision_draft` | string or null | Text for `dif conclude --decision`, when the verdict is to conclude. |
| `caveats` | list of strings | Limits on how to read the numbers. |
| `progress` | object or null | `per_arm_min` (integer), `required_per_arm` (integer or null), `eta_days` (integer or null). `null` when no variant takes traffic. |
| `dashboard_url` | string or null | Hosted only: the experiment's page. Else `null`. |

Zero users is not an error: the object has `ok: true`, zero counts and a verdict.

### 3.2 Verdicts

`verdict` is one of `turn_off`, `investigate`, `review`, `ship`, `conclude_inconclusive`, `ramp`, `keep_running`. `dif-stats` holds the rules and the thresholds. This contract fixes only the names.

### 3.3 Human output

Human mode prints these fields, in this order. The exact layout is not part of the contract.

1. Experiment id, `kind`, `days`, and `range`.
2. The verdict and each of `reasons`.
3. One row per variant: id, weight, `users`.
4. The SRM line: `p_value`, and a warning when `tripped`.
5. For each metric, primary first: id, `role`, `kind`, and one row per variant with `value`, `lift`, `ci95` and `p_value`. A `not_analyzed` metric prints its `reason`.
6. `next_action.summary`, and `next_action.command` when present.
7. Each of `caveats`.
8. A footer: `dashboard_url` for the hosted source. For other sources, one line that says the same experiment can be opened in dif analytics.

### 3.4 Exit codes and errors

Exit codes follow cli-contract section 1. The exit code does not say what the verdict is.

| `error` | Exit | When |
|---|---|---|
| `no_workspace` | 2 | No `dif/` here. |
| `usage` | 2 | A bad date, or `--from` after `--to`. |
| `experiment_not_found` | 2 | No experiment with that id in `active/` or `concluded/`. |
| `metric_not_found` | 2 | The experiment refers to a metric with no file. `metric` names it. |
| `metric_invalid` | 2 | A metric file the experiment uses has a validation error. `metric` names it. |
| `data_source_invalid` | 2 | `data_source` in the config is not valid. |
| `not_logged_in`, `token_invalid`, `needs_selection`, `project_not_found`, `missing_scope` | 2 | Hosted source only. As in cli-contract sections 1 and 8. |
| `source_unauthorized` | 2 | dif-db refused the token, or `DIF_DB_TOKEN` is not set and dif-db needs one. |
| `experiment_not_synced` | 1 | Hosted source: the cloud does not have this experiment yet. |
| `forbidden`, `rate_limited`, `cloud_unreachable`, `cloud_error`, `service_unavailable` | 1 | Hosted source only. As in cli-contract section 1. |
| `source_unreachable` | 1 | dif-db: DNS, TLS, timeout or connection failure. |
| `source_error` | 1 | dif-db answered with an error or a body the CLI cannot read. |
| `connector_not_found` | 1 | The connector command cannot be started. |
| `connector_failed` | 1 | The connector exited with a code other than 0 or 2. `exit_code` holds it. |
| `connector_unsupported` | 1 | The connector exited with 2. |
| `connector_timeout` | 1 | The connector ran longer than `timeout_seconds`. The CLI kills it. |
| `connector_bad_output` | 1 | The connector's stdout is not a valid response (section 5.2). |

A failure never means zero users.

### 3.5 Hosted route

`GET /v1/cli/projects/:slug/experiments/:id/results?from=<date>&to=<date>`. Scope: `events:read`. `from` and `to` are optional. The 200 body is the object of 3.1 without `ok`, `metrics[].definition_commit` and `metrics[].definition_dirty`. The CLI adds those from the local repo, with `source.synced_commit` as the base (section 3.1), and adds the caveat when a definition is dirty. Errors use the shape and codes of cli-contract section 6, plus `experiment_not_found` (404), which the CLI reports as `experiment_not_synced`.

---

## 4. Data source: `data_source` in `dif/config.yaml`

The key is optional. It selects where `dif results` and `dif conclude --results` read numbers. It does not change where events are sent: that stays under `events:`.

```yaml
# Hosted dif analytics. The default; the same as no data_source key.
data_source:
  type: hosted
```

```yaml
# A self-hosted dif-db.
data_source:
  type: dif-db
  url: https://dif-db.example.com
```

```yaml
# A custom connector.
data_source:
  type: connector
  command: [python3, scripts/dif-connector.py]
  timeout_seconds: 120
```

| Key | Type | Rule |
|---|---|---|
| `type` | string | Required when the block is present. `hosted`, `dif-db` or `connector`. |
| `url` | string | `dif-db` only, and required there. An `http://` or `https://` base URL with no query and no fragment. |
| `command` | list of strings | `connector` only, and required there. At least one entry. The program and its arguments. |
| `timeout_seconds` | integer | `connector` only. Optional. 1 to 3600. Default 120. |

- A key that does not belong to the `type`, an unknown key and an unknown `type` are errors (`E022`).
- `hosted` uses the login and the cloud URL of cli-contract section 1.
- `dif-db` sends `Authorization: Bearer <token>` when the environment variable `DIF_DB_TOKEN` is set. The token is never written to the config. The CLI maps the five metric kinds to dif-db's definitions and reads per-variant moments; that wire belongs to dif-db and is not part of this contract. For the same events the results must equal the connector path's.
- `connector` runs the command as section 5 says.
- Old configs with no `data_source` key work as `hosted`.

---

## 5. Custom connector protocol: `dif-connector/1`

A connector is a program that reads the organization's own data store. The CLI gives it one request. It returns per-variant counts and sums. It does no statistics.

### 5.1 How the CLI runs it

- The CLI starts `command[0]` with the other entries as arguments. It does not use a shell. The working folder is the workspace root (the folder that holds `dif/`). The environment is the CLI's own.
- The CLI writes one JSON object, the request, to stdin, then closes stdin.
- The connector writes one JSON object, the response, to stdout, and nothing else there. Stderr is free text; the CLI passes it through to its own stderr.
- One run answers one request. The CLI runs it once for each `dif results`.

Request:

```json
{
  "protocol": "dif-connector/1",
  "request": "experiment_results",
  "experiment": {
    "id": "checkout-cta-urgency",
    "control": "control",
    "variants": [
      { "id": "control", "weight": 50 },
      { "id": "variant_a", "weight": 50 }
    ]
  },
  "range": { "start": "2026-11-01T00:00:00Z", "end": "2026-12-04T09:30:00Z" },
  "metrics": [
    { "id": "completed_checkout", "kind": "conversion", "event": "completed_checkout", "filter": [], "window_days": 7 },
    { "id": "revenue", "kind": "sum", "event": "completed_checkout", "filter": [], "value": "amount", "window_days": 14 },
    { "id": "refund_rate", "kind": "ratio", "window_days": null,
      "numerator": { "event": "refund_issued", "filter": [], "value": "amount" },
      "denominator": { "event": "completed_checkout", "filter": [], "value": "amount" } }
  ]
}
```

| Field | Meaning |
|---|---|
| `protocol` | `dif-connector/1`. |
| `request` | `experiment_results`. It is the only request in version 1. |
| `experiment.id` | The experiment id that exposure events carry. |
| `experiment.variants[]` | Every variant, control first. `weight` is 0 to 100. |
| `range` | Half-open. Exposures count when `start <= ts < end`. |
| `metrics[]` | The metric files of section 1.1, primary first, with `version`, `name`, `description` and `direction` left out. `filter` is always a list (empty for none). `window_days` is an integer or `null`. `value` is absent for a count. |

### 5.2 Response

```json
{
  "protocol": "dif-connector/1",
  "variants": [
    { "id": "control", "users": 10480 },
    { "id": "variant_a", "users": 10391 }
  ],
  "contaminated_users": 12,
  "metrics": [
    { "id": "completed_checkout", "variants": [
      { "id": "control", "users_with_value": 524, "sum": 524, "sum_squares": 524 },
      { "id": "variant_a", "users_with_value": 561, "sum": 561, "sum_squares": 561 }
    ] },
    { "id": "revenue", "variants": [
      { "id": "control", "users_with_value": 524, "sum": 31964.5, "sum_squares": 2893411.25 },
      { "id": "variant_a", "users_with_value": 561, "sum": 34782.0, "sum_squares": 3200162.5 }
    ] },
    { "id": "refund_rate", "variants": [
      { "id": "control", "users_with_value": 524, "sum": 578.5, "sum_squares": 41201.75,
        "denominator_sum": 31964.5, "denominator_sum_squares": 2893411.25, "cross_sum": 39870.0 },
      { "id": "variant_a", "users_with_value": 561, "sum": 622.6, "sum_squares": 44019.5,
        "denominator_sum": 34782.0, "denominator_sum_squares": 3200162.5, "cross_sum": 42655.25 }
    ] }
  ]
}
```

| Field | Type | Meaning |
|---|---|---|
| `protocol` | string | `dif-connector/1`. |
| `variants[]` | list | One entry for each variant of the request. `users` is the number of users in the cohort (5.3). |
| `contaminated_users` | integer | Users left out because they were exposed to more than one variant. |
| `metrics[]` | list | One entry for each metric of the request, with one `variants[]` entry for each variant. |
| `…users_with_value` | integer | Cohort users whose value is not 0. For a ratio: whose denominator value is not 0. |
| `…sum` | number | Sum over cohort users of the user's value `x` (section 1.1). For a ratio, `x` is the numerator value. |
| `…sum_squares` | number | Sum of `x²`. |
| `…denominator_sum` | number | Ratio only. Sum of the user's denominator value `y`. |
| `…denominator_sum_squares` | number | Ratio only. Sum of `y²`. |
| `…cross_sum` | number | Ratio only. Sum of `x·y`. |

Every cohort user counts in the sums, with 0 for a user with no matching event. Every number is finite. A variant with no users has `users: 0` and zero sums; it is not left out. The order of entries does not matter.

The response is `connector_bad_output` when: it is not one JSON object, `protocol` is not `dif-connector/1`, a variant or a metric of the request is missing or listed twice, an id is not in the request, a required field is missing, a number is negative where it counts users or squares, a number is not finite, or `users_with_value` is above `users`.

### 5.3 The cohort

The connector must apply these rules, so that every source gives the same numbers:

1. A user is in the cohort when the user has an exposure to this experiment with `start <= ts < end`.
2. The user's variant is the variant of that exposure. `t0` is the time of the first such exposure.
3. A user with exposures to more than one variant in the range is left out of every number and counted in `contaminated_users`.
4. A user counts once, however many exposures or devices the connector can join to that user.
5. The user's value for each metric is as section 1.1 defines it, from events with `t0 <= ts < min(t0 + window_days × 24 h, end)`.

### 5.4 Exit codes

| Code | Meaning | CLI error |
|---|---|---|
| `0` | Success. The response is on stdout. | – |
| `2` | The connector cannot serve this request: a protocol version, request or metric kind it does not support. It says which on stderr. | `connector_unsupported` |
| any other | The run failed (connection, query, credentials). The reason is on stderr. | `connector_failed` |

On a non-zero exit the CLI ignores stdout.

### 5.5 Versioning

- The version is the `protocol` string. This version is `dif-connector/1`.
- Additive changes keep the version: a new optional request field, a new `request` value, a new metric kind, a new optional response field. A connector ignores request fields it does not know. It exits with 2 for a `request` or a metric `kind` it does not know. The CLI ignores response fields it does not know.
- A rename, a removal, or a change to a type or a meaning needs `dif-connector/2`. The CLI then sends the highest version it supports. A connector that does not support it exits with 2.
