//! Code generation backends for dendro-peg.
//!
//! Both backends (`cpp` and `rust`) share the same grammar IR, overrides and
//! literal tables from `dendro-peg-grammar`; see `docs/ARCHITECTURE.md` and
//! `docs/ADR-grammar-rule-compat.md`.

pub mod backend;
pub mod cpp;
pub mod overrides;
pub mod rust;

pub use backend::{generate, generate_with_profile, Backend, BackendKind, CodegenProfile, GeneratedFile};
