# dif validate error codes

`dif validate` collects all errors before exiting (not fail-fast), so one run shows the full picture. Errors abort the build; warnings don't. Codes E001 / E003-E021 are errors; W001-W009 are warnings.

(There is intentionally no E002 — it was reserved during design and never used. The gap is preserved so existing codes don't renumber.)

## Errors

### E001 — Frontmatter invalid or required field missing

The YAML doesn't parse, or a required field is missing. The required set is: `id`, `status`, `owner`, `surface`, `hypothesis`, `variants`, `metrics`, `created`.

**Fix:** open the file at the line reported. Ensure the frontmatter is a valid YAML block between two `---` fences and every required field is set with the right type. `dif new` always writes a correct stub — copy from a fresh `dif new ... --surface ...` if you're stuck.

### E003 — owner is not a valid email

The email regex is permissive (one `@`, at least one `.` after it). Catches typos and unset values, not RFC edge cases.

**Fix:** set `owner:` to `name@example.com` form. `dif new --owner <email>` lets you supply it on the command line; `git config user.email <email>` is the persistent fix.

### E004 — surface does not exist

The experiment's `surface:` field doesn't match any `dif/surfaces/<name>.md`.

**Fix:** create `dif/surfaces/<name>.md` (the stub `dif init` emits is a usable template), or fix the `surface:` value to an existing one. `dif new --surface <name>` only allows existing surfaces, so this typically arises from hand-editing.

### E005 — variant weights don't sum to 100

The runtime bucketing math depends on the weights summing to exactly 100. `dif` refuses to compile otherwise.

**Fix:** distribute weights so they total 100. Common shapes: `50/50`, `80/10/10`, `70/15/15`, `25/25/25/25`. The error message tells you the actual sum, which usually makes the off-by-N obvious.

### E006 — audience attribute not declared

You used an attribute in an `audience:` predicate that isn't in `dif/config.yaml`'s `audience_attributes` list.

**Fix:** add the attribute to `audience_attributes:` (with a `name` and `type`), or remove the predicate. There is intentionally no inline DSL — every attribute is a closed-set declaration with a paired resolver file. After declaring, also create the matching `dif/audiences/<name>.ts` (or you'll trip E008 next).

### E007 — exclusion conflict

Two active experiments target the same surface, don't share an `exclusion_group`, and their audiences are not provably disjoint. The runtime has no basis for picking one when a user matches both, and dif wants that decision explicit in the files, not implicit in load order.

**Fix:** pick one of three:
1. Add the same `exclusion_group: <key>` to both. The runtime picks the earlier `created:` date per user.
2. Narrow one of the audiences so they're provably disjoint. E.g. one experiment has `include: [country: US]`, the other has `include: [country: UK]` — dif can prove these don't overlap.
3. Change one experiment's `surface:` so they're not competing for the same render site.

The disjointness check is conservative (scalar equality + list membership only), so two audiences might be effectively disjoint by your reasoning but not provably so by dif's. In that case, use option 1.

### E008 — declared audience attribute is missing its resolver

You declared `name: <attr>` in `audience_attributes` but `dif/audiences/<attr>.ts` doesn't exist.

**Fix:** create `dif/audiences/<attr>.ts` exporting a default `resolve()` function returning the user's value (or `null` for fail-closed during SSR). Run `dif scaffold-audiences` to pull in the starter `locale.ts` / `device_type.ts` if those are the ones missing.

### E009 — duplicate experiment id

Two files under `experiments/active/` and/or `experiments/concluded/` declare the same `id:`. The message names the id and the file it was first declared in.

**Fix:** ids must be unique across `active/` and `concluded/`; `dif conclude` archives by id and duplicate ids overwrite each other. Give one of the files a unique `id:` (and rename the file to match, by convention).

### E010 — duplicate variant id

Two variants inside the same experiment declare the same `id:`. The message reports the variant id and how many times it appears.

**Fix:** duplicate variant ids silently bucket everyone into the first occurrence. Give each variant a unique `id:`.

### E011 — tracking plan does not parse

`dif/tracking-plan.yaml` is not valid YAML, or does not match the schema (an `events:` list of `name`, `kind`, optional `where` and `props`).

**Fix:** correct the YAML. `kind` must be `product` or `marketing`. Unknown keys are rejected.

### E012 — tracking plan event name is invalid

An event `name` in `dif/tracking-plan.yaml` is empty, longer than 128 bytes, starts with `$`, or contains whitespace or a control character.

**Fix:** rename the event to 1-128 bytes with no leading `$` and no whitespace or control characters.

### E013 — tracking plan event name is duplicated

Two events in `dif/tracking-plan.yaml` share the same `name`.

**Fix:** keep one entry per event name.

### E014 — metric file does not parse

A `dif/metrics/<id>.yaml` file has bad YAML, an unknown key, a missing required key (`version`, `id`, `kind`, `direction`), a wrong type, an unknown `kind` or `direction`, or a `version` that is not `1`.

**Fix:** open the file at the line reported. `kind` is `count`, `unique_users`, `sum`, `conversion` or `ratio`. `direction` is `increase` or `decrease`.

### E015 — metric id is not valid

The metric `id` does not match `^[a-z][a-z0-9_-]{0,63}$`, or it is not equal to the file name without `.yaml`.

**Fix:** make `id` and the file name the same lowercase id.

### E016 — metric key does not fit its kind

A key is missing for the kind, is not allowed on the kind, or has a value out of range. Examples: `sum` with no `value`; `conversion` with no `window_days`; `window_days` not 1 to 90; `window_days` on `unique_users`; `numerator` on `count`; `event` on `ratio`; an empty `filter` list; a filter entry with two keys or a mapping value; an `event` that breaks the tracking plan name rule (a leading `$` is allowed).

**Fix:** follow the message. Each kind uses only its own keys.

### E017 — experiment metric has no file

A draft or active experiment names a primary or guardrail metric with no `dif/metrics/<id>.yaml`, and the workspace has at least one metric file. With no metric file at all, the same case is W007.

**Fix:** create `dif/metrics/<id>.yaml`, or use the id of a metric that has a file.

### E018 — goals file does not parse

`dif/goals.yaml` has bad YAML, an unknown key, a missing required key, a wrong type, an unknown `period` (use `day`, `week` or `month`), a target that is not finite, or a `version` that is not `1`.

**Fix:** open the file at the line reported.

### E019 — goal is not valid

A goal id breaks the id rule or is used twice, its metric has no file, its metric is a `conversion`, or its `owner` is not an email.

**Fix:** follow the message. A goal cannot use a `conversion` metric.

### E020 — observation is not valid

A `dif/observations/*.md` file name is not `<YYYY-MM-DD>-<slug>.md`, the front matter does not parse or has an unknown or missing key, `version` is not `1`, `date` is not the file name's date, `title` is empty or more than one line, `period.start` is after `period.end`, or the body is empty.

**Fix:** follow the message.

### E021 — observation refers to something that does not exist

An observation lists a metric with no file, a surface with no file, or an experiment that is not in `experiments/active/` or `experiments/concluded/`.

**Fix:** fix the id, or remove it from the list.

## Warnings (non-fatal)

### W001 — orphan ref

A `dif("<id>", ...)` call site in source code references an experiment that isn't active. Often the experiment was concluded or renamed but the call site stayed.

**Fix:** create or activate the experiment, or remove the call site.

### W002 — orphan audience file

`dif/audiences/<name>.ts` exists but `audience_attributes` doesn't declare it. Could be an in-progress draft or a forgotten cleanup.

**Fix:** add the declaration to `dif/config.yaml`, or delete the file if it's no longer used.

### W003 — legacy `exposure:` block

`dif/config.yaml` still has an `exposure:` block. Event delivery is configured by `events:` now (`mode: cloud` or `mode: custom`); the old `exposure:` key is ignored and the workspace defaults to cloud.

**Fix:** replace `exposure:` with an `events:` block. See [/docs/events](https://dif.sh/docs/events/).

### W004 — active experiment status isn't `active`

A file under `experiments/active/` has `status:` set to something other than `active`.

**Fix** depends on which status it is:
- `status: draft` — message: "status is `draft` — `dif build` will skip this experiment." Set `status: active` when it's ready to run.
- `status: concluded` (or any other non-`active` value) — message: "status is `concluded` but the file is under experiments/active/." Run `dif conclude <id>` to archive it properly.

### W005 — active experiment while experiments are off

`dif/config.yaml` has `features.experiments: false`, but an experiment under `experiments/active/` has `status: active`. `dif build` leaves its registration out of the generated client.

**Fix:** set `features.experiments: true`, or run `dif conclude <id>`.

### W006 — experiment metric not in the tracking plan

An experiment under `experiments/active/` with status `draft` or `active` names a primary or guardrail metric that is not in `dif/tracking-plan.yaml`. It only runs when that file exists. Concluded experiments are not checked.

**Fix:** add the event to `dif/tracking-plan.yaml` with the `dif.track()` call that sends it, or fix the spelling. The name must match exactly.

If the metric name fails the E012 rule (whitespace, control characters, a leading `$`, or over 128 bytes), it cannot go in the plan. The help says so, and the warning stays while the experiment uses that name. It does not stop `dif build`. Do not edit the experiment to silence it.

The warning applies only to a metric with no `dif/metrics/<id>.yaml`. A metric with a file is checked through its own `event` (W008).

### W007 — experiment metric has no file

A draft or active experiment names a metric with no `dif/metrics/<id>.yaml`, and the workspace has no metric file. Workspaces from before metric files see this warning. The first metric file makes it E017.

**Fix:** create `dif/metrics/<id>.yaml` for each metric the experiment uses.

### W008 — metric event not in the tracking plan

A metric's `event` (or a ratio part's) is not in `dif/tracking-plan.yaml` and does not start with `$`. It only runs when that file exists.

**Fix:** add the event to the plan, or fix the spelling.

### W009 — metric property not in the event's props

A metric's `value` or a filter key is not in the `props` of its planned event. It only runs when the event is in the plan and lists `props`.

**Fix:** add the property to the event's `props`, or fix the spelling.
