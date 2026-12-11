# dif CLI ↔ Cloud contract (v1)

Status: **frozen**, approved by Chris on 2026-11-05. Version: `cli-contract/1`, with the clarifications listed at the end. Target release: dif CLI v0.9.0.

This file fixes the parts that other code depends on:

- `dif` commands, flags, JSON output and exit codes, which `npx dif-init` and the dif skills call.
- `dif/config.yaml` keys that the initializer writes.
- `/v1/cli/*` Cloud routes, which the CLI calls.

Internals (storage layout, table design, UI copy) are **not** part of the contract.

## Change rule

1. Additive changes are allowed without a version bump: a new optional flag, a new JSON field, or a new `error` code on a path that already fails.
2. Any rename, removal, type change, or change to a meaning needs a new version (`cli-contract/2`). Update this file first, then tell the initializer owner, then change the code.
3. Consumers must ignore JSON fields they don't know about.

---

## 1. Shared CLI rules

**JSON mode.** `--json` is global. In JSON mode the command prints **exactly one JSON object** on stdout and nothing else. Human text and progress go to stderr. Commands never prompt in JSON mode.

**Envelope.** Every object has `ok: boolean`. A failure has `error: string`, a stable snake_case code, and can also carry a free-text `message`. Consumers branch on `error`, never on `message`.

```json
{ "ok": false, "error": "not_logged_in", "message": "run dif auth login" }
```

**Exit codes** (these match the CLI's existing behavior):

| Code | Meaning |
|---|---|
| `0` | Success. |
| `1` | The command ran and failed (validation failed, network error, server error). |
| `2` | A precondition was not met, so the command did nothing (no workspace, not logged in, needs a choice, bad usage). |

Branch on `error`, not on the exit-code number. Treat any non-zero exit as failure.

**Cloud errors common to all cloud verbs:**

| `error` | Exit | When |
|---|---|---|
| `not_logged_in` | 2 | No usable credential: no `dif_cli_` token in `DIF_TOKEN`, and no credentials file for the current cloud URL. A stored login applies only to the cloud URL that issued it. The current cloud URL is `DIF_CLOUD_URL`, or `https://cloud.dif.sh` when it is unset, so a local login does not apply without `DIF_CLOUD_URL`. |
| `token_invalid` | 2 | The server rejected the token (revoked, expired). The CLI deletes the local credential. |
| `forbidden` | 1 | The token is valid but lacks the role or scope. `message` is the server's text when it sends one. |
| `cloud_unreachable` | 1 | DNS, TLS, timeout or connection failure. |
| `cloud_error` | 1 | The server answered 5xx or returned a body the CLI can't read. |
| `service_unavailable` | 1 | The server answered `service_unavailable`, a short outage. `retry_after` (seconds) is included when sent. Try again later. |
| `rate_limited` | 1 | HTTP 429. `retry_after` (seconds) is included. |

**Environment:**

| Variable | Effect |
|---|---|
| `DIF_TOKEN` | Used only when it holds a `dif_cli_…` token; then it wins over the credentials file. Any other value (for example a `dif_pat_` read token for MCP) is ignored with a note on stderr. `dif auth logout` doesn't delete or revoke it. |
| `DIF_CLOUD_URL` | Cloud base URL. The default is `https://cloud.dif.sh`. |
| `DIF_CLAIM_TOKEN` | A `dif_claim_…` token for this folder's unclaimed project. It wins over the stored entry. For sandboxes that do not keep the config dir. |

**Local-only commands** (`init`, `new`, `validate`, `build`, `qa`, `conclude`, `scaffold-audiences`, `connect --key`) **never** make network calls and never need login. The one exception is opt-in: `dif conclude --results` reads the data source (section 9).

---

## 2. `dif init` additions

New flags (all optional):

| Flag | Value | Default |
|---|---|---|
| `--project-type` | comma list of `marketing`, `app`, `ecommerce` | none (the key is left out of config) |
| `--features` | comma list of the **enabled** features: `analytics`, `flags`, `experiments` | all three |
| `--framework` | one of `sdk`, `react`, `svelte`, `openfeature`, `flags-sdk` | Detected from `package.json` in the current folder; `sdk` when nothing matches |
| `--yes` | – | Off. Accepts the default for every prompt. Implied by `--json` or a non-TTY. |
| `--install` | – | Off. Installs the SDK packages without asking. Without it, `--yes`, `--json` and a non-TTY never install. |

Unchanged: `--surface`, `--events`, `--key`, `--force`, `--agents`, `--agents-only`. A new workspace takes its `project:` name from the `name` in `package.json` (without an `@scope/`), else the folder name. An existing config keeps its name. `--events cloud` with no `--key` is valid: the workspace is ready for Cloud but has no key yet.

Errors added: `usage` (exit 2) for an unknown value in `--project-type` or `--features`, or for an empty list.

`--framework` only picks the install step: `@dif.sh/sdk` plus the framework's adapter. Nothing is written to config. It can't be combined with `--agents-only`.

The install step runs only when `package.json` exists, and it skips packages that `dependencies` or `devDependencies` already list. The package manager comes from the lockfile (`pnpm-lock.yaml`, `yarn.lock`, `bun.lock`, `bun.lockb`, `package-lock.json`), then from `npm_config_user_agent`, else npm. When packages are still missing, `next[0]` is the install command for that manager, for example `pnpm add @dif.sh/sdk @dif.sh/svelte`. Otherwise `next` has only the two dif steps. Under `--json` the package manager's output goes to stderr. A failed install prints a warning to stderr and still exits 0, with the command in `next[0]`.

The success JSON adds three fields. `project_type` is always an array, `[]` when the flag is omitted. `features` always lists all three keys. `installed` lists the packages that this run installed, `[]` when none.

```json
{
  "ok": true,
  "already_initialized": false,
  "created": ["dif/experiments/active", "…"],
  "next": ["…"],
  "installed": [],
  "project_type": ["app", "ecommerce"],
  "features": { "analytics": true, "flags": true, "experiments": true }
}
```

## 3. `dif/config.yaml` additions

```yaml
project_type: [app, ecommerce]   # optional
features:                        # optional; a missing block or key means true
  analytics: true
  flags: true
  experiments: true
```

- The fields are additive. Old configs with no `features` block behave as all-on. `dif init` writes the `features` block only when a feature is off.
- `project_type` values outside the three listed load without error; only `dif init --project-type` rejects them.
- `dif build`: `experiments: false` leaves out experiment registrations. `flags: false` has no build effect yet, because there is no flag-only codegen. `dif validate` warns (`W005`, it does not fail) when `experiments: false` and active experiments exist.
- **Reserved:** what `analytics: false` removes from the generated client is decided separately. The key and its type are frozen now.
- The initializer may write these keys itself or through `dif init` flags. The flags are the preferred path.

---

## 4. `dif auth`

Credentials go to `$XDG_CONFIG_HOME/dif/credentials.json` (default `~/.config/dif/`) with mode `0600`. The file format is internal.

### `dif auth login`

There are three ways to run it.

**a) Interactive** (a person at a terminal, or the initializer with `stdio: inherit`). The command prints the URL and code to stderr, opens the browser (unless `--no-browser`), and polls until approval. With `--json`, it prints only the final object.

