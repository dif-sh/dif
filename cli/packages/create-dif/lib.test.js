import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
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

test("lockfile picks the manager", () => {
  assert.equal(detectPackageManager({ files: ["pnpm-lock.yaml"] }), "pnpm");
  assert.equal(detectPackageManager({ files: ["yarn.lock"] }), "yarn");
  assert.equal(detectPackageManager({ files: ["bun.lock"] }), "bun");
  assert.equal(detectPackageManager({ files: ["bun.lockb"] }), "bun");
  assert.equal(detectPackageManager({ files: ["package-lock.json"] }), "npm");
});

test("lockfile beats user agent", () => {
  const userAgent = "npm/10.8.2 node/v22.11.0 darwin arm64 workspaces/false";
  assert.equal(detectPackageManager({ files: ["pnpm-lock.yaml"], userAgent }), "pnpm");
});

test("user agent used without lockfile", () => {
  assert.equal(detectPackageManager({ files: [], userAgent: "pnpm/9.12.0 npm/? node/v22.11.0" }), "pnpm");
  assert.equal(detectPackageManager({ files: [], userAgent: "yarn/4.5.0 npm/? node/v22.11.0" }), "yarn");
  assert.equal(detectPackageManager({ files: [], userAgent: "bun/1.1.30 npm/? node/v22.6.0" }), "bun");
});

test("defaults to npm", () => {
  assert.equal(detectPackageManager({ files: [] }), "npm");
  assert.equal(detectPackageManager({ files: [], userAgent: "garbage" }), "npm");
});

test("addDevArgs per manager", () => {
  assert.deepEqual(addDevArgs("npm", "@dif.sh/cli@0.9.0"), ["npm", "install", "-D", "@dif.sh/cli@0.9.0"]);
  assert.deepEqual(addDevArgs("pnpm", "@dif.sh/cli@0.9.0"), ["pnpm", "add", "-D", "@dif.sh/cli@0.9.0"]);
});

test("execDifArgs per manager", () => {
  assert.deepEqual(execDifArgs("npm", ["init", "--yes"]), ["npm", "exec", "--no", "--", "dif", "init", "--yes"]);
  assert.deepEqual(execDifArgs("pnpm", ["init", "--yes"]), ["pnpm", "exec", "dif", "init", "--yes"]);
  assert.deepEqual(execDifArgs("yarn", ["init", "--yes"]), ["yarn", "run", "dif", "init", "--yes"]);
  assert.deepEqual(execDifArgs("bun", ["init", "--yes"]), ["bun", "run", "dif", "init", "--yes"]);
});

test("cliInstallScript finds the installed CLI", () => {
  const dir = mkdtempSync(join(tmpdir(), "create-dif-"));
  writeFileSync(join(dir, "package.json"), "{}");
  const cli = join(dir, "node_modules", "@dif.sh", "cli");
  mkdirSync(cli, { recursive: true });
  writeFileSync(join(cli, "package.json"), '{"name":"@dif.sh/cli"}');
  writeFileSync(join(cli, "install.js"), "");
  assert.ok(cliInstallScript(dir).endsWith("install.js"));
});

test("cliInstallScript is null without the CLI", () => {
  const dir = mkdtempSync(join(tmpdir(), "create-dif-"));
  assert.equal(cliInstallScript(dir), null);
});

test("nearestFiles finds a lockfile in a parent folder", () => {
  const root = mkdtempSync(join(tmpdir(), "create-dif-"));
  mkdirSync(join(root, ".git"));
  writeFileSync(join(root, "pnpm-lock.yaml"), "");
  const web = join(root, "apps", "web");
  mkdirSync(web, { recursive: true });
  writeFileSync(join(web, "package.json"), "{}");
  assert.equal(detectPackageManager({ files: nearestFiles(web) }), "pnpm");
});

test("nearestFiles stops at the repo root", () => {
  const outer = mkdtempSync(join(tmpdir(), "create-dif-"));
  writeFileSync(join(outer, "yarn.lock"), "");
  const repo = join(outer, "repo");
  mkdirSync(join(repo, ".git"), { recursive: true });
  assert.equal(detectPackageManager({ files: nearestFiles(repo) }), "npm");
});

test("splitAgentFlag removes --agent", () => {
  assert.deepEqual(splitAgentFlag(["--agent", "--framework", "react"]), {
    agent: true,
    rest: ["--framework", "react"],
  });
  assert.deepEqual(splitAgentFlag(["--yes"]), { agent: false, rest: ["--yes"] });
});

test("splitAgentFlag keeps --agents", () => {
  assert.deepEqual(splitAgentFlag(["--agents", "none"]), { agent: false, rest: ["--agents", "none"] });
});

test("agentInitArgs adds json and claude agents", () => {
  assert.deepEqual(agentInitArgs([]), ["init", "--json", "--agents", "claude"]);
  assert.deepEqual(agentInitArgs(["--framework", "react"]), [
    "init",
    "--json",
    "--agents",
    "claude",
    "--framework",
    "react",
  ]);
});

test("agentInitArgs keeps the caller's agents and json", () => {
  assert.deepEqual(agentInitArgs(["--agents", "general"]), ["init", "--json", "--agents", "general"]);
  assert.deepEqual(agentInitArgs(["--agents=cursor"]), ["init", "--json", "--agents=cursor"]);
  assert.deepEqual(agentInitArgs(["--no-agent-files"]), ["init", "--json", "--no-agent-files"]);
  assert.deepEqual(agentInitArgs(["--json"]), ["init", "--agents", "claude", "--json"]);
});

test("agentReport lists next steps with the manager's exec", () => {
  const report = agentReport({ pm: "pnpm", exit: 0, init: { ok: true } });
  assert.equal(report.ok, true);
  assert.deepEqual(report.init, { ok: true });
  assert.equal(report.docs_url, "https://dif.sh/docs");
  assert.deepEqual(
    report.next_steps.map((s) => [s.id, s.command, s.skill]),
    [
      [
        "site",
        "pnpm exec dif site setup --env live --origin <https://your-site> --unclaimed",
        "dif-setup-analytics",
      ],
      ["check", "pnpm exec dif site check --env live --wait 60", "dif-setup-analytics"],
      ["claim", "pnpm exec dif site claim", "dif-setup-analytics"],
      ["connect", "pnpm exec dif connect --project <slug>", "dif-connect-cloud"],
    ],
  );
});

test("agentReport asks for no login before the first numbers", () => {
  const { next_steps, note } = agentReport({ pm: "npm", exit: 0 });
  const claim = next_steps.findIndex((s) => s.id === "claim");
  assert.ok(claim > 0);
  for (const step of next_steps.slice(0, claim)) assert.doesNotMatch(step.command, /auth login/);
  assert.match(note, /Do not ask the person to sign in before the first numbers\./);
  assert.match(note, /Never write claim_url or a dif_claim_ token/);
});

test("agentReport on a failed step has no next steps", () => {
  const report = agentReport({ pm: "npm", exit: 2, failed: "init", init: { ok: false, error: "usage" } });
  assert.equal(report.ok, false);
  assert.equal(report.failed, "init");
  assert.equal(report.exit, 2);
  assert.deepEqual(report.next_steps, []);
});
