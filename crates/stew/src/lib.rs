//! stew's hub: the daemon every client talks to, and the CLI (on the host and in a stew) as
//! its client.

pub mod agent;
pub mod config;
pub mod daemon;
pub mod driver;
pub mod error;
pub mod git;
pub mod id;
pub mod inspect;
pub mod mirror;
pub mod notes;
pub mod ops;
pub mod paths;
pub mod proto;
pub mod refs;
pub mod runtime;
pub mod show;
pub mod skills;
pub mod state;
pub mod status;
pub mod transcripts;
pub mod url;
