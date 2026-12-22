//! A minimal self-hosted canary token server.
//!
//! The logic lives in this library and `main.rs` stays thin, so integration
//! tests can exercise the same code the binary runs.

pub mod config;
pub mod db;
pub mod token;