**b) Agent, step 1: `dif auth login --no-wait --json`.** It starts the device flow, stores the pending code locally, and returns at once. The agent shows the URL and code to the person.

```json
{
  "ok": true,
  "status": "pending",
  "verification_uri": "https://cloud.dif.sh/cli/activate",
  "verification_uri_complete": "https://cloud.dif.sh/cli/activate?code=WDJB-MJHT",
  "user_code": "WDJB-MJHT",
  "expires_in": 600
}
```

**c) Agent, step 2: `dif auth login --resume --json`.** It polls the stored pending code until approval, denial or expiry. Add `--timeout <seconds>` (default 600) to return earlier with `authorization_pending`, so the agent can call it again.

Success, for (a) and (c):

```json
{
  "ok": true,
  "status": "logged_in",
  "user": { "id": "uuid", "email": "dev@example.com" },
  "expires_at": "2027-02-03T00:00:00Z"
}
```

| `error` | Exit | When |
|---|---|---|
| `authorization_pending` | 2 | `--resume` hit `--timeout` before approval. The pending code is kept. |
| `access_denied` | 1 | The person clicked Deny. The pending code is cleared. |
| `expired_token` | 1 | The code expired. Start again. |
| `no_pending_login` | 2 | `--resume` ran with no stored pending code. |

When already logged in, `login` starts a new flow and replaces the credential on success.

### `dif auth status`

It never makes a network call unless you add `--verify`. It never prints the token.

```json
{ "ok": true, "logged_in": false }
```

```json
{
  "ok": true,
  "logged_in": true,
  "source": "file",
  "cloud_url": "https://cloud.dif.sh",
  "user": { "id": "uuid", "email": "dev@example.com" },
  "expires_at": "2027-02-03T00:00:00Z"
}
```

`source` is either `"file"` or `"env"`. For `"env"` without `--verify`, `user` and `expires_at` are left out, because the CLI can't know them without a network call. With `--verify`, a server rejection returns `token_invalid`.

### `dif auth logout`

It revokes the token on the server (best-effort) and deletes the local credential. A logout with no credential still succeeds.

```json
{ "ok": true, "revoked": true }
```

`revoked: false` means the server call failed or there was no credential. The local file is gone either way.

---

## 5. `dif connect` (logged-in path)

`dif connect --key dif_pk_…` is unchanged: no network, no login.

