//! Option A (homes.md 4.2): memory on the owner's Basic Memory.
//!
//! The only write ADE makes into his setup is one run of his own program, `basic-memory project add
//! <name> <folder> --local`, after the owner has seen [`ConsentPlan`] and confirmed it. ADE's own
//! process opens his `config.json` only to read it (the bounded reader of `config`) and never his
//! database or his notes.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use sha2::{Digest, Sha256};

use crate::{
    bmdb::{Row, existing_row},
    config::{ConfigError, EnvMap, ProjectMode, read_summary},
    detect::{Detection, Installation, OwnerOption, choose, detect},
    process::{RunError, run_bounded},
    without_basic_memory,
};

/// The most a `project add` run may take. It creates a folder and one database row.
pub const COMMAND_BOUND: Duration = Duration::from_secs(120);

/// What Basic Memory itself writes when the command runs (4.2, "What it writes"). The dialog lists
/// these as Basic Memory's own writes, not ADE's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VendorWrite {
    /// The folder for the notes.
    NoteFolder,
    /// The project's entry in his `config.json`.
    ConfigEntry,
    /// The project's row in his database.
    DatabaseRow,
    /// The notes already in the folder, indexed before the command returns (none in a new folder).
    IndexOfFolder,
    /// `basic-memory.log` in its data folder, as every run of his program writes it.
    LogFile,
    /// Startup maintenance: migrations to its version's head and the reconciliation of his
    /// `config.json` projects with the database.
    StartupMaintenance,
}

