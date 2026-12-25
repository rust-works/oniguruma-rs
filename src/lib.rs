//! A pure Rust port of Oniguruma, at the commit jq 1.7.1 bundles. See `PORTING.md`.
#![no_std]
// The exceptions are few and allowed one by one; see PORTING.md.
#![deny(unsafe_code)]
extern crate alloc;

mod api;
pub mod compile;
pub mod enc;
pub mod error;
pub mod exec;
pub mod parse;
pub mod syntax;
pub mod types;

pub use api::{Error, Regex, Scratch, Span, ONIGURUMA_VERSION};