When there is no `--key`, the command needs login. It writes the project's publishable key into `dif/config.yaml` and sets `events.mode: cloud`.

| Flag | Meaning |
|---|---|
| `--org <slug>` | Org to use. Optional when the user has exactly one. |
| `--project <slug>` | Link to an existing project. |
| `--create` | Create a new project. Can't be combined with `--project`. |
| `--name <name>` | Name for `--create`. The default is `project:` in `dif/config.yaml`. |

On a TTY with none of these flags, the CLI prompts. In JSON mode or on a non-TTY, it returns `needs_selection` so that the caller can ask the person:

```json
{
  "ok": false,
  "error": "needs_selection",
  "orgs": [{ "slug": "acme", "name": "Acme" }],
  "projects": [{ "slug": "acme-shop", "name": "acme-shop", "org": "acme", "repo": "acme/shop" }]
}
```

`needs_selection` exits with 2. `projects` lists the selected org only, or every org when `--org` is missing. `repo` is `null` for a project that has no repo yet. With `--create` and several orgs, the caller must add `--org <slug>`. With no orgs, `projects` lists the projects the login can see, which can have `org: null`.

Success:

```json
{
  "ok": true,
  "project": { "slug": "acme-shop", "org": "acme", "created": true },
  "config": "dif/config.yaml",
  "mode": "cloud",
  "switched_from_custom": false,
  "dashboard_url": "https://cloud.dif.sh/acme-shop",
  "repo": { "status": "unlinked", "detected": "acme/shop", "github_install_url": "https://github.com/apps/dif-sh/installations/new?state=…" },
  "next": "dif build"
}
```

`repo.status` takes one of these values:

- `"linked"`: the project already has a repo; `github_install_url` is left out.
- `"unlinked"`: show `github_install_url` to the person. Spec sync starts after the install. `github_install_url` is `null` when the Cloud has no GitHub App configured (local or self-hosted).

`dashboard_url` is `<cloud_url>/<slug>` for an existing project too.

`repo.detected` comes from `git remote get-url origin` when it points at GitHub, and is `null` otherwise.

| `error` | Exit | When |
|---|---|---|
| `no_workspace` | 2 | No `dif/` here. This error is unchanged. |
| `org_not_found` / `project_not_found` | 2 | An unknown slug was passed. |
| `no_org` | 2 | The login has no org (`whoami` returns `orgs: []`), and there is no project to link, or the server refused `--create` because the login has no org. On a server refusal, the error keeps the server's `create_url` and `invitations`. Accept an invitation or create an org at `create_url`, then run `dif connect --create`. Projects with `org: null` can still be linked with `--project <slug>`. |
| `org_required` | 2 | The server refused `--create` with no `--org` because the login can create projects in more than one org. `orgs` lists them. Run again with `--org <slug>`. |
| `usage` | 2 | `--project` was combined with `--create`, or `--url` names a host other than the login's. |

---

## 6. Cloud routes: `/v1/cli/*`

All routes take and return JSON with `cache-control: no-store`. Errors follow the existing Cloud shape `{ "error": "<code>" }` plus an HTTP status. Authenticated routes take `Authorization: Bearer dif_cli_…`. A malformed body gives 400 `bad_request`. `user.email` can be `null`.

### `POST /v1/cli/device`
No auth. Rate-limited per IP.

```json
// request
{ "client_name": "dif", "client_version": "0.9.0", "hostname": "chris-mbp" }
// 200
{
  "device_code": "opaque",
  "user_code": "WDJB-MJHT",
  "verification_uri": "https://cloud.dif.sh/cli/activate",
  "verification_uri_complete": "https://cloud.dif.sh/cli/activate?code=WDJB-MJHT",
  "interval": 5,
  "expires_in": 600
}
```

### `POST /v1/cli/token`
No bearer auth. The device code is the credential.

```json
// request
{ "device_code": "opaque" }
// 200, sent once per approval
{ "token": "dif_cli_…", "expires_at": "…", "user": { "id": "uuid", "email": "…" } }
```

Errors (400): `authorization_pending`, `slow_down`, `access_denied`, `expired_token`. On `slow_down`, the client adds 5 seconds to its interval. A second redeem after success, or an unknown `device_code`, returns `expired_token`.

### `GET /v1/cli/whoami`
```json
{ "user": { "id": "uuid", "email": "…" }, "orgs": [{ "slug": "acme", "name": "Acme", "role": "owner" }], "expires_at": "…" }
```
Each successful authenticated call slides `expires_at` to now + 90 days.

### `GET /v1/cli/projects?org=<slug>`
`org` is optional.
```json
{ "projects": [{ "slug": "acme-shop", "name": "acme-shop", "org": "acme", "repo": "acme/shop", "role": "owner" }] }
```
`repo` is `null` for a project that has no repo yet.

