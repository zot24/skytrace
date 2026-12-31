//! skytrace backend: live aircraft positions from several free feeds, fused into one fix
//! per aircraft, with a record of where each aircraft stood still and where it flew.
//!
//! Everything except `shell` is plain Rust and is tested natively with `cargo test`.

pub mod aim;
pub mod airports;
pub mod api;
pub mod archive;
pub mod feeds;
#[cfg(test)]
mod feeds_value;
pub mod flight;
pub mod fuse;
pub mod habits;
#[cfg(any(test, feature = "replay"))]
pub mod mem;
pub mod model;
pub mod motion;
pub mod places;
pub mod playback;
pub mod routes;
pub mod score;
pub mod search;
pub mod standing;
pub mod store;
pub mod track;
pub mod tracker;
pub mod weather;
pub mod web;

#[cfg(target_arch = "wasm32")]
mod shell;
