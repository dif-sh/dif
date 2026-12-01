#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  addDevArgs,
  agentInitArgs,
  agentReport,
  cliInstallScript,
  detectPackageManager,
  execDifArgs,
  nearestFiles,
  splitAgentFlag,
} from "./lib.js";

const { agent, rest } = splitAgentFlag(process.argv.slice(2));
const cwd = process.cwd();
if (!existsSync(join(cwd, "package.json"))) {
  const message =
    "create-dif adds dif to an existing app. Run it in your app's folder, next to package.json.";
  if (agent) console.log(JSON.stringify({ ok: false, error: "no_package_json", message }, null, 2));
  else console.error(message);
  process.exit(1);
}

const { version } = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8"));
const pm = detectPackageManager({
  files: nearestFiles(cwd),
  userAgent: process.env.npm_config_user_agent,
});

// An agent reads stdout, so only the report goes there.
const stdio = agent ? ["ignore", 2, 2] : "inherit";

// Windows starts npm, pnpm and yarn through .cmd files.
function run([cmd, ...args], shell = process.platform === "win32", io = stdio) {
  const result = spawnSync(cmd, args, { stdio: io, shell, encoding: "utf8" });
  if (result.error) {
    console.error(`create-dif: could not run ${cmd}: ${result.error.message}`);
    return { status: 1 };
  }
  return { status: result.status ?? 1, stdout: result.stdout };
}

function fail(step, status) {
  if (agent) console.log(JSON.stringify(agentReport({ pm, exit: status, failed: step }), null, 2));
  process.exit(status);
}

(agent ? console.error : console.log)(`Installing @dif.sh/cli with ${pm}…`);
const added = run(addDevArgs(pm, `@dif.sh/cli@${version}`)).status;
if (added !== 0) fail("install", added);

// pnpm 10 and bun can skip postinstall.
// Then the CLI binary is missing.
const script = cliInstallScript(cwd);
if (script) {
  const fetched = run([process.execPath, script], false).status;
  if (fetched !== 0) fail("install", fetched);
}

if (!agent) process.exit(run(execDifArgs(pm, ["init", ...rest])).status);

const init = run(execDifArgs(pm, agentInitArgs(rest)), undefined, ["ignore", "pipe", 2]);
let parsed = null;
try {
  parsed = JSON.parse(init.stdout);
} catch {
  if (init.stdout) process.stderr.write(init.stdout);
}
const report = agentReport({
  pm,
  exit: init.status,
  init: parsed,
  failed: init.status === 0 ? undefined : "init",
});
console.log(JSON.stringify(report, null, 2));
process.exit(init.status);
