//! A minimal self-hosted canary token server.
//!
//! The logic lives in this library and `main.rs` stays thin, so integration
//! tests can exercise the same code the binary runs.

pub mod alert;
pub mod client_ip;
pub mod config;
pub mod db;
pub mod docx;
pub mod retention;
pub mod server;
pub mod token;
pub mod visitor;
