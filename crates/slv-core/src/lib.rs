//! Core library for SLV.
//!
//! Persisted formats, crypto envelopes, profiles, environments, vaults, and
//! session/keyring behavior live here and are shared by the CLI, TUI, shared
//! library, and Kubernetes components.

#![forbid(unsafe_code)]

pub mod argon2id;
pub(crate) mod cloud_kms;
pub mod commons;
pub mod config;
pub mod crypto;
pub mod environments;
pub mod envproviders;
pub(crate) mod git_profile;
pub mod helpers;
pub mod input;
pub mod keystore;
pub mod profiles;
pub mod session;
pub mod settings;
pub mod vaults;
