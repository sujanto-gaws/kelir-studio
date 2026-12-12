//! The studio's core: the app as files, the Kelir client, and the read path
//! (System Design §2). Phase 1's API half: `login`, `pull` and `diff` (plan S-15).
//! Validation waits for K1's `kelir-schema`.

pub mod auth;
pub mod canonical;
pub mod diff;
pub mod envs;
pub mod error;
pub mod index;
pub mod model;
pub mod normalise;
pub mod pull;
pub mod range;
pub mod read;
pub mod remote;
pub mod secret;
pub mod workspace;

pub use error::{KsError, Result};
