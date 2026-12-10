# create-dif

Add [dif.sh](https://www.dif.sh) to an existing app. Run it in your app's folder, next to `package.json`:

```bash
npm create dif@latest
```

Or `pnpm create dif`, `yarn create dif`, or `bun create dif`.

It installs `@dif.sh/cli` as a dev dependency with your package manager, then runs `dif init`. `dif init` asks what
you want to use, writes the `dif/` workspace, and installs the SDK package for your framework.

Arguments after `--` go to `dif init`:

```bash
npm create dif@latest -- --yes --framework react
```

Docs: https://dif.sh/docs

## For AI agents

```bash
npx create-dif --agent
```

`--agent` asks nothing. It runs `dif init --json --agents claude` and prints one JSON object on stdout: the `dif init`
result and the next steps with the docs URL. Install and init logs go to stderr. Other arguments still go to
`dif init`.

The next steps need no dif account until the claim:

| `id` | Command | What it does |
|---|---|---|
| `site` | `dif site setup --env live --origin <https://your-site> --unclaimed` | Turns on page views with no account. Gives the site key for the script tag and a claim link. |
| `check` | `dif site check --env live --wait 60` | Shows the first page views and the claim link. |
| `claim` | `dif site claim` | The person opens the claim link and signs in. Or `dif auth login`, then this command. |
| `connect` | `dif connect --project <slug>` | Only for product events, flags or experiments, after the claim. |

The claim link is a secret until the claim. An agent shows it to the person, and never writes it to a file in the repo,
a commit, a pull request or an issue.
