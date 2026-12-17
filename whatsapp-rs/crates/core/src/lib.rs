//! Core domain logic, security policies, sanitization, CSV export defense,
//! custom scheme validation, and TOML settings persistence for `My_Whatsapp`.
//!
//! This crate is intentionally free of GUI and async-runtime dependencies.

#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::pedantic)]

pub mod csv_export;
pub mod downloads;
pub mod error;
pub mod media;
pub mod policy;
pub mod settings;
pub mod system;

pub use error::CoreError;
