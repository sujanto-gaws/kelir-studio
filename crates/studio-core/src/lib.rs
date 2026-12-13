//! The studio's core: the app as files, the Kelir client, and the read path
//! (System Design §2). Phase 1's API half: `login`, `pull` and `diff` (plan S-15).
//! `validate` runs the studio's own KARF checks; Kelir's JFSS, JWSS, DTDS
//! and PMS rules wait for K1's `kelir-schema`.

pub mod auth;
pub mod backup;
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
pub mod validate;
pub mod workspace;

pub use error::{KsError, Result};
