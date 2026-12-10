# Working with dif.sh in this repo

This project uses dif analytics ([dif.sh](https://dif.sh)): analytics first, then feature flags and experiments as code. Experiments live as `.md` files under `dif/experiments/`, and a Rust CLI compiles them into a typed TypeScript artifact (`dif/generated/client.ts`) the app imports at render time.

**Claude Code users:** the `.claude/skills/dif-*` skills contain the deep workflow guidance: `dif-setup-analytics`, `dif-author-experiment`, `dif-conclude-experiment`, `dif-triage-experiments`, `dif-generate-surfaces`, `dif-record-observation` and `dif-connect-cloud`. This file is the short orientation; the skills are loaded on demand when you draft, conclude or triage an experiment, or set up analytics.

Page views need no dif account. Do not ask for a login before `dif site check` shows numbers.

## Start with analytics

dif analytics is how this repo measures what ships. Add it and read it before you touch flags or experiments.

1. **Add analytics.** Install the site script or the SDK, plan the events and send them with `dif.track()`. List each event in `dif/tracking-plan.yaml`. Use the `dif-setup-analytics` skill. Run `dif site setup`, then `dif site check` and `dif events` to prove events arrive.
2. **Read results.** `dif results <experiment> --json` gives lift, interval, sample size and a verdict for each metric. `dif events` shows raw events. Read results before you ramp, conclude or write a Decision.
3. **Then use flags and experiments.** Everything below is about those.

## Runtime install

The generated `dif/generated/client.ts` imports `@dif.sh/sdk` — install it in the app:

```
npm install @dif.sh/sdk
```

`@dif.sh/sdk` has zero dependencies. `@dif.sh/react` and `@dif.sh/svelte` are optional framework adapters; add one only if you use those bindings.

The CLI (`@dif.sh/cli`, or the standalone binary) and the SDK are separate packages — installing one doesn't install the other.

`dif/generated/` is gitignored, so CI and deploy builds must run `dif build` before the app build. The common pattern is a `"prebuild": "dif build"` script in `package.json`.

## File layout

```
dif/experiments/active/<id>.md              drafts + running experiments
dif/experiments/concluded/<YYYY-MM>-<id>.md archived; renamed by `dif conclude`
dif/surfaces/<surface>.md                   one per surface; owns the Learnings log
dif/audiences/<attr>.ts                     one resolver per declared audience attribute
dif/config.yaml                             project config (audience attrs, bucketing, events)
dif/tracking-plan.yaml                      the events the app sends
dif/metrics/<id>.yaml                       metric definitions experiments refer to
dif/goals.yaml                              targets for metrics
dif/observations/<YYYY-MM-DD>-<slug>.md    dated notes on what the data showed
dif/generated/                              gitignored; output of `dif build`
dif/context.json                            agent-facing summary of active experiments
```

## The verbs

| Verb | What it does |
|---|---|
| `dif init` | Scaffold the convention. Done once per repo. Add `--key <dif_pk_…>` to connect to dif analytics at the same time. |
| `dif connect --key <dif_pk_…>` | Point an existing workspace at dif analytics: writes the publishable key + cloud mode into `dif/config.yaml`. Re-run `dif build` after. Without `--key` it uses the `dif auth login` session to link or create the project; the `dif-connect-cloud` skill runs that flow. |
| `dif new <id> --surface <name>` | Draft `dif/experiments/active/<id>.md`. Embeds the surface's last 3 learnings as an HTML comment in the Brief. |
| `dif validate` | Schema, weights, audience, exclusion checks. Exit 1 on any error. |
| `dif build` | Compile to `dif/generated/client.ts` + `dif/context.json`. Runs validate first. |
| `dif results <experiment> [--json]` | Read lift, interval, sample size and verdict from dif analytics. |
| `dif qa --user <id>` | Trace a user's assignment chain (debugging). |
| `dif conclude <id> --decision "<text>"` | One step: move to `concluded/`, fill the Decision block, append one line to the surface's Learnings log. |
| `dif site setup` | Turn on site analytics for an environment and allow origins. The `dif-setup-analytics` skill runs this flow. |
| `dif site setup --env live --origin <origin> --unclaimed` | Turn on page views with no account. Prints the site key and a claim link. |
| `dif site check` | Check that site events arrive in dif analytics. |
| `dif site claim` | After `dif auth login`, move the unclaimed project into your org. |
| `dif events` | List events received by dif analytics, to check that tracked events arrive. |

Plus `dif scaffold-audiences` to pull in starter audience resolvers into an existing project.

## Validation error codes

`dif validate` collects all errors before exiting (not fail-fast). Errors abort the build; warnings don't.

- **E001** — Frontmatter YAML invalid or required field missing.
- **E003** — `owner` is not a valid email.
- **E004** — `surface` does not exist under `dif/surfaces/`.
- **E005** — Variant weights don't sum to 100.
- **E006** — Audience attribute not declared in `dif/config.yaml`.
- **E007** — Exclusion conflict: two active experiments on the same surface, no shared `exclusion_group`, audiences not provably disjoint.
- **E008** — Declared audience attribute missing its `dif/audiences/<name>.ts` resolver.
- **E009** — Duplicate experiment id across `experiments/active/` and `experiments/concluded/`.
- **E010** — Duplicate variant id within one experiment.
- **E011** — `dif/tracking-plan.yaml` invalid YAML or schema.
- **E012** — Bad event name in the tracking plan (empty, over 128 bytes, leading `$`, whitespace or control characters).
- **E013** — Duplicate event name in the tracking plan.
- **E014** — Metric file `dif/metrics/<id>.yaml` does not parse.
- **E015** — Metric id breaks the id rule or is not the file name.
- **E016** — Metric key does not fit its kind, or a value is out of range.
- **E017** — Experiment metric has no `dif/metrics/<id>.yaml`, and other metric files exist.
- **E018** — `dif/goals.yaml` does not parse.
- **E019** — Goal is not valid (id, metric, conversion metric, owner).
- **E020** — Observation in `dif/observations/` is not valid.
- **E021** — Observation refers to a metric, surface or experiment that does not exist.
- **W001** — Call site references an experiment that isn't active (warning). The scan skips hidden and gitignored paths. Add more globs to `build.ignore` in `dif/config.yaml`.
- **W002** — Audience file has no matching entry in `audience_attributes` (warning).
- **W003** — Legacy `exposure:` block in `dif/config.yaml`, superseded by `events:` (warning).
- **W004** — Active experiment file's `status:` isn't `active` (warning).
- **W005** — Active experiment while `features.experiments` is false in `dif/config.yaml` (warning).
- **W006** — Experiment metric not in `dif/tracking-plan.yaml` (warning; only when the file exists). A metric name that fails the E012 rule cannot be planned; its help says so and the warning is expected.
- **W007** — Experiment metric has no `dif/metrics/<id>.yaml`, and no metric file exists (warning).
- **W008** — Metric event not in `dif/tracking-plan.yaml` (warning; only when the file exists).
- **W009** — Metric `value` or filter key not in the planned event's `props` (warning).

## Before drafting an experiment

1. Read `dif/context.json` to see what experiments are running and on which surface. If it doesn't exist this is a fresh repo — run `dif build` once, or read `dif/experiments/active/*.md` directly.
2. Read `dif/surfaces/<your-surface>.md` — the `## Learnings` log shows what's already been concluded. Build on those findings; don't re-test something already answered.

A good experiment has: a one-sentence falsifiable hypothesis, named variants with weights summing to 100, a primary metric, and (usually) an audience scope.

## Concluding an experiment

The `--decision` you pass to `dif conclude` becomes the next line in the surface's `## Learnings` log, which `dif new` embeds into every future draft on the same surface. Write it like the next person reads it cold: one signed-and-dated outcome line.

Good: `"Shipped variant_a. +2.1% completed_checkout (95% CI +0.8% to +3.4%), p=0.004 over 14d. Guardrails: refund_rate clean."`
Bad: `"Inconclusive."`

## Where to go deeper

- `.claude/skills/dif-setup-analytics/`: install dif site analytics or SDK page views, plan and add events, and check that they arrive.
- `.claude/skills/dif-author-experiment/`: full authoring workflow + references (frontmatter schema, every validation error with its fix, audience grammar).
- `.claude/skills/dif-conclude-experiment/`: get the result from dif analytics, check the verdict, and write a Decision that becomes a useful Learning.
- `.claude/skills/dif-triage-experiments/`: review every active experiment in the dif analytics overview, then ramp, turn off or conclude the ones that need action, with one PR per experiment in autonomous mode.
- `.claude/skills/dif-record-observation/`: write a dated observation about the data to `dif/observations/`, link the experiments or metrics it concerns, and run `dif validate`.
- `.claude/skills/dif-connect-cloud/`: sign the CLI in to dif analytics, link or create the project, write its publishable key, then `dif build`.
- `.claude/skills/dif-generate-surfaces/`: for fresh repos, read the app and propose the initial set of surfaces. Useful right after `dif init`, or when `dif new --surface X` fails because X doesn't exist yet.
- https://dif.sh/docs/mcp/: connect dif analytics with a read token, over MCP or as `DIF_TOKEN` for REST. The triage skill needs one of them.
- https://dif.sh/docs: full documentation.
