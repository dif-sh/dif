# Custom connectors

A custom connector lets `dif results` read numbers from your own data store. It is a program that
you own. dif runs it, gives it one JSON request on stdin, and reads one JSON response from stdout.
The connector returns per-variant counts and sums. dif-stats in the CLI does all the statistics.

The protocol is `dif-connector/1`. Section 5 of [analytics-contract.md](analytics-contract.md)
defines it. This page shows how to use it.

dif ships one reference connector: [`examples/connectors/postgres/`](../examples/connectors/postgres/),
a Node script that runs SQL on Postgres. We build no other connectors. For another store, write your
own connector from this page, or send your events to dif analytics or to a self-hosted dif-db
(source-available).

## Use the Postgres connector

1. Copy `examples/connectors/postgres/` into your repo, for example to `scripts/dif-connector/`.
2. Install its one dependency, `pg`:

   ```sh
   cd scripts/dif-connector && npm install
   ```

3. Point `dif/config.yaml` at it. The CLI runs the command from the workspace root, the folder that
   holds `dif/`, so the path is relative to that folder:

   ```yaml
   data_source:
     type: connector
     command: [node, scripts/dif-connector/connector.js]
     timeout_seconds: 120
   ```

4. Give it the database. Set `DIF_PG_URL` to a connection string. Without it, `pg` reads the
   standard `PGHOST`, `PGUSER`, `PGPASSWORD`, `PGDATABASE` and `PGPORT` variables. Use a read-only
   user: the connector only reads.

   ```sh
   export DIF_PG_URL=postgres://dif_reader@db.internal:5432/analytics
   dif results checkout-cta-urgency
   ```

The connector reads the environment of the CLI. Do not put the connection string in
`dif/config.yaml`: that file is in git.

### Tables

The connector reads two tables. [`schema.sql`](../examples/connectors/postgres/schema.sql) is an
example schema:

| Table | Column | Type | Meaning |
|---|---|---|---|
| `dif_exposures` | `user_id` | text | The user that saw the variant. |
| | `experiment` | text | The experiment id. |
| | `variant` | text | The variant id. |
| | `ts` | timestamptz | When the user saw it. |
| `dif_events` | `user_id` | text | The user that did the event. Must match `dif_exposures.user_id`. |
| | `event` | text | The event name, for example `completed_checkout` or `$pageview`. |
| | `ts` | timestamptz | When the event happened. |
| | `props` | jsonb | The event properties, one level: `{"amount": 49.5, "currency": "usd"}`. |

Your tables can have other names and columns. Set these variables to map them. A table name can
have a schema, for example `analytics.events`. Each variable has the default in brackets.

| Variable | Default |
|---|---|
| `DIF_EXPOSURES_TABLE` | `dif_exposures` |
| `DIF_EXPOSURES_USER` | `user_id` |
| `DIF_EXPOSURES_EXPERIMENT` | `experiment` |
| `DIF_EXPOSURES_VARIANT` | `variant` |
| `DIF_EXPOSURES_TS` | `ts` |
| `DIF_EVENTS_TABLE` | `dif_events` |
| `DIF_EVENTS_USER` | `user_id` |
| `DIF_EVENTS_NAME` | `event` |
| `DIF_EVENTS_TS` | `ts` |
| `DIF_EVENTS_PROPS` | `props` |

If your data has another shape, make a view that has these columns and point the variables at the
view. For example, if your exposures are rows of the events table, with the experiment and the
variant as properties:

```sql
create view dif_exposures as
select user_id, props ->> 'experiment' as experiment, props ->> 'variant' as variant, ts
from dif_events
where event = 'dif.exposure';
```

Indexes on `dif_exposures (experiment, ts)` and `dif_events (event, user_id, ts)` keep the queries
fast.

### What it computes

- A metric `filter` compares a property with `=` on `jsonb`. So `"usd"` does not match `"USD"`, and
  the number `1` does not match the string `"1"`. A missing property does not match.
- A `sum` or a ratio part with `value` adds up that property. A value that is not a JSON number adds
  0.
- All five metric kinds work: `count`, `unique_users`, `sum`, `conversion` and `ratio`.
- An exposure to a variant that is not in the experiment file is ignored.
- The queries run in one read-only snapshot, so the user counts and the sums agree.

### Test it

The test seeds a small data set and compares the response with sums worked out by hand. It needs a
Postgres that it can write to. It creates and drops a `dif_test` schema.

