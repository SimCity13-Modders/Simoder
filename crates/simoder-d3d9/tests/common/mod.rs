//! Shared test fixtures for `simoder-d3d9` integration tests.
//!
//! The Schema 4 runtime extraction needs configured SimCity game data (installed `SimCityData` or
//! the authored synthetic package). To keep one owner for that fixture instead of duplicating the
//! synthetic package builder, this module includes the `simoder-mods` integration-test helper
//! verbatim and re-exports its `ensure_game_data()` / `using_real_game_data()` entry points.

#[path = "../../../simoder-mods/tests/common/game_data.rs"]
mod game_data_source;

pub use game_data_source::*;
