# dif Postgres connector

A reference `dif-connector/1` connector. `dif results` runs it to read experiment numbers from
your own Postgres tables.

```yaml
# dif/config.yaml
data_source:
  type: connector
  command: [node, scripts/dif-connector/connector.js]
```

Setup, the table schema, the variables and the protocol are in
[docs/custom-connectors.md](../../../docs/custom-connectors.md).
