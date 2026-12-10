import { readdirSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";

// Keep this order equal to `dif init`.
// Then both tools pick the same manager.
const LOCKFILES = [
  ["pnpm-lock.yaml", "pnpm"],
  ["yarn.lock", "yarn"],
  ["bun.lock", "bun"],
  ["bun.lockb", "bun"],
  ["package-lock.json", "npm"],
];

export function detectPackageManager({ files, userAgent }) {
  const hit = LOCKFILES.find(([name]) => files.includes(name));
  if (hit) return hit[1];
  const name = (userAgent ?? "").split("/")[0];
  return ["pnpm", "yarn", "bun"].includes(name) ? name : "npm";
}

export function addDevArgs(pm, spec) {
  return [pm, pm === "npm" ? "install" : "add", "-D", spec];
}

export function execDifArgs(pm, args) {
  const prefix = {
    npm: ["npm", "exec", "--no", "--"],
    pnpm: ["pnpm", "exec"],
    yarn: ["yarn", "run"],
    bun: ["bun", "run"],
  }[pm];
  return [...prefix, "dif", ...args];
}

export function cliInstallScript(cwd) {
  try {
    return createRequire(join(cwd, "package.json")).resolve("@dif.sh/cli/install.js");
  } catch {
    return null;
  }
}

// A monorepo keeps its lockfile at the repo root.
// Stop at .git, so an outer folder does not count.
export function nearestFiles(cwd) {
  for (let dir = cwd; ; dir = dirname(dir)) {
    const files = readdirSync(dir);
    if (LOCKFILES.some(([name]) => files.includes(name))) return files;
    if (files.includes(".git") || dirname(dir) === dir) return [];
  }
}

export const DOCS_URL = "https://dif.sh/docs";

export function splitAgentFlag(argv) {
  const rest = argv.filter((a) => a !== "--agent");
  return { agent: rest.length !== argv.length, rest };
}

// The caller's own choice wins over the agent defaults.
export function agentInitArgs(rest) {
  const has = (flag) => rest.some((a) => a === flag || a.startsWith(`${flag}=`));
  const json = has("--json") ? [] : ["--json"];
  const agents = has("--agents") || has("--no-agent-files") ? [] : ["--agents", "claude"];
  return ["init", ...json, ...agents, ...rest];
}

export function agentReport({ pm, exit, init = null, failed }) {
  const dif = (args) => execDifArgs(pm, args).join(" ");
  const steps = [
    [
      "site",
      ["site", "setup", "--env", "live", "--origin", "<https://your-site>", "--unclaimed"],
      "dif-setup-analytics",
      "Turn on page views with no account. Gives the dif_site_ key for the script tag and a claim link. Replace the origin with the real one.",
    ],
    [
      "check",
      ["site", "check", "--env", "live", "--wait", "60"],
      "dif-setup-analytics",
      "After the tag is live, show the first page views and the claim link.",
    ],
    [
      "claim",
      ["site", "claim"],
      "dif-setup-analytics",
      "The person opens claim_url and signs in to claim the project. Or run dif auth login, then this command.",
    ],
    [
      "connect",
      ["connect", "--project", "<slug>"],
      "dif-connect-cloud",
      "Only for product events, flags or experiments, after the claim.",
    ],
  ];
  return {
    ok: !failed,
    ...(failed && { failed, exit }),
    init,
    docs_url: DOCS_URL,
    note: "Add --json to each command. Follow the named skill in .claude/skills/. Do not ask the person to sign in before the first numbers. Never write claim_url or a dif_claim_ token to a file in the repo, a commit, a pull request or an issue.",
    next_steps: failed
      ? []
      : steps.map(([id, args, skill, why]) => ({ id, command: dif(args), skill, why })),
  };
}
