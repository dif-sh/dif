#!/usr/bin/env node
import pg from "pg";

const PROTOCOL = "dif-connector/1";
const KINDS = new Set(["count", "unique_users", "sum", "conversion", "ratio"]);

const env = process.env;
const exposures = {
  table: env.DIF_EXPOSURES_TABLE || "dif_exposures",
  user: env.DIF_EXPOSURES_USER || "user_id",
  experiment: env.DIF_EXPOSURES_EXPERIMENT || "experiment",
  variant: env.DIF_EXPOSURES_VARIANT || "variant",
  ts: env.DIF_EXPOSURES_TS || "ts",
};
const events = {
  table: env.DIF_EVENTS_TABLE || "dif_events",
  user: env.DIF_EVENTS_USER || "user_id",
  name: env.DIF_EVENTS_NAME || "event",
  ts: env.DIF_EVENTS_TS || "ts",
  props: env.DIF_EVENTS_PROPS || "props",
};

class Unsupported extends Error {}

function ident(name) {
  return name
    .split(".")
    .map((part) => `"${part.replaceAll('"', '""')}"`)
    .join(".");
}

async function readStdin() {
  let text = "";
  for await (const chunk of process.stdin) text += chunk;
  return JSON.parse(text);
}

function check(req) {
  if (req.protocol !== PROTOCOL) throw new Unsupported(`protocol ${req.protocol} is not supported`);
  if (req.request !== "experiment_results") throw new Unsupported(`request ${req.request} is not supported`);
  for (const m of req.metrics) {
    if (!KINDS.has(m.kind)) throw new Unsupported(`metric ${m.id}: kind ${m.kind} is not supported`);
  }
}

function params() {
  const values = [];
  return { values, add: (v) => `$${values.push(v)}` };
}

function cohortSql(req, p) {
  const x = exposures;
  return `
    exposed as (
      select ${ident(x.user)}::text as user_id, ${ident(x.variant)}::text as variant, ${ident(x.ts)} as ts
      from ${ident(x.table)}
      where ${ident(x.experiment)} = ${p.add(req.experiment.id)}
        and ${ident(x.variant)} = any(${p.add(req.experiment.variants.map((v) => v.id))}::text[])
        and ${ident(x.ts)} >= ${p.add(req.range.start)}::timestamptz
        and ${ident(x.ts)} < ${p.add(req.range.end)}::timestamptz
    ),
    per_user as (
      select user_id, min(variant) as variant, min(ts) as t0, count(distinct variant) as arms
      from exposed group by user_id
    ),
    cohort as (select user_id, variant, t0 from per_user where arms = 1)`;
}

function filterSql(filter, p) {
  const props = `e.${ident(events.props)}`;
  return filter
    .map((entry) => {
      const [key, want] = Object.entries(entry)[0];
      const values = (Array.isArray(want) ? want : [want]).map((v) => JSON.stringify(v));
      return ` and ${props} -> ${p.add(key)} = any(${p.add(values)}::jsonb[])`;
    })
    .join("");
}

function partSql(name, part, kind, windowDays, end, p) {
  const e = events;
  const props = `e.${ident(e.props)}`;
  const upper = windowDays == null
    ? `${end}::timestamptz`
    : `least(c.t0 + make_interval(hours => 24 * ${p.add(windowDays)}), ${end}::timestamptz)`;
  let value;
  if (part.value != null) {
    const key = p.add(part.value);
    value = `coalesce(sum(case when jsonb_typeof(${props} -> ${key}) = 'number' then (${props} ->> ${key})::numeric else 0 end), 0)`;
  } else if (kind === "unique_users" || kind === "conversion") {
    value = `case when count(e.${ident(e.name)}) > 0 then 1 else 0 end`;
  } else {
    value = `count(e.${ident(e.name)})`;
  }
  return `
    ${name} as (
      select c.user_id, c.variant, ${value}::numeric as v
      from cohort c
      left join ${ident(e.table)} e
        on e.${ident(e.user)}::text = c.user_id
        and e.${ident(e.name)} = ${p.add(part.event)}
        and e.${ident(e.ts)} >= c.t0
        and e.${ident(e.ts)} < ${upper}
        ${filterSql(part.filter ?? [], p)}
      group by c.user_id, c.variant
    )`;
}

function metricSql(req, metric) {
  const p = params();
  const end = p.add(req.range.end);
  const ctes = [cohortSql(req, p)];
  if (metric.kind === "ratio") {
    ctes.push(partSql("num", metric.numerator, "ratio", metric.window_days, end, p));
    ctes.push(partSql("den", metric.denominator, "ratio", metric.window_days, end, p));
    const text = `with ${ctes.join(",")}
      select n.variant,
        count(*) filter (where d.v <> 0) as users_with_value,
        sum(n.v) as sum, sum(n.v * n.v) as sum_squares,
        sum(d.v) as denominator_sum, sum(d.v * d.v) as denominator_sum_squares,
        sum(n.v * d.v) as cross_sum
      from num n join den d using (user_id)
      group by n.variant`;
    return { text, values: p.values };
  }
  ctes.push(partSql("val", metric, metric.kind, metric.window_days, end, p));
  const text = `with ${ctes.join(",")}
    select variant,
      count(*) filter (where v <> 0) as users_with_value,
      sum(v) as sum, sum(v * v) as sum_squares
    from val group by variant`;
  return { text, values: p.values };
}

function usersSql(req) {
  const p = params();
  const text = `with ${cohortSql(req, p)}
    select variant, count(*) as users, null as contaminated from cohort group by variant
    union all
    select null, null, count(*) from per_user where arms > 1`;
  return { text, values: p.values };
}

const SUM_FIELDS = ["users_with_value", "sum", "sum_squares"];
const RATIO_FIELDS = ["denominator_sum", "denominator_sum_squares", "cross_sum"];

async function answer(client, req) {
  const ids = req.experiment.variants.map((v) => v.id);
  const users = await client.query(usersSql(req));
  const byVariant = new Map(users.rows.filter((r) => r.variant != null).map((r) => [r.variant, Number(r.users)]));
  const contaminated = Number(users.rows.find((r) => r.variant == null)?.contaminated ?? 0);

  const metrics = [];
  for (const metric of req.metrics) {
    const { rows } = await client.query(metricSql(req, metric));
    const fields = metric.kind === "ratio" ? [...SUM_FIELDS, ...RATIO_FIELDS] : SUM_FIELDS;
    metrics.push({
      id: metric.id,
      variants: ids.map((id) => {
        const row = rows.find((r) => r.variant === id);
        return { id, ...Object.fromEntries(fields.map((f) => [f, Number(row?.[f] ?? 0)])) };
      }),
    });
  }

  return {
    protocol: PROTOCOL,
    variants: ids.map((id) => ({ id, users: byVariant.get(id) ?? 0 })),
    contaminated_users: contaminated,
    metrics,
  };
}

async function main() {
  const req = await readStdin();
  check(req);
  const client = new pg.Client(env.DIF_PG_URL ? { connectionString: env.DIF_PG_URL } : {});
  await client.connect();
  try {
    // One snapshot, so users and sums agree.
    await client.query("begin isolation level repeatable read read only");
    const res = await answer(client, req);
    await client.query("commit");
    process.stdout.write(JSON.stringify(res) + "\n");
  } finally {
    await client.end();
  }
}

main().catch((err) => {
  // A refused connect is an AggregateError with an empty message.
  const reason = err.message || err.errors?.map((e) => e.message).join("; ") || String(err);
  process.stderr.write(`dif-connector-postgres: ${reason}\n`);
  process.exit(err instanceof Unsupported ? 2 : 1);
});
