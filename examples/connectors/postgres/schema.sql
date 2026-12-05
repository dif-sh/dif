-- Example tables for the dif Postgres connector.
-- Your tables can have other names and columns: see README.md.

create table if not exists dif_exposures (
  user_id    text        not null,
  experiment text        not null,
  variant    text        not null,
  ts         timestamptz not null
);

create index if not exists dif_exposures_experiment_ts
  on dif_exposures (experiment, ts);

create table if not exists dif_events (
  user_id text        not null,
  event   text        not null,
  ts      timestamptz not null,
  props   jsonb       not null default '{}'
);

create index if not exists dif_events_event_user_ts
  on dif_events (event, user_id, ts);
