import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import pg from "pg";

const url = process.env.DIF_TEST_PG_URL;
const script = fileURLToPath(new URL("./connector.js", import.meta.url));
const skip = url ? false : "set DIF_TEST_PG_URL to run";

const env = {
  ...process.env,
  DIF_PG_URL: url,
  DIF_EXPOSURES_TABLE: "dif_test.exposures",
  DIF_EXPOSURES_USER: "uid",
  DIF_EXPOSURES_EXPERIMENT: "exp",
  DIF_EXPOSURES_VARIANT: "arm",
  DIF_EXPOSURES_TS: "at",
  DIF_EVENTS_TABLE: "dif_test.events",
  DIF_EVENTS_USER: "uid",
  DIF_EVENTS_NAME: "name",
  DIF_EVENTS_TS: "at",
  DIF_EVENTS_PROPS: "data",
};

const exposures = [
  ["u1", "exp1", "control", "2026-11-01T10:00:00Z"],
  ["u1", "exp1", "control", "2026-11-02T00:00:00Z"],
  ["u2", "exp1", "control", "2026-11-03T00:00:00Z"],
  ["u3", "exp1", "treat", "2026-11-02T00:00:00Z"],
  ["u4", "exp1", "treat", "2026-11-04T00:00:00Z"],
  ["u5", "exp1", "control", "2026-11-02T00:00:00Z"],
  ["u5", "exp1", "treat", "2026-11-03T00:00:00Z"],
  ["u6", "exp1", "treat", "2026-10-31T00:00:00Z"],
  ["u6", "exp1", "treat", "2026-11-10T00:00:00Z"],
  ["u7", "exp2", "control", "2026-11-02T00:00:00Z"],
  ["u8", "exp3", "control", "2026-11-01T01:00:00Z"],
];

const events = [
  ["u1", "purchase", "2026-11-01T12:00:00Z", { amount: 10, currency: "usd" }],
  ["u1", "purchase", "2026-11-05T00:00:00Z", { amount: 20, currency: "gbp" }],
  ["u1", "view", "2026-11-01T09:00:00Z", { path: "/pricing" }],
  ["u1", "view", "2026-11-01T11:00:00Z", { path: "/pricing" }],
  ["u1", "view", "2026-11-02T00:00:00Z", { path: "/home" }],
  ["u1", "refund", "2026-11-06T00:00:00Z", { amount: 5 }],
  ["u2", "view", "2026-11-04T00:00:00Z", { path: "/pricing" }],
  ["u2", "view", "2026-11-05T00:00:00Z", { path: "/pricing" }],
  ["u2", "purchase", "2026-11-10T00:00:00Z", { amount: 100, currency: "usd" }],
  ["u3", "purchase", "2026-11-03T00:00:00Z", { amount: 30.5, currency: "eur" }],
  ["u3", "purchase", "2026-11-08T00:00:00Z", { amount: "40", currency: "usd" }],
  ["u3", "view", "2026-11-03T00:00:00Z", { path: "/Pricing" }],
  ["u5", "purchase", "2026-11-04T00:00:00Z", { amount: 999, currency: "usd" }],
  ["u6", "purchase", "2026-11-04T00:00:00Z", { amount: 999, currency: "usd" }],
  ["u8", "purchase", "2026-11-02T01:30:00Z", { amount: 1, currency: "usd" }],
];

const request = {
  protocol: "dif-connector/1",
  request: "experiment_results",
  experiment: {
    id: "exp1",
    control: "control",
    variants: [
      { id: "control", weight: 45 },
      { id: "treat", weight: 45 },
      { id: "holdout", weight: 10 },
    ],
  },
  range: { start: "2026-11-01T00:00:00Z", end: "2026-11-10T00:00:00Z" },
  metrics: [
    { id: "m_conv", kind: "conversion", event: "purchase", filter: [], window_days: 2 },
    { id: "m_count", kind: "count", event: "view", filter: [{ path: "/pricing" }], window_days: null },
    { id: "m_uu", kind: "unique_users", event: "purchase", filter: [{ currency: ["usd", "eur"] }], window_days: null },
    { id: "m_sum", kind: "sum", event: "purchase", filter: [], value: "amount", window_days: 7 },
    {
      id: "m_ratio",
      kind: "ratio",
      window_days: null,
      numerator: { event: "refund", filter: [], value: "amount" },
      denominator: { event: "purchase", filter: [] },
    },
  ],
};

