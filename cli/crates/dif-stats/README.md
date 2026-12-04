# dif-stats

Experiment statistics for dif analytics. Give it each arm's counts and sums. It returns the lift, the interval, the sample size, the sample ratio check and the verdict.

```rust
use dif_stats::{analyze, Arm, Direction, Metric, Moments, Role, Values};

let arms = [
    Arm { name: "control", weight: 50.0, users: 40_000 },
    Arm { name: "variant_a", weight: 50.0, users: 40_000 },
];
// A conversion is a value of 0 or 1: its sum and its sum of squares are equal.
let checkout = [
    Moments::from_sums(40_000, 2_000.0, 2_000.0),
    Moments::from_sums(40_000, 2_300.0, 2_300.0),
];
let metrics = [Metric {
    name: "completed_checkout",
    role: Role::Primary,
    direction: Some(Direction::Increase),
    values: Values::Conversion(&checkout),
    not_analyzed: None,
}];
let analysis = analyze(&arms, &metrics);
let lift = &analysis.metrics[0].arms[0];
assert!(lift.significant && (lift.lift - 15.0).abs() < 1e-9);
```

`assess` turns an `Analysis` into a verdict, with its reasons and the next action.

The crate has one dependency (`libm`) and builds for `wasm32-unknown-unknown`.

The `serde` feature adds `Serialize` and `Deserialize` to the result types. `../dif-stats-wasm` is the build for JavaScript.

## Test vectors

`tests/vectors/*.json` hold inputs and expected outputs. Each file names the implementation that gave its expected values. Other implementations can run the same files.

## Licence

MIT or Apache-2.0, at your option.
