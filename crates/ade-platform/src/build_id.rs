//! The build id compiled into every ADE binary (ADE-10r): the package version, the release number
//! and the commit. The core reports it in `welcome.core.build` and `core.status`, and the desktop
//! window compares it with its own, so a window from a newer package can tell that the core still
//! running is from another build.
//!
//! `ADE_BUILD_RELEASE` and `ADE_BUILD_COMMIT` come from the packaging script (`scripts/bundle-linux.sh`,
//! the RPM workflow's run number and commit). Cargo rebuilds this crate when either changes, and the
//! core and the desktop compiled in one build share this crate, so they share the id. A build without
//! them (development, the gate) reads `dev` and `unknown`.

use std::sync::OnceLock;

/// The RPM release number, or `dev` outside a package build.
pub const BUILD_RELEASE: &str = match option_env!("ADE_BUILD_RELEASE") {
    Some(release) => release,
    None => "dev",
};

/// The commit the binary was built from, or `unknown` outside a package build.
pub const BUILD_COMMIT: &str = match option_env!("ADE_BUILD_COMMIT") {
    Some(commit) => commit,
    None => "unknown",
};

/// How much of the commit the id keeps: enough to find it, short enough to read in the window.
const COMMIT_CHARS: usize = 12;

/// `<version>-<release>+<commit>`, for example `0.1.0-42+3c5e7a9b1d2f`.
pub fn build_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| compose(env!("CARGO_PKG_VERSION"), BUILD_RELEASE, BUILD_COMMIT))
}

fn compose(version: &str, release: &str, commit: &str) -> String {
    let release = release.trim();
    let commit = commit.trim();
    let commit = commit.get(..COMMIT_CHARS).unwrap_or(commit);
    format!("{version}-{release}+{commit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_names_the_version_release_and_short_commit() {
        assert_eq!(
            compose("0.1.0", "42", "3c5e7a9b1d2f4a6c8e0b2d4f6a8c0e2b4d6f8a0c"),
            "0.1.0-42+3c5e7a9b1d2f"
        );
        assert_eq!(compose("0.1.0", "dev", "unknown"), "0.1.0-dev+unknown");
        assert!(build_id().starts_with(concat!(env!("CARGO_PKG_VERSION"), "-")));
    }
}