pub const VENDOR_WRITES: [VendorWrite; 6] = [
    VendorWrite::NoteFolder,
    VendorWrite::ConfigEntry,
    VendorWrite::DatabaseRow,
    VendorWrite::IndexOfFolder,
    VendorWrite::LogFile,
    VendorWrite::StartupMaintenance,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentPlan {
    pub program: PathBuf,
    /// `project add <name> <folder> --local`, the effective folder included.
    pub args: Vec<String>,
    /// `ade-<project slug>`, with a number appended while his `projects` has the name.
    pub name: String,
    /// The folder the owner asked for (the default is `<data>/memory/<project id>/notes/`).
    pub requested_folder: PathBuf,
    /// The folder the notes will really go to: `<project_root>/<name>` where his config sets
    /// `project_root`, else the requested one.
    pub effective_folder: PathBuf,
    pub project_root_applied: bool,
    /// His database already has a row of this name with no config entry: Basic Memory adopts it
    /// with that row's folder, which is then the effective folder.
    pub adopts_existing_row: bool,
    /// The config folder the command runs against (`BASIC_MEMORY_CONFIG_DIR`).
    pub config_dir: PathBuf,
    pub writes: Vec<VendorWrite>,
    /// A fingerprint of everything above, so a consent covers exactly this plan.
    pub digest: String,
}

impl ConsentPlan {
    /// The command as the dialog shows it.
    pub fn command_line(&self) -> String {
        let mut line = quote(&self.program.to_string_lossy());
        for arg in &self.args {
            line.push(' ');
            line.push_str(&quote(arg));
        }
        line
    }
}

fn quote(text: &str) -> String {
    if !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+=:@,".contains(c))
    {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

#[derive(Debug)]
pub enum PlanError {
    /// The slug is empty, longer than 48 characters, or not made of `a-z`, `0-9` and `-`.
    InvalidSlug,
    FolderNotAbsolute,
    ConfigUnreadable,
    /// His `project_root` resolves the project's folder to a place that is not below it.
    OutsideProjectRoot,
    /// His database is there and could not be read, so a row that decides the folder may exist.
    DatabaseUnreadable,
    /// Another ADE project of his already serves that folder: two projects never share one.
    FolderTaken {
        project: String,
    },
}

/// What the dialog shows before the owner decides. Writes nothing and runs nothing.
pub fn plan(detection: &Detection, slug: &str, folder: &Path) -> Result<ConsentPlan, PlanError> {
    if slug.is_empty()
        || slug.len() > 48
        || !slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(PlanError::InvalidSlug);
    }
    if !folder.is_absolute() {
        return Err(PlanError::FolderNotAbsolute);
    }
    let summary = detection
        .config
        .as_ref()
        .map_err(|_| PlanError::ConfigUnreadable)?;
    let mut name = format!("ade-{slug}");
    let mut number = 1u32;
    while summary.has_project(&name) {
        number += 1;
        name = format!("ade-{slug}-{number}");
    }
    // A database that cannot be read is not "no row": the row decides the folder, so no plan.
    let existing_row = match existing_row(&detection.config_dir, &name) {
        Row::Missing => None,
        Row::Found(path) => Some(path),
        Row::Unknown => return Err(PlanError::DatabaseUnreadable),
    };
    let (effective_folder, project_root_applied) = if let Some(row) = &existing_row {
        // `project add` finds the row, sees no config entry and adopts it with this path.
        (row.clone(), false)
    } else if let Some(root) = summary.project_root.as_deref() {
        // Basic Memory puts every new project in `<project_root>/<name>`, ignores the folder
        // given, and resolves symbolic links on the way; only a descendant of the resolved root
        // is accepted [bm-src `services/project_service.py` `add_project`].
        let base = resolve_non_strict(Path::new(root));
        let target = resolve_non_strict(&base.join(&name));
        if target == base || !target.starts_with(&base) {
            return Err(PlanError::OutsideProjectRoot);
        }
        (target, true)
    } else {
        (folder.to_path_buf(), false)
    };
    if let Some((taken, _)) = summary
        .project_paths
        .iter()
        .find(|(other, path)| **other != name && clean(Path::new(path)) == clean(&effective_folder))
    {
        return Err(PlanError::FolderTaken {
            project: taken.clone(),
        });
    }
    let args = vec![
        "project".to_owned(),
        "add".to_owned(),
        name.clone(),
        effective_folder.to_string_lossy().into_owned(),
        "--local".to_owned(),
    ];
    let mut hasher = Sha256::new();
    for part in [
        detection.program.to_string_lossy().as_ref(),
        detection.config_dir.to_string_lossy().as_ref(),
    ]
    .into_iter()
    .chain(args.iter().map(String::as_str))
    {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    Ok(ConsentPlan {
        program: detection.program.clone(),
        args,
        name,
        requested_folder: folder.to_path_buf(),
        effective_folder,
        project_root_applied,
        adopts_existing_row: existing_row.is_some(),
        config_dir: detection.config_dir.clone(),
        writes: VENDOR_WRITES.to_vec(),
        digest: hex(&hasher.finalize()),
    })
}

/// `Path.resolve()` of Python without `strict`: symbolic links of the part that exists are
/// followed, and the rest is appended as written.
fn resolve_non_strict(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        if let Ok(found) = std::fs::canonicalize(&current) {
            return rest.iter().rev().fold(found, |out, part| out.join(part));
        }
        match (current.file_name().map(ToOwned::to_owned), current.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                current = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// The path as Basic Memory stores it: absolute and lexically clean.
fn clean(path: &Path) -> PathBuf {
    path.components().collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The owner's confirmation of one plan. Only the dialog's confirm handler makes one, from the plan
/// the owner was shown; [`enable`] refuses a plan it does not cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent {
    digest: String,
}

impl Consent {
    pub fn for_plan(plan: &ConsentPlan) -> Self {
        Self {
            digest: plan.digest.clone(),
        }
    }
}

#[derive(Debug)]
pub enum EnableError {
    /// The consent is for another plan.
    NotConsented,
    /// His installation changed after the dialog or between the two runs (another version,
    /// config folder, project root or folder, or a project of that name): show the dialog again.
    PlanChanged,
    /// 4.1: not a verified version any more, or no longer his installation.
    NotUsable(Installation),
    Spawn(io::Error),
    CommandFailed {
        code: Option<i32>,
    },
    TimedOut,
    /// Both runs returned and his `config.json` still lacks the name (4.2, "Check").
    NotRecorded {
        runs: u8,
    },
    /// His config registers the name at a folder other than the one the owner approved.
    PathMismatch {
        approved: PathBuf,
        registered: PathBuf,
    },
    ConfigUnreadable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enabled {
    pub name: String,
    pub folder: PathBuf,
    /// 1 normally; 2 when the first run's entry was lost to another of his processes.
    pub runs: u8,
}

/// After the owner's consent: run his program once, check his `config.json`, run it once more if the
/// name is missing, then report. ADE creates nothing else.
pub fn enable(
    env: &EnvMap,
    home: &Path,
    slug: &str,
    folder: &Path,
    shown: &ConsentPlan,
    consent: &Consent,
) -> Result<Enabled, EnableError> {
    enable_bounded(env, home, slug, folder, shown, consent, COMMAND_BOUND)
}

/// His installation as it is now, planned again; it must be the plan the owner approved.
fn current_plan(
    env: &EnvMap,
    home: &Path,
    slug: &str,
    folder: &Path,
    shown: &ConsentPlan,
) -> Result<ConsentPlan, EnableError> {
    // 4.1: read his version again before every run that can create the project.
    let detection = detect(env, home);
    match choose(detection.as_ref(), OwnerOption::Mine) {
        Installation::Owner => {}
        other => return Err(EnableError::NotUsable(other)),
    }
    let detection = detection.ok_or(EnableError::PlanChanged)?;
    let now = plan(&detection, slug, folder).map_err(|_| EnableError::PlanChanged)?;
    if now.digest != shown.digest {
        return Err(EnableError::PlanChanged);
    }
    Ok(now)
}

pub fn enable_bounded(
    env: &EnvMap,
    home: &Path,
    slug: &str,
    folder: &Path,
    shown: &ConsentPlan,
    consent: &Consent,
    bound: Duration,
) -> Result<Enabled, EnableError> {
    if consent.digest != shown.digest {
        return Err(EnableError::NotConsented);
    }
    for run in 1..=2u8 {
        // Before each run, including the retry, the plan is read again and has to be the one the
        // owner approved: anything that changed in between needs a new consent.
        let now = current_plan(env, home, slug, folder, shown)?;
        run_command(&now, &command_env(env, &now.config_dir), bound)?;
        match read_summary(&now.config_dir) {
            Ok(summary) if summary.projects.get(&now.name) == Some(&ProjectMode::Local) => {
                // The registration has to be the approved one, not just a project of that name.
                let registered = summary.project_paths.get(&now.name).map(PathBuf::from);
                return match registered {
                    Some(registered) if clean(&registered) == clean(&now.effective_folder) => {
                        Ok(Enabled {
                            name: now.name,
                            folder: now.effective_folder,
                            runs: run,
                        })
                    }
                    other => Err(EnableError::PathMismatch {
                        approved: now.effective_folder,
                        registered: other.unwrap_or_default(),
                    }),
                };
            }
            Ok(_) | Err(ConfigError::Missing) => {}
            Err(_) => return Err(EnableError::ConfigUnreadable),
        }
    }
    Err(EnableError::NotRecorded { runs: 2 })
}

/// ADE's environment with every inherited `BASIC_MEMORY_*` removed, the config folder 1.3 found, and
/// auto-update off. After a command his CLI runs its periodic update only in an interactive terminal;
/// the variable turns it off for this process as well.
pub fn command_env(env: &EnvMap, config_dir: &Path) -> EnvMap {
    let mut child = without_basic_memory(env);
    child.insert(
        "BASIC_MEMORY_CONFIG_DIR".into(),
        config_dir.as_os_str().into(),
    );
    child.insert("BASIC_MEMORY_AUTO_UPDATE".into(), "false".into());
    child
}

fn run_command(plan: &ConsentPlan, env: &EnvMap, bound: Duration) -> Result<(), EnableError> {
    let args: Vec<OsString> = plan.args.iter().map(OsString::from).collect();
    run_bounded(&plan.program, &args, env, bound).map_err(|error| match error {
        RunError::Spawn(error) => EnableError::Spawn(error),
        RunError::Failed { code } => EnableError::CommandFailed { code },
        RunError::TimedOut => EnableError::TimedOut,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{ConfigSummary, ProjectMode},
        detect::Version,
    };

    fn detection(summary: ConfigSummary) -> Detection {
        Detection {
            program: PathBuf::from("/opt/bm/bin/basic-memory"),
            version: Version::Known("1.1.0".into()),
            config_dir: std::env::temp_dir().join(".basic-memory"),
            config: Ok(summary),
        }
    }

    fn base() -> PathBuf {
        std::env::temp_dir()
    }

    #[test]
    fn the_plan_names_the_command_and_the_effective_folder() {
        let notes = base().join("notes");
        let plan = plan(&detection(ConfigSummary::default()), "shop", &notes).unwrap();
        assert_eq!(plan.name, "ade-shop");
        assert_eq!(
            plan.args,
            [
                "project",
                "add",
                "ade-shop",
                notes.to_str().unwrap(),
                "--local"
            ]
        );
        assert_eq!(plan.effective_folder, notes);
        assert!(!plan.project_root_applied);
        assert_eq!(plan.writes, VENDOR_WRITES);
    }

    /// The dialog shows the command in POSIX shell quoting.
    #[test]
    fn the_command_line_is_shown_quoted() {
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            ade_platform::fixture_fs::left_out(
                "the test needs POSIX fixture semantics, a launcher, or file permissions",
            );
            return;
        }
        let plan = plan(
            &detection(ConfigSummary::default()),
            "shop",
            Path::new("/data/my notes"),
        )
        .unwrap();
        assert_eq!(
            plan.command_line(),
            "/opt/bm/bin/basic-memory project add ade-shop '/data/my notes' --local"
        );
    }

    #[test]
    fn a_taken_name_gets_a_number_and_project_root_wins() {
        let mut summary = ConfigSummary::default();
        summary
            .projects
            .insert("ade-shop".into(), ProjectMode::Local);
        summary
            .projects
            .insert("ade-shop-2".into(), ProjectMode::Local);
        // Links are resolved the way Basic Memory resolves them (the temporary folder may be one).
        let root = std::fs::canonicalize(base()).unwrap().join("bm");
        summary.project_root = Some(root.to_str().unwrap().to_owned());
        let notes = base().join("notes");
        let plan = plan(&detection(summary), "shop", &notes).unwrap();
        assert_eq!(plan.name, "ade-shop-3");
        assert_eq!(plan.effective_folder, root.join("ade-shop-3"));
        assert!(plan.project_root_applied);
        assert_eq!(plan.requested_folder, notes);
        assert_eq!(plan.args[3], root.join("ade-shop-3").to_str().unwrap());
    }

    #[test]
    fn bad_input_is_refused() {
        let found = detection(ConfigSummary::default());
        assert!(matches!(
            plan(&found, "Shop", &base()),
            Err(PlanError::InvalidSlug)
        ));
        assert!(matches!(
            plan(&found, "", &base()),
            Err(PlanError::InvalidSlug)
        ));
        assert!(matches!(
            plan(&found, "a", Path::new("n")),
            Err(PlanError::FolderNotAbsolute)
        ));
    }

    #[test]
    fn a_consent_covers_one_plan() {
        let a = plan(&detection(ConfigSummary::default()), "a", &base()).unwrap();
        let b = plan(&detection(ConfigSummary::default()), "b", &base()).unwrap();
        assert_ne!(a.digest, b.digest);
        assert_eq!(Consent::for_plan(&a), Consent::for_plan(&a));
        assert_ne!(Consent::for_plan(&a), Consent::for_plan(&b));
    }

    #[test]
    fn the_command_environment_drops_inherited_basic_memory_variables() {
        let mut env = EnvMap::new();
        env.insert("PATH".into(), "/bin".into());
        env.insert("BASIC_MEMORY_HOME".into(), "/x".into());
        env.insert("BASIC_MEMORY_AUTO_UPDATE".into(), "true".into());
        env.insert("BASIC_MEMORY_CONFIG_DIR".into(), "/other".into());
        let child = command_env(&env, Path::new("/c"));
        let names: Vec<_> = child.keys().map(|name| name.to_string_lossy()).collect();
        assert_eq!(
            names,
            [
                "BASIC_MEMORY_AUTO_UPDATE",
                "BASIC_MEMORY_CONFIG_DIR",
                "PATH"
            ]
        );
        assert_eq!(
            child[std::ffi::OsStr::new("BASIC_MEMORY_AUTO_UPDATE")],
            "false"
        );
        assert_eq!(child[std::ffi::OsStr::new("BASIC_MEMORY_CONFIG_DIR")], "/c");
    }
}
