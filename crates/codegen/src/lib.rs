//! Code generation backends for dendro-peg.
//!
//! The C++ backend is implemented in phase 1; the Rust backend shares the
//! same grammar IR and backend trait (see `docs/ARCHITECTURE.md` and
//! `docs/ADR-grammar-rule-compat.md`).

pub mod backend;
pub mod cpp;
pub mod overrides;

pub use backend::{generate, Backend, BackendKind, GeneratedFile};
