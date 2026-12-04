//! Experiment statistics from per-variant counts and sums.
//! Make [`Moments`], then call [`analyze`] and [`assess`].
#![doc = include_str!("../README.md")]

mod analysis;
mod dist;
mod metric;
mod moments;
mod power;
mod srm;
mod verdict;

pub use analysis::*;
pub use dist::*;
pub use metric::*;
pub use moments::*;
pub use power::*;
pub use srm::*;
pub use verdict::*;
