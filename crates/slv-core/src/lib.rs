//! Core library for SLV.
//!
//! Persisted formats, crypto envelopes, profiles, environments, vaults, and
//! session/keyring behavior live here and are shared by the CLI, TUI, shared
//! library, and Kubernetes components.

// There is a single exception, in `git_profile`.
#![deny(unsafe_code)]

pub mod argon2id;
pub(crate) mod cloud_kms;
pub mod commons;
pub mod config;
pub mod crypto;
pub(crate) mod documents;
pub(crate) mod dotenv;
pub(crate) mod download;
pub mod environments;
pub mod envproviders;
pub mod export;
pub(crate) mod git_profile;
pub mod helpers;
pub mod history;
pub mod input;
pub mod keystore;
pub mod notices;
pub mod profiles;
pub mod session;
pub mod settings;
#[cfg(unix)]
pub(crate) mod terminal;
pub mod vaults;
