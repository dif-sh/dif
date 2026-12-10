---
name: dif-connect-cloud
description: Connect a dif.sh workspace to dif analytics from the terminal. Signs the dif CLI in with a code the person approves in the browser, links or creates the dif analytics project, writes its publishable key into dif/config.yaml, shows the GitHub App install link and runs dif build. Use when the user wants to connect, link or set up dif analytics, log in or sign up to dif, send events to dif analytics, or mentions dif cloud, dif auth login, dif connect or needs_selection, or wants to claim a project that was started with no account.
---

# Connecting to dif analytics

Use this skill to connect the `dif/` workspace in this repo to a dif analytics project. At the end, `dif/config.yaml` has `mode: cloud` and the project's publishable key under `events:`, and `dif build` has put the key into the generated client.

If the person gives you a publishable key (`dif_pk_...`), do not use the steps below. Run `dif connect --key <key> --json`, then `dif build`. That path needs no login and no network.

If `dif` is not on the PATH, use `npx @dif.sh/cli` in place of `dif` in every command. Never use `npx dif`: it can run a different npm package. If `dif auth` is an unknown command, the CLI is older than v0.9.0. Tell the person to update it.

## How to read the CLI

- Add `--json` to every `dif auth` and `dif connect` command. Each prints exactly one JSON object on stdout.
- Branch on `ok` and on the `error` code. Do not branch on `message` or on the exit code number.
- In JSON mode the CLI never prompts. When it needs a choice, you ask the person.

## Step 1. Check the login

```sh
dif auth status --json
```

If `logged_in` is `true`, go to Step 4. This command makes no network call and never prints the token.

## Step 2. Start the login

```sh
dif auth login --no-wait --json
```

It returns at once. Show `verification_uri_complete` and `user_code` to the person, for example:

```
Open https://cloud.dif.sh/cli/activate?code=WDJB-MJHT
Check that the page shows the code WDJB-MJHT, then approve.
```

A person with no dif account can sign up on that page. Do not open the URL yourself. The person approves in their own browser.

If the person is at a terminal and prefers it, they can run `dif auth login` there themselves. It opens the browser and waits. Then go to Step 4.

## Step 3. Wait for the approval

```sh
dif auth login --resume --json
```

- `"status": "logged_in"`: go to Step 4. If the result has `next: "dif site claim"`, go to Step 3b first.
- `authorization_pending`: the person has not approved yet. Run the same command again. The CLI keeps the code.
- `access_denied`: the person clicked Deny. Stop and tell them.
- `expired_token`: the code expired. Stop and tell them. Start again at Step 2 only if they ask.
- `no_pending_login`: there is no login to resume. Go to Step 2.
- `service_unavailable` or `cloud_error`: the login service failed, not the person. Wait `retry_after` seconds (or one minute) and run the same command once more. If it fails again, start a new login at Step 2 once. If that fails too, stop. Tell the person the login is down, show `message` and point them to https://dif.sh/docs. Do not retry in a loop.

The command waits up to 600 seconds. If your shell stops long commands, add `--timeout 60` and repeat on `authorization_pending`.

## Step 3b. Claim an unclaimed project

If the login result has `next: "dif site claim"`, or `dif connect --json` fails with `needs_selection` and an `unclaimed` field, this folder has a project that was started with no account. Run:

```sh
dif site claim --json
```

- `ok`: run `dif connect --project <slug> --json` with the `project.slug` it returns, then go to Step 5. With no `dif/` workspace the result has no `next`: show `dashboard_url` and stop.
- `org_required`: ask the person which org, and add `--org <slug>`.
- `no_org`: show `create_url`, or tell the person to open the claim link, where they can make an org.

## Step 4. Connect the workspace

```sh
dif connect --json
```

On `ok: true`, go to Step 5. On `needs_selection` with an `unclaimed` field, go to Step 3b. On any other `needs_selection`, the response lists `orgs` and `projects`. Show them to the person and ask for one of these:

- **An existing project.** Run `dif connect --project <slug> --json`.
- **A new project.** Run `dif connect --create --json`. Add `--name <name>` for a name other than the folder name.

