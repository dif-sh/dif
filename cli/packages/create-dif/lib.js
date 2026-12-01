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
    ["login", ["auth", "login"], "dif-connect-cloud", "Sign the CLI in. The person approves in the browser."],
    [
      "connect",
      ["connect", "--create", "--org", "<slug>"],
      "dif-connect-cloud",
      "Create the project in the person's dif org. On no_org, they join or create an org first.",
    ],
    [
      "site",
      ["site", "setup"],
      "dif-setup-analytics",
      "Turn on page views and get the dif_site_ key for the script tag.",
    ],
  ];
  return {
    ok: !failed,
    ...(failed && { failed, exit }),
    init,
    docs_url: DOCS_URL,
    note: "Add --json to each command. Follow the named skill in .claude/skills/.",
    next_steps: failed
      ? []
      : steps.map(([id, args, skill, why]) => ({ id, command: dif(args), skill, why })),
  };
}
