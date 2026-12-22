//! Developer tasks behind the `patchfleet-devtool` subcommands.

mod seed;

pub use seed::{Outcome, SeedError, SeedReport, seed};
