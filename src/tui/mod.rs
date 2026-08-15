//! Interactive terminal UI — what a bare `autocode` starts.
//!
//! Split so the parts that can be tested without a terminal are: [`state`] is a pure reducer
//! over the kernel event chain, [`render`] is a pure function from state to cells (exercised
//! against ratatui's `TestBackend`), and [`app`] holds the async event loop that wires them to
//! a real `Agent`.
//!
//! Note it does NOT reuse `auto-core`'s `auto-tui` crate: that one drives `auto_core::Engine`,
//! and autocode is required to have no dependency path into the engine crate (VC-AC-1, enforced
//! in CI). autocode composes the kernel's public crates itself, so it brings its own front-end.

pub mod app;
pub mod render;
pub mod state;

pub use app::{Options, run};
pub use render::render;
pub use state::{AppState, CommandSuggestion, Entry, Stage, ToolStatus, fold};