Add `--org <slug>` only when `orgs` has more than one entry. When `orgs` is empty, `--create` can fail with `no_org`. See the Errors table. A project whose `repo` is this repo is usually the right one, but the person decides. Do not pick for them.

## Step 5. Link the GitHub repo

If `repo.status` is `"unlinked"`, show `repo.github_install_url` to the person. Tell them that dif analytics syncs the experiment files from the repo after they install the GitHub App. Events work before the install.

Only org owners and admins can install the GitHub App for the org. A member gets `repo.github_install_url: null` and `repo.error: "install_forbidden"`, with `repo.message`. Show `repo.message`. Tell the member to ask an org owner or admin to connect GitHub from the project's Settings in dif analytics. Do not send them a link to install the app.

If `repo.status` is `"linked"`, there is nothing to do. Show `dashboard_url` in both cases.

## Step 6. Build

```sh
dif build
```

This writes the key into `dif/generated/client.ts`. `dif connect` changed only `dif/config.yaml`.

To send page views and product events, use the dif-setup-analytics skill next.

## Errors

| `error` | What to do |
|---|---|
| `not_logged_in` | Go to Step 2. |
| `token_invalid` | The login expired or was revoked. If Step 1 showed `"source": "env"`, the `dif_cli_` token in `DIF_TOKEN` is no longer valid. Ask the person to replace or unset it, and stop. Otherwise go to Step 2. |
| `forbidden` | This login cannot do that, for example create a project in that org. Tell the person and show `message`. They can pick an existing project, or ask an org owner or admin. |
| `org_not_found`, `project_not_found` | The slug is wrong. Run `dif connect --json` with no flags to get the lists again. |
| `no_org` | This login has no org, so it cannot create a project. Do not retry. Show the person `invitations`, if any, and ask them to pick one: **join** an org (an org owner or admin invites them, and they accept the invitation in dif analytics), or **create** an org at `create_url`. Then run `dif auth login` again if they changed accounts, and run `dif connect --create --json`. Or ask for a `dif_pk_…` key and run `dif connect --key <key>`. |
| `org_required` | This login can create projects in more than one org. Show `orgs` and ask the person to pick one. Run `dif connect --create --org <slug> --json`. |
| `no_unclaimed_project` | `dif site claim` found no unclaimed project for this folder. There is nothing to claim. Go to Step 4. |
| `claim_token_invalid` | The unclaimed project is gone. It was deleted after 30 days, or the token is wrong. The CLI removed its entry. Tell the person, then go to Step 4. For page views, run the dif-setup-analytics skill again; the site key changes. |
| `already_claimed` | Someone claimed the project, for example on the claim page. The CLI removed its entry. Go to Step 4 and let the person pick the project. |
| `org_not_eligible` | That org cannot hold site analytics. Tell the person and show `message`. They can pick another org with `--org <slug>`, or open the claim link and make an org there. |
| `no_workspace` | There is no `dif/` folder here. Run `dif init` first. |
| `bad_request`, `usage` (exit 2) | dif analytics or the CLI refused a value, such as a slug that is not letters, digits and `-`. Read `message`, fix the value and run again once. |
| `rate_limited` | Wait `retry_after` seconds, then try once more. |
| `service_unavailable` | dif analytics is down for a moment. Wait `retry_after` seconds (or one minute), then try once more. If it fails again, tell the person and stop. |
| `cloud_unreachable`, `cloud_error` | Tell the person and show `message`. Do not retry in a loop. |

## Rules

- Never print, ask for or write a token. The CLI keeps it in `~/.config/dif/credentials.json`.
- Never write a `dif_claim_` token or `claim_url` to a file in the repo, a commit message, a pull request or an issue. Show it only to the person. For an unclaimed project, `dashboard_url` is the same link.
- Do not run `dif auth logout` unless the person asks.
- Do not edit the `events:` block by hand. `dif connect` writes it.
- Keep `DIF_CLOUD_URL` if the person set it. It points the CLI at a local or self-hosted dif analytics.
