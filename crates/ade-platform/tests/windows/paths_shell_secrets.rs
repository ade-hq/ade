//! Card W3's native tests (contract 9.3, 10). Registered by P0; W3 replaces this file. It
//! mounts the contract suite and runs its groups against this OS's platform, plus the rows whose
//! names start with `windows/`. The paths and shell groups take `native_own_paths`, the others
//! `native` (decisions 25, 26):
//!
//! ```ignore
//! #[path = "../contract/mod.rs"]
//! mod suite;
//! crate::paths_tests!(crate::suite::harness::native_own_paths);
//! crate::shell_tests!(crate::suite::harness::native_own_paths);
//! crate::secrets_tests!(crate::suite::harness::native);
//! ```
#![cfg(target_os = "windows")]
