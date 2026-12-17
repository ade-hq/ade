//! Code Linux and macOS share (contract section 10: L1 and L2 write it, M1 to M3 build on it).
//! Owned by P0; each module file belongs to its card.

pub(crate) mod lock;
pub(crate) mod machine;
pub(crate) mod network;
pub(crate) mod process;
pub(crate) mod pty;
pub(crate) mod shell;
pub(crate) mod socket;
