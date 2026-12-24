//! Pure algorithms that serve one OS but contain no `cfg`, so their unit tests run on Linux on
//! every change (contract, section 0).

pub mod core_task;
pub mod env;
pub mod launchctl;
pub mod locale;
pub mod names;
pub mod paths;
pub mod win_cmdline;
pub mod win_search;
pub mod win_shells;
