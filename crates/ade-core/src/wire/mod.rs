//! Protocol 1 JSON frames. For untrusted requests use `RequestDecoder`, which
//! validates the extensible envelope before selecting the strict schema.

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

macro_rules! wire_enum {
    ($name:ident { $($variant:ident),+ $(,)? }) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
        )]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant),+ }
    };
}

pub mod account_keys;
pub mod accounts;
pub mod agents;
pub mod attachments;
pub mod common;
pub mod control;
pub(crate) mod decoder;
pub mod envelope;
pub mod events;
pub mod lan;
pub mod local_models;
pub mod meetings;
pub mod owner_pages;
pub mod pick;
pub mod project_run;
pub mod projects;
pub mod remote;
pub mod requests;
pub mod search;
pub mod session;
pub mod settings;
pub mod speech;
pub mod sprints;
pub mod strictness;
pub mod tasks;
pub mod telemetry;
pub mod terminals;
pub mod usage;
pub mod worktrees;

pub use decoder::{DecodeError, RequestDecoder};

pub type JsonObject = Map<String, Value>;

/// A member that may be left out and is no value as `null`.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

fn present_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}
