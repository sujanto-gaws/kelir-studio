//! The studio's core: the app as files, the Kelir client, and the read path
//! (System Design §2). Phase 1's API half: `login`, `pull` and `diff` (plan S-15).
//! `validate` runs the studio's own KARF checks, and Kelir's JFSS and JWSS
//! rules from `kelir-schema`.

pub mod auth;
pub mod backup;
pub mod canonical;
pub mod diff;
pub mod edit;
pub mod envs;
pub mod error;
pub mod exec;
pub mod git;
pub mod index;
pub mod normalise;
pub mod numbers;
pub mod package;
pub mod plan;
pub mod pull;
pub mod range;
pub mod read;
pub mod remote;
pub mod secret;
pub mod signature;
pub mod validate;
pub mod workspace;

pub use studio_rules::{kelir_rules, model};

pub use error::{KsError, Result};

/// The version of the Application Repository Format this build reads and writes.
pub const KARF_VERSION: &str = "1.0.0-draft";
