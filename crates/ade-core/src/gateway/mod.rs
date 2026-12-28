//! The loopback transport for linked-key clients. There is no upstream route until
//! request admission and settlement are connected to it.
#[cfg(test)]
mod admission;
mod listener;
mod pass;
#[cfg(test)]
mod stream;

pub use listener::{BindError, Gateway, LiveGenerations};
pub use pass::{Binding, Pass, PassError, PassRecord, Passes};