const zero = { users_with_value: 0, sum: 0, sum_squares: 0 };
const zeroRatio = { ...zero, denominator_sum: 0, denominator_sum_squares: 0, cross_sum: 0 };
const one = { users_with_value: 1, sum: 1, sum_squares: 1 };

const expected = {
  protocol: "dif-connector/1",
  variants: [
    { id: "control", users: 2 },
    { id: "treat", users: 2 },
    { id: "holdout", users: 0 },
  ],
  contaminated_users: 1,
  metrics: [
    { id: "m_conv", variants: [{ id: "control", ...one }, { id: "treat", ...one }, { id: "holdout", ...zero }] },
    {
      id: "m_count",
      variants: [
        { id: "control", users_with_value: 2, sum: 3, sum_squares: 5 },
        { id: "treat", ...zero },
        { id: "holdout", ...zero },
      ],
    },
    { id: "m_uu", variants: [{ id: "control", ...one }, { id: "treat", ...one }, { id: "holdout", ...zero }] },
    {
      id: "m_sum",
      variants: [
        { id: "control", users_with_value: 1, sum: 30, sum_squares: 900 },
        { id: "treat", users_with_value: 1, sum: 30.5, sum_squares: 930.25 },
        { id: "holdout", ...zero },
      ],
    },
    {
      id: "m_ratio",
      variants: [
        { id: "control", users_with_value: 1, sum: 5, sum_squares: 25, denominator_sum: 2, denominator_sum_squares: 4, cross_sum: 10 },
        { id: "treat", users_with_value: 1, sum: 0, sum_squares: 0, denominator_sum: 2, denominator_sum_squares: 4, cross_sum: 0 },
        { id: "holdout", ...zeroRatio },
      ],
    },
  ],
};

function run(body) {
  return spawnSync(process.execPath, [script], { input: JSON.stringify(body), env, encoding: "utf8" });
}

let client;

before(async () => {
  if (skip) return;
  client = new pg.Client({ connectionString: url });
  await client.connect();
  await client.query(`
    drop schema if exists dif_test cascade;
    create schema dif_test;
    create table dif_test.exposures (uid text, exp text, arm text, at timestamptz);
    create table dif_test.events (uid text, name text, at timestamptz, data jsonb);
  `);
  for (const row of exposures) {
    await client.query("insert into dif_test.exposures values ($1, $2, $3, $4)", row);
  }
  for (const [uid, name, at, data] of events) {
    await client.query("insert into dif_test.events values ($1, $2, $3, $4)", [uid, name, at, JSON.stringify(data)]);
  }
});

after(async () => {
  if (client) {
    await client.query("drop schema dif_test cascade");
    await client.end();
  }
});

test("answers every kind with the hand-worked sums", { skip }, () => {
  const res = run(request);
  assert.equal(res.status, 0, res.stderr);
  assert.deepEqual(JSON.parse(res.stdout), expected);
});

test("window is 24 h per day across a DST change", { skip }, () => {
  const body = {
    ...request,
    experiment: { id: "exp3", control: "control", variants: [{ id: "control", weight: 100 }] },
    metrics: [{ id: "m_conv", kind: "conversion", event: "purchase", filter: [], window_days: 1 }],
  };
  const res = spawnSync(process.execPath, [script], {
    input: JSON.stringify(body),
    env: { ...env, PGOPTIONS: "-c TimeZone=America/New_York" },
    encoding: "utf8",
  });
  assert.equal(res.status, 0, res.stderr);
  assert.deepEqual(JSON.parse(res.stdout).metrics[0].variants[0], { id: "control", ...zero });
});

test("exits 2 for a metric kind it does not know", { skip }, () => {
  const res = run({ ...request, metrics: [{ id: "f", kind: "funnel", event: "view", filter: [], window_days: null }] });
  assert.equal(res.status, 2);
  assert.match(res.stderr, /funnel/);
});

test("names the reason when it cannot connect", () => {
  const res = spawnSync(process.execPath, [script], {
    input: JSON.stringify(request),
    env: { ...env, DIF_PG_URL: "postgres://localhost:1/none" },
    encoding: "utf8",
  });
  assert.equal(res.status, 1);
  assert.match(res.stderr, /ECONNREFUSED/);
});