### `POST /v1/cli/projects`
Scope: `project:create`. The caller must be an org owner or admin. A paid plan is **not** required; the dashboard needs one.
```json
// request
{ "org": "acme", "name": "acme-shop", "repo_full_name": "acme/shop", "project_type": ["marketing", "ecommerce"] }
// 201
{
  "slug": "acme-shop",
  "project_key": "dif_pk_live_…",
  "dashboard_url": "https://cloud.dif.sh/acme-shop",
  "repo": { "status": "unlinked", "github_install_url": "https://github.com/apps/dif-sh/installations/new?state=…" }
}
```
`repo_full_name` is optional and only a hint. The GitHub App install binds the repo; the hint does not.

`project_type` is optional: the project categories from `dif/config.yaml` (`marketing`, `app`, `ecommerce`). The CLI leaves it out when the config has none. `dif init` and `dif connect --create` both send it.

Errors: `org_not_found` (404, also for an org the caller is not in) and `forbidden` (403, a member who is not owner or admin). `repo.github_install_url` can be `null` (see section 5).

### `GET /v1/cli/projects/:slug/key`
Scope: `keys:read`. The caller must be a project member. A paid plan is not required.
```json
{ "project_key": "dif_pk_live_…", "repo": { "status": "linked" } }
```
An unlinked project returns `"repo": { "status": "unlinked", "github_install_url": "…" }`. Errors: `project_not_found` (404, also for a project the caller can't read).

### `POST /v1/cli/logout`
It revokes the calling token.
```json
{ "revoked": true }
```

### `POST /v1/cli/projects/:slug/site/setup`
Scope: `site:manage`. The caller must be a project owner or admin.
```json
// request
{ "env": "live", "allowed_origins": ["https://example.com"], "rate_limit_per_min": 6000, "replace": false }
// 200
{ "env": "live", "prefix": "0123abcd", "key": "dif_site_live_0123abcd_…", "allowed_origins": ["https://example.com"], "rate_limit_per_min": 6000, "enabled": true }
```
`env` is `live` or `test` and is required. `allowed_origins` has 1 to 32 origins, each `scheme://host[:port]` with no path and no trailing slash. A test env accepts only localhost, 127.0.0.1, `[::1]`, `*.localhost` and `*.test`. `rate_limit_per_min` is optional (1 to 60000). `replace` is optional and defaults to `false`, which adds to the stored list. `key` is the full publishable key for `env`, or `null` only when the stored key text was not kept.

### `POST /v1/cli/projects/:slug/site/install-check`
Scope: `site:manage`. It opens the 10-minute check window.
```json
// request
{ "env": "live" }
// 202
{ "env": "live", "window_ends_ms": 1764072000000 }
```

### `GET /v1/cli/projects/:slug/site/install-check?env=live`
Scope: `events:read`.
```json
{
  "env": "live",
  "prefix": "0123abcd",
  "status": "seen",
  "accepted_last_hour": 3,
  "last_accepted_ms": 1764071071000,
  "last_origin": "https://example.com",
  "pageviews_last_hour": 3,
  "refused_last_hour": { "origin": 0, "gates": 0, "rate": 0, "bad_request": 0 },
  "lines": ["3 events accepted in the last hour, last at 12:04:31, from https://example.com."]
}
```
`status` is `seen`, `unknown_key`, `unavailable` or `error`. When it is not `seen`, `accepted_last_hour` and `pageviews_last_hour` are `null`. `pageviews_last_hour` can also be `null` when `seen`. A consumer must not read `null` as zero. `last_accepted_ms` and `last_origin` are `null` when nothing was accepted.

### `GET /v1/cli/projects/:slug/events?since=24h`
Scope: `events:read`.
```json
{
  "since": "24h",
  "events": [
    { "name": "$pageview", "count": 120, "last_seen_ms": 1764068400000, "builtin": true },
    { "name": "signup_completed", "count": 4, "last_seen_ms": 1764064800000, "builtin": false }
  ]
}
```
`since` is `1h`, `24h` (default) or `7d`. One row per event name seen in the window, sorted by `count` descending, then `name`. `last_seen_ms` is the start of the latest hour bucket with a count above 0. `builtin` is `true` when the name starts with `$`. The data is live data only; test-key events are not listed. When counts cannot be read, the route answers 503 `unavailable`, never an empty list.

**Errors on the four new routes:** `{ "error": "<code>", "message": "…", "hint"?: "…" }`. The codes are `unauthenticated` (401), `missing_scope` (403), `project_not_found` (404), `not_project_manager` (403), `site_analytics_unavailable` (403), `site_not_set_up` (409), `bad_request` (400) and `unavailable` (503). The CLI accepts these and the shared auth errors below.

**Shared auth errors:** `unauthorized` (401: a missing, malformed, revoked or expired token) and `forbidden` (403). The CLI maps them to `token_invalid` and `forbidden`.

### Unclaimed projects: `/v1/cli/unclaimed`

`POST /v1/cli/unclaimed` has no auth and is rate-limited per address. The other routes take `Authorization: Bearer dif_claim_…`, except `POST /v1/cli/unclaimed/claim`, which takes `Bearer dif_cli_…` (scope `project:create`) and the claim token in the body.

Errors on these routes have the shape `{ "error": "<code>", "message": "…", "hint"?: "…" }`.

Several answers carry the `claim` object:

```json
{
  "state": "open",
  "events_used": 41,
  "events_limit": 10000,
  "ingest_until": "2026-12-17T18:04:00Z",
  "delete_after": "2027-01-09T18:04:00Z"
}
```

`claim.state` is `open`, `over_cap` or `expired`. `claim.events_used` can be `null`. A consumer must not read `null` as zero.

#### `POST /v1/cli/unclaimed`
No auth. It makes an unclaimed project and its site key. The claim token is sent once.

```json
// request
{ "env": "live", "allowed_origins": ["https://example.com"], "name": "my-app", "client_name": "dif", "client_version": "0.14.0" }
// 201
{
  "project": "u-k3j9x2m4qa",
  "name": "my-app",
  "claim_token": "dif_claim_…",
  "claim_url": "https://cloud.dif.sh/claim/dif_claim_…",
  "claim": { "state": "open", "events_used": 0, "events_limit": 10000, "ingest_until": "…", "delete_after": "…" },
  "site": { "env": "live", "prefix": "0123abcd", "key": "dif_site_live_0123abcd_…", "allowed_origins": ["https://example.com"], "rate_limit_per_min": 300, "enabled": true }
}
```

`env` and `allowed_origins` follow the rules of `POST /v1/cli/projects/:slug/site/setup`. At least one origin is required. `name` is optional: at most 64 characters from `[A-Za-z0-9 ._-]`. `client_name` is required and `client_version` is optional. The body has no hostname, no email, no repo name and no user id. `site` is the object that the logged-in setup route returns.

| Status | `error` | When |
|---|---|---|
| 400 | `bad_request` | A bad body, origin or name. `hint` names the field. |
| 403 | `site_analytics_unavailable` | Site analytics is not on for this server. |
| 429 | `rate_limited` | Too many creates from this address. `Retry-After` is set. |
| 503 | `unclaimed_unavailable` | The feature is off, or the server holds too many unclaimed projects. Use the login path. |
| 503 | `service_unavailable` | A short outage. |

#### Claim-token routes
Auth: `Authorization: Bearer dif_claim_…`. These errors apply to all four:

| Status | `error` | When |
|---|---|---|
| 401 | `claim_token_invalid` | A missing, malformed or unknown token. Also after the project was deleted. |
| 410 | `already_claimed` | The project was claimed. The answer does not name the new slug. |

`POST /v1/cli/unclaimed/site/setup`

```json
// request
{ "env": "test", "allowed_origins": ["http://localhost:5173"], "replace": false }
// 200
{ "env": "test", "prefix": "89abcdef", "key": "dif_site_test_89abcdef_…", "allowed_origins": ["http://localhost:5173"], "rate_limit_per_min": 300, "enabled": true,
  "claim": { … } }
```

The rules and errors are those of `POST /v1/cli/projects/:slug/site/setup`, with two differences: `rate_limit_per_min` is not accepted (400 `bad_request`, hint `rate_limit_per_min`), and no role check runs.

`POST /v1/cli/unclaimed/site/install-check` takes `{ "env": "live" }` and answers 202 `{ "env", "window_ends_ms" }`.

`GET /v1/cli/unclaimed/site/install-check?env=live` answers 200 with the install-check object of the logged-in route plus `claim`. Errors: `site_not_set_up` (409) and `bad_request` (400).

`GET /v1/cli/unclaimed/preview` gives the read-only numbers for the claim page. The CLI does not call it.

```json
{
  "project": "u-k3j9x2m4qa",
  "name": "my-app",
  "claim": { … },
  "as_of_ms": 1765389871000,
  "pageviews": { "last_hour": 3, "last_24h": 41, "last_7d": 120 },
  "by_day": [{ "day": "2026-12-04", "pageviews": 0 }, { "day": "2026-12-10", "pageviews": 41 }],
  "top_pages": [{ "path": "/", "pageviews": 30 }, { "path": "/pricing", "pageviews": 8 }],
  "events": [{ "name": "$pageview", "count": 120, "last_seen_ms": 1765389600000, "builtin": true }],
  "last_origin": "https://example.com"
}
```

The data is live data only. `by_day` has 7 rows, in UTC. A part that cannot be read is `null`, never zero. When nothing can be read, the route answers 503 `service_unavailable`.

#### `POST /v1/cli/unclaimed/claim`
Auth: `Authorization: Bearer dif_cli_…`, scope `project:create`. It moves the project into an org. The claim token stops working.

```json
// request
{ "claim_token": "dif_claim_…", "org": "acme", "name": "my-app" }
// 200
{
  "slug": "my-app",
  "name": "my-app",
  "org": { "slug": "acme", "name": "Acme" },
  "dashboard_url": "https://cloud.dif.sh/my-app",
  "project_key": "dif_pk_live_…",
  "repo": { "status": "unlinked", "github_install_url": "…" }
}
```

`org` and `name` are optional. With no `org`, the server uses the caller's only org.

| Status | `error` | When |
|---|---|---|
| 401 | `unauthorized` | A bad `dif_cli_` token. |
| 403 | `forbidden` | A missing scope, or the caller may not create projects in the org. |
| 400 | `bad_request` | A bad body. |
| 404 | `claim_token_invalid` | An unknown claim token. |
| 410 | `already_claimed` | The project was claimed before. |
| 404 | `org_not_found` | Also for an org the caller is not in. |
| 400 | `org_required` | The caller can create projects in several orgs. The body has `orgs`. |
| 409 | `no_org` | The caller has no org. The body has `create_url` and `invitations`. |
| 409 | `org_not_eligible` | The org cannot hold site analytics. |

---

## 7. Recipe: the "Connect to dif analytics" step in skills and the initializer

1. `dif auth status --json`. If `logged_in` is true, go to step 4.
2. `dif auth login --no-wait --json`. Show `verification_uri_complete` and `user_code` to the person.
3. `dif auth login --resume --json`. On `authorization_pending`, call it again. On `access_denied` or `expired_token`, stop and tell the person.
4. `dif connect --json`. On `needs_selection`, ask the person to pick a project or to create one, then run it again with `--project <slug>`, or `--create` (add `--org <slug>` when `orgs` lists more than one).
5. If `repo.status` is `"unlinked"`, show `github_install_url`.
6. `dif build`.

The initializer can skip steps 2–3 and run `dif auth login` interactively with `stdio: inherit`.

To start with no account, see section 10.

---

## 8. `dif site` and `dif events`

These are cloud verbs. `dif events` needs a login and a `dif/` workspace. `dif site` needs no workspace. `dif site setup` and `dif site check` need a login, or an unclaimed project for this folder (section 10). Each prints one JSON object with `--json` (section 1).

**Project slug.** `--project <slug>`, else the project whose `repo` matches the git remote, else the only project the login can see, else `needs_selection` (exit 2, same shape as section 5). Outside a `dif/` workspace, `dif site` takes only `--project <slug>`; without it, the result is `needs_selection` with the login's projects, even when there is one.

### `dif site setup --env <live|test> --origin <origin>… [--rate-limit <n>] [--replace] [--project <slug>] [--unclaimed]`
`--origin` repeats, with at most 32 values. The CLI checks each origin before any request. Output is the route object plus `ok` and `project`. `key` is the full publishable key for `env`, or `null` for old keys whose text was not kept. In human mode the CLI prints it after the ✓ line. It never writes the key to a file.
```json
{ "ok": true, "project": "acme", "env": "live", "prefix": "0123abcd", "key": "dif_site_live_0123abcd_…", "allowed_origins": ["https://example.com"], "rate_limit_per_min": 6000, "enabled": true }
```

### `dif site check --env <live|test> [--wait <seconds>] [--project <slug>]`
It opens the check window, then reads the result. With `--wait`, it polls every 10 seconds until events arrive or the time ends. Output is the install-check object plus `ok`, `project` and `dashboard_url`. `null` counts stay `null`. If no events arrive before `--wait` ends, it still exits 0. Read `status` and the counts; the exit code does not say whether events arrived.

### `dif events [--since <1h|24h|7d>] [--plan] [--project <slug>]`
`--since` defaults to `24h`. Output has `ok`, `project`, `since` and `events`, with rows as the route sends them.
```json
{ "ok": true, "project": "acme", "since": "24h", "events": [{ "name": "$pageview", "count": 120, "last_seen_ms": 1764068400000, "builtin": true }] }
```
With `--plan`, the CLI compares against `dif/tracking-plan.yaml`:
- Each row gets `in_plan: boolean`.
- Each planned name with no row is added at the end, in plan order: `{ "name", "count": 0, "last_seen_ms": null, "builtin": false, "in_plan": true }`.
- `missing` lists the planned names with count 0.

### Exit codes and errors
Exit 0 is success. Exit 2 is a usage or setup error. Exit 1 is a Cloud refusal or failure.

| `error` | Exit | When |
|---|---|---|
| `no_workspace` | 2 | `dif events` only: no `dif/` here. |
| `not_logged_in` | 2 | No login. Run `dif auth login`. |
| `token_invalid` | 2 | The token expired or was revoked. |
| `needs_selection` | 2 | The project slug is unclear. Pass `--project`. |
| `usage` | 2 | A bad `--origin`, too many origins, or a `--project` slug that is not letters, digits and `-`. |
| `no_tracking_plan` | 2 | `--plan`, and `dif/tracking-plan.yaml` does not exist or is not valid. |
| `missing_scope` | 2 | The token predates the new scopes. Run `dif auth login` again. |
| `project_not_found` | 2 | No project with that slug for this login. |
| `bad_request` | 2 | Cloud refused the request. |
| `forbidden` | 1 | The token lacks the role or scope. |
| `rate_limited` | 1 | Too many requests. Wait `retry_after` seconds. |
| `cloud_unreachable` | 1 | The network call failed. This never means zero events. |
| `not_project_manager` | 1 | Only a project owner or admin can change site settings. |
| `site_analytics_unavailable` | 1 | Site analytics is not on for this project. |
| `site_not_set_up` | 1 | No site key for this env. Run `dif site setup`. |
| `cloud_error` | 1 | Cloud answered 503 `unavailable`. This never means zero events. |

The six new Cloud error codes are `missing_scope`, `not_project_manager`, `site_analytics_unavailable`, `project_not_found`, `bad_request` and `site_not_set_up`. The CLI also maps `unauthorized` and `forbidden` as before.

---

## 9. dif analytics additions

[analytics-contract.md](analytics-contract.md) holds the full text. All of it is additive under Change rule 1:

- New files: `dif/metrics/<id>.yaml`, `dif/goals.yaml`, `dif/observations/<YYYY-MM-DD>-<slug>.md`, each with `version: 1`.
- An experiment's `metrics.primary` and `metrics.guardrails` are metric ids. They stay plain strings.
- New `dif validate` codes: `E014` to `E022`, `W007` to `W009`.
- New optional config key: `data_source` (`hosted`, `dif-db` or `connector`). A config without it reads from hosted dif analytics.
- New command: `dif results <experiment> [--from <date>] [--to <date>] [--project <slug>]`, with its JSON object and error codes.
- New optional flags: `dif conclude --results` and `--results-file <path>`. They write a `results:` block into the experiment's front matter. `dif conclude --json` adds `results_written`. Without the flags `dif conclude` does not change.
- New route: `GET /v1/cli/projects/:slug/experiments/:id/results`.
- New protocol for custom connectors: `dif-connector/1`.

---

## 10. Unclaimed projects

`dif site setup --unclaimed` with no login makes an unclaimed project: no account, no org. It takes events for 7 days or 10,000 events, whichever comes first, and is deleted after 30 days unless someone claims it. The CLI keeps its claim token in `$XDG_CONFIG_HOME/dif/unclaimed.json` (mode `0600`, format internal), per cloud URL and folder. The folder is the dif workspace root, else the git top level, else the current folder.

While an entry matches the folder, `dif site setup` and `dif site check` use it, with or without a login, unless `--project` is given. With a login and no entry, `--unclaimed` does nothing.

On a terminal, outside JSON mode, `dif site setup` with no login and no `--unclaimed` asks whether to continue with no account or to sign in. In JSON mode and off a terminal it asks nothing and returns `not_logged_in`, with `choices`: the two commands that answer the question.

```json
{
  "ok": false,
  "error": "not_logged_in",
  "message": "run dif auth login, or start with no account: dif site setup --unclaimed",
  "choices": [
    { "id": "unclaimed", "command": "dif site setup --env live --origin https://example.com --unclaimed", "why": "Continue with no account. Claim the project later." },
    { "id": "login", "command": "dif auth login", "why": "Sign in or create an account now, then run the same command again." }
  ]
}
```

"On a terminal" means that stdin and stderr are terminals. The question is written to stderr. The first answer does what `--unclaimed` does. The second answer runs the login of `dif auth login`, then the logged-in path with the same flags. A cancelled question returns `not_logged_in` and makes nothing.

`choices` is present only on this failure of `dif site setup`. Each `command` repeats the flags of the failed call. With `--rate-limit` nothing is asked and only the `login` entry is present: an unclaimed project takes no rate limit. `dif site check` and `dif site claim` never ask.

Their JSON adds `unclaimed: true`, `claim` and `claim_url`; `dif site setup` also adds `created`. `created` is `false` when the entry was there before. For an unclaimed project `dashboard_url` equals `claim_url`. With `DIF_CLAIM_TOKEN` and no stored entry, `project` is `null`. `claim_url` is a secret until the claim: show it to the person, and never write it to a file in the repo, a commit, a pull request or an issue.

```json
{
  "ok": true,
  "project": "u-k3j9x2m4qa",
  "env": "live", "prefix": "0123abcd", "key": "dif_site_live_0123abcd_…",
  "allowed_origins": ["https://example.com"], "rate_limit_per_min": 300, "enabled": true,
  "unclaimed": true,
  "created": true,
  "claim": { "state": "open", "events_used": 0, "events_limit": 10000, "ingest_until": "2026-12-17T18:04:00Z", "delete_after": "2027-01-09T18:04:00Z" },
  "claim_url": "https://cloud.dif.sh/claim/dif_claim_…"
}
```

`dif site claim [--org <slug>] [--name <name>]` needs a login. It moves the project into the org and prints `project`, `dashboard_url`, `repo` and, in a workspace, `next`. It does not write `dif/config.yaml`; `dif connect --project <slug>` does that.

```json
{
  "ok": true,
  "project": { "slug": "my-app", "name": "my-app", "org": "acme" },
  "dashboard_url": "https://cloud.dif.sh/my-app",
  "repo": { "status": "unlinked", "github_install_url": "…" },
  "next": "dif connect --project my-app"
}
```

`dif auth login` and `dif connect` never claim a project. When an entry matches the folder, the `dif auth login` success object adds `"next": "dif site claim"`, and the `needs_selection` failure of `dif connect` adds `"unclaimed": { "project": "u-…" }`.

`dif events`, `dif results` and `dif connect` still need a login.

| `error` | Exit | Where | When |
|---|---|---|---|
| `unclaimed_unavailable` | 1 | `site setup --unclaimed` | The server has the feature off, or holds too many unclaimed projects. Use `dif auth login`. |
| `rate_limited` | 1 | `site setup --unclaimed` | Too many new projects from this address. `retry_after` is set. Or use `dif auth login`. |
| `claim_token_invalid` | 2 | `site setup`, `site check`, `site claim` | The server does not know the token. The project was deleted after 30 days, or the token is wrong. The CLI removes the entry. Run `dif site setup --unclaimed` again; the site key changes. |
| `already_claimed` | 2 | `site setup`, `site check`, `site claim` | The project was claimed. The CLI removes the entry. Run `dif auth login`. With a login, `site setup` and `site check` go on as for a logged-in call. |
| `no_unclaimed_project` | 2 | `site claim` | No entry for this folder and no `DIF_CLAIM_TOKEN`. |
| `org_not_eligible` | 1 | `site claim` | The org cannot hold site analytics. |
| `not_logged_in`, `token_invalid`, `no_org`, `org_required`, `org_not_found`, `forbidden` | as in section 5 | `site claim` | Same meaning as for `dif connect --create`. `no_org` keeps `create_url` and `invitations`. |
| `usage` | 2 | `site setup` | `--unclaimed` with `--project`; `--rate-limit` on an unclaimed project. |

---

## Clarifications (2026-11-05, after the build)

These tighten cases that v1 left open. None of them changes a name, a type or a documented meaning, so the version stays `cli-contract/1`.

- `DIF_TOKEN` is used only for `dif_cli_` tokens (section 1).
- A stored login applies only to the cloud URL that issued it, and the default is `https://cloud.dif.sh` (section 1).
- On the logged-in path, `--url` must match the login host (section 5).
- `project_type: []` when omitted; `features` written to config only when a feature is off; unknown `project_type` strings load (sections 2–3).
- `dif build` effect per feature is spelled out (section 3).
- `dif auth status` with `source: "env"` omits `user` and `expires_at` without `--verify` (section 4).
- `repo` can be `null`, `github_install_url` can be `null`, `--create` with several orgs needs `--org` (sections 5–7).
- No paid plan is needed to create a project or read its key. Additive errors: `bad_request`, `project_not_found` on the key route (section 6).
- 2026-11-25: `dif site setup`, `dif site check` and `dif events`, the four `/v1/cli/projects/:slug/…` routes, and six new error codes are additive under Change rule 1 (sections 6 and 8).
- 2026-11-25: `dif site` works with no `dif/` workspace. It no longer returns `no_workspace` (section 8).
- 2026-12-04: `dif site check` adds `dashboard_url`. It is additive under Change rule 1 (section 8).
- 2026-12-04: the dif analytics additions of section 9 are additive under Change rule 1. `dif conclude` makes a network call only with the new `--results` flag (sections 1 and 9).
- 2026-12-10: unclaimed projects (section 10), `--unclaimed`, `dif site claim`, `DIF_CLAIM_TOKEN`, the `/v1/cli/unclaimed` routes and their error codes are additive under Change rule 1. Without `--unclaimed`, a call with no login still returns `not_logged_in`.
- 2026-12-11: on a terminal, outside JSON mode, `dif site setup` with no login and no `--unclaimed` asks how to start. Section 1 rules out prompts in JSON mode only. The `choices` field on its `not_logged_in` failure is additive under Change rule 1. With `--json` or off a terminal the call still returns `not_logged_in`, exit 2, and makes nothing (section 10).
- 2026-12-11: the examples of `dif site setup` and its route show a `dif_site_` key, as the server has made them since 2026-11-25. A site key made before then starts `dif_pk_` and stays valid. A consumer must not branch on the head of `key` (sections 6 and 8).
