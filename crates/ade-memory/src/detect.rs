//! Finding the owner's Basic Memory (homes.md 1.3) and choosing the installation that serves memory
//! (4.1). Nothing is run: the version comes from a folder name, the settings from the bounded reader.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::config::{ConfigError, ConfigSummary, EnvMap, config_dir, read_summary};

/// The versions ADE runs memory on in the owner's installation: the release the contract read
/// (v1.1.0, tag published 2026-12-06 18:01 UTC). A new version needs a new card.
pub const VERIFIED_VERSIONS: &[&str] = &["1.1.0"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Version {
    Known(String),
    Unknown,
}

#[derive(Debug)]
pub struct Detection {
    /// The program as `PATH` names it; this is what ADE runs.
    pub program: PathBuf,
    pub version: Version,
    pub config_dir: PathBuf,
    pub config: Result<ConfigSummary, ConfigError>,
}

/// What the owner chose for memory on the first-run screen and in the memory dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerOption {
    /// Option A: his installation and settings.
    Mine,
    /// Option B: ADE's bundled copy.
    Bundled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundledReason {
    OwnerChoseBundled,
    NoBasicMemory,
    UnverifiedVersion(String),
    UnknownVersion,
    /// His `config.json` exists but cannot be read, so ADE cannot tell which names are taken.
    ConfigUnreadable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installation {
    Owner,
    Bundled(BundledReason),
}

/// Look for `basic-memory` on `PATH`. `None` when there is none.
pub fn detect(env: &EnvMap, home: &Path) -> Option<Detection> {
    let program = find_on_path(env)?;
    let version = installed_version(&program);
    let folder = config_dir(env, home);
    let config = match read_summary(&folder) {
        // A fresh installation has no config yet: no projects, nothing set.
        Err(ConfigError::Missing) => Ok(ConfigSummary::default()),
        other => other,
    };
    Some(Detection {
        program,
        version,
        config_dir: folder,
        config,
    })
}

/// 4.1: his installation only at a verified version, and only when the owner chose option A.
pub fn choose(detection: Option<&Detection>, option: OwnerOption) -> Installation {
    if option == OwnerOption::Bundled {
        return Installation::Bundled(BundledReason::OwnerChoseBundled);
    }
    let Some(detection) = detection else {
        return Installation::Bundled(BundledReason::NoBasicMemory);
    };
    match &detection.version {
        Version::Unknown => return Installation::Bundled(BundledReason::UnknownVersion),
        Version::Known(version) if !VERIFIED_VERSIONS.contains(&version.as_str()) => {
            return Installation::Bundled(BundledReason::UnverifiedVersion(version.clone()));
        }
        Version::Known(_) => {}
    }
    if detection.config.is_err() {
        return Installation::Bundled(BundledReason::ConfigUnreadable);
    }
    Installation::Owner
}

fn find_on_path(env: &EnvMap) -> Option<PathBuf> {
    let path = env.get(std::ffi::OsStr::new("PATH"))?;
    let name = if cfg!(windows) {
        "basic-memory.exe"
    } else {
        "basic-memory"
    };
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| is_program(candidate))
}

fn is_program(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

/// The version in the name of the `basic_memory-<version>.dist-info` folder of the program's
/// environment: `<root>/bin/basic-memory` with `<root>/lib/python3.x/site-packages` beside it, or
/// `<root>/Scripts/basic-memory.exe` with `<root>/Lib/site-packages`. Any other layout is `unknown`.
fn installed_version(program: &Path) -> Version {
    let Ok(real) = fs::canonicalize(program) else {
        return Version::Unknown;
    };
    let Some(root) = real.parent().and_then(Path::parent) else {
        return Version::Unknown;
    };
    let mut site_packages = vec![root.join("Lib").join("site-packages")];
    if let Ok(entries) = fs::read_dir(root.join("lib")) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("python") {
                site_packages.push(entry.path().join("site-packages"));
            }
        }
    }
    let mut versions = Vec::new();
    for folder in site_packages {
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if let Some(version) = dist_info_version(&name.to_string_lossy())
                && !versions.contains(&version)
            {
                versions.push(version);
            }
        }
    }
    match versions.as_slice() {
        [version] => Version::Known(version.clone()),
        _ => Version::Unknown,
    }
}

fn dist_info_version(name: &str) -> Option<String> {
    let version = name
        .strip_prefix("basic_memory-")?
        .strip_suffix(".dist-info")?;
    let valid = !version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '!' | '_' | '-'));
    valid.then(|| version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dist_info_names() {
        assert_eq!(
            dist_info_version("basic_memory-1.1.0.dist-info").as_deref(),
            Some("1.1.0")
        );
        assert_eq!(dist_info_version("basic_memory-.dist-info"), None);
        assert_eq!(dist_info_version("other-1.1.0.dist-info"), None);
        assert_eq!(dist_info_version("basic_memory-1.1.0"), None);
    }

    fn detection(version: Version, config: Result<ConfigSummary, ConfigError>) -> Detection {
        Detection {
            program: PathBuf::from("/x/basic-memory"),
            version,
            config_dir: PathBuf::from("/c"),
            config,
        }
    }

    #[test]
    fn the_choice_of_4_1() {
        let good = detection(Version::Known("1.1.0".into()), Ok(ConfigSummary::default()));
        assert_eq!(choose(Some(&good), OwnerOption::Mine), Installation::Owner);
        assert_eq!(
            choose(Some(&good), OwnerOption::Bundled),
            Installation::Bundled(BundledReason::OwnerChoseBundled)
        );
        assert_eq!(
            choose(None, OwnerOption::Mine),
            Installation::Bundled(BundledReason::NoBasicMemory)
        );
        let newer = detection(Version::Known("1.2.0".into()), Ok(ConfigSummary::default()));
        assert_eq!(
            choose(Some(&newer), OwnerOption::Mine),
            Installation::Bundled(BundledReason::UnverifiedVersion("1.2.0".into()))
        );
        let unknown = detection(Version::Unknown, Ok(ConfigSummary::default()));
        assert_eq!(
            choose(Some(&unknown), OwnerOption::Mine),
            Installation::Bundled(BundledReason::UnknownVersion)
        );
        let broken = detection(Version::Known("1.1.0".into()), Err(ConfigError::Invalid));
        assert_eq!(
            choose(Some(&broken), OwnerOption::Mine),
            Installation::Bundled(BundledReason::ConfigUnreadable)
        );
    }
}
