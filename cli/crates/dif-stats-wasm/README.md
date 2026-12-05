# dif-stats for JavaScript

The `dif-stats` crate as WebAssembly. It runs in Node, Deno and a bundler. The module holds its own bytes: it reads no file and makes no request.

```js
import { analyze, assess } from "@dif.sh/stats";

const input = {
  arms: [
    { name: "control", weight: 50, users: 40000 },
    { name: "variant_a", weight: 50, users: 40000 },
  ],
  metrics: [
    {
      name: "completed_checkout",
      role: "primary",
      direction: "increase",
      kind: "conversion",
      // Each arm's users, sum and sum of squares.
      arms: [
        { n: 40000, x: 2000, xx: 2000 },
        { n: 40000, x: 2300, xx: 2300 },
      ],
    },
  ],
};
const analysis = JSON.parse(analyze(JSON.stringify(input)));
const assessment = JSON.parse(
  assess(
    JSON.stringify({
      experiment_id: "checkout-cta",
      arms: input.arms,
      analysis,
      daily_rate: [0, 0],
      window_days: 18,
      days_without_exposure: null,
      weights_day: "2026-11-20",
    }),
  ),
);
```

## Functions

Objects cross as JSON text. The vectors in `../dif-stats/tests/vectors` show each shape.

| Function | Input | Output |
| --- | --- | --- |
| `analyze(json)` | `arms` and `metrics` of an `experiments.json` case | that case's expected `analysis` |
| `assess(json)` | an `experiments.json` input, with `analysis` in place of `metrics` | that case's expected `assessment`, or `null` without a primary metric |
| `metric(json)` | a `metrics.json` case | each arm's estimate and each comparison with arm 0 |
| `srm(json)` | an `srm.json` case | that case's `expected` |
| `erfc(x)`, `chi2Sf(x, df)`, `normalInverseCdf(p)` | numbers | a number |
| `requiredSamplePerArm(p0, mdeRel, alpha, power)` | numbers | users per arm, or `undefined` |
| `requiredSamplePerArmMean(mean, variance, mdeRel, alpha, power)` | numbers | users per arm, or `undefined` |

`assess` takes an optional `metric_window_days`: one entry for each metric of the analysis, in order. An entry is the metric's `window_days`, or `null` for no limit. The caveats then name each window. Without the key, the caveats say that conversions count 24 hours.

`assess` also takes an optional `concluded` (default `false`). When it is `true`, `next_action` is `conclude` with no `command`, `file` or `weights`, and `decision_draft` is `null`.

A metric can give `answer` in place of `arms` when a store computed it already:

```json
{
  "answer": {
    "arms": [{ "users": 40000, "mean": 0.05, "variance": 0.0475, "with_value": 0 }],
    "comparisons": [
      { "variant": "variant_a", "diff": 0.0075, "se": 0.0016, "p": 0.000003, "rel_diff": 0.15, "rel_se": 0.034 }
    ]
  }
}
```

`mean` holds a ratio metric's ratio. `with_value` counts the users with a value, for a mean or a ratio.

A function throws an `Error` when its input does not parse.

## Build

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
scripts/build-stats-wasm.sh
```

The package is in `cli/crates/dif-stats-wasm/pkg`. The `wasm-bindgen-cli` version must equal the `wasm-bindgen` pin in `Cargo.toml`.

## Licence

MIT or Apache-2.0, at your option.