```sh
docker run -d --rm --name dif-pg -e POSTGRES_PASSWORD=dif -p 55432:5432 postgres:16-alpine
cd examples/connectors/postgres && npm install
DIF_TEST_PG_URL=postgres://postgres:dif@localhost:55432/postgres npm test
```

Without `DIF_TEST_PG_URL` the tests are skipped.

## The protocol in practice

You can run a connector by hand. Save a request to a file and pipe it in:

```sh
node scripts/dif-connector/connector.js < request.json
```

```json
{
  "protocol": "dif-connector/1",
  "request": "experiment_results",
  "experiment": {
    "id": "checkout-cta-urgency",
    "control": "control",
    "variants": [{ "id": "control", "weight": 50 }, { "id": "variant_a", "weight": 50 }]
  },
  "range": { "start": "2026-11-01T00:00:00Z", "end": "2026-12-04T00:00:00Z" },
  "metrics": [
    { "id": "completed_checkout", "kind": "conversion", "event": "completed_checkout", "filter": [], "window_days": 7 }
  ]
}
```

The response has the users per variant, the contaminated users, and for each metric and variant
the sums that dif-stats needs:

```json
{
  "protocol": "dif-connector/1",
  "variants": [{ "id": "control", "users": 10480 }, { "id": "variant_a", "users": 10391 }],
  "contaminated_users": 12,
  "metrics": [
    { "id": "completed_checkout", "variants": [
      { "id": "control", "users_with_value": 524, "sum": 524, "sum_squares": 524 },
      { "id": "variant_a", "users_with_value": 561, "sum": 561, "sum_squares": 561 }
    ] }
  ]
}
```

How `dif results` runs it:

- It starts `command[0]` with the other entries as arguments, with no shell, in the workspace root.
- It writes the request to stdin and closes stdin.
- It reads stdout as one JSON object. Write nothing else to stdout. Write logs to stderr: the CLI
  shows them.
- It kills the connector after `timeout_seconds` (`connector_timeout`).
- Exit 0 is success. Exit 2 means "I cannot serve this request" (`connector_unsupported`). Any other
  code is a failure (`connector_failed`), and the CLI ignores stdout.

## Write a connector for another store

Use any language and any store. The connector must do these things:

1. **Check the request.** If `protocol` is not `dif-connector/1`, `request` is not
   `experiment_results`, or a metric has a `kind` you do not support, write the reason to stderr and
   exit 2. Ignore request fields you do not know.
2. **Build the cohort** (contract section 5.3). Take the exposures to `experiment.id` with
   `range.start <= ts < range.end`. Group them by user. A user with exposures to more than one
   variant is contaminated: leave the user out of every number and count the user in
   `contaminated_users`. For every other user, the variant is the variant of the exposures, and
   `t0` is the time of the first exposure.
3. **Compute one value per cohort user and metric.** Use the user's events with
   `t0 <= ts < min(t0 + window_days days, range.end)`. With `window_days: null` the bound is
   `range.end`. Apply `filter`: every entry must match, a list matches any of its values.

   | Kind | User value `x` |
   |---|---|
   | `count` | Number of matching events. |
   | `unique_users`, `conversion` | 1 when there is a matching event, else 0. |
   | `sum` | Sum of the `value` property over matching events. Not a number adds 0. |
   | `ratio` | `x` is the numerator part, `y` is the denominator part. A part with `value` is a sum, a part without it is a count. |

4. **Add up per variant.** Every cohort user counts, with 0 when the user has no event.

   | Field | Value |
   |---|---|
   | `users_with_value` | Users with `x != 0`. For a ratio: users with `y != 0`. |
   | `sum`, `sum_squares` | `Σx`, `Σx²` |
   | `denominator_sum`, `denominator_sum_squares`, `cross_sum` | Ratio only: `Σy`, `Σy²`, `Σxy` |

5. **Answer every variant.** Give every variant and every metric of the request, also a variant with
   no users (`users: 0` and zero sums). Every number must be finite.
6. **Write the response** to stdout and exit 0.

Do the sums in the store, not in the connector. Then the connector sends only a few numbers per
variant over the network, also for millions of users.

The Postgres connector is about 200 lines. Read
[`connector.js`](../examples/connectors/postgres/connector.js) for the SQL: it is a good start for
any SQL store, for example BigQuery, Snowflake, ClickHouse or DuckDB. Copy its test too. Seed a small
data set, work out the answer by hand, and compare.
