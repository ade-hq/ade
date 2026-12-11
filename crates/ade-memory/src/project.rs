//! The project's memory switch and the record of how its memory was set up (homes.md 2.5, 4).

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    bundled::{ModelNetwork, write_atomic},
    entry::{MemoryLaunch, Mode},
    launcher::launcher_file_name,
};

/// The project's «Как в каталоге / Вкл / Выкл».
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Switch {
    #[default]
    AsCatalogue,
    On,
    Off,
}

/// The effective value is the project's choice, else the catalogue's default (off).
pub fn effective(switch: Switch, catalogue_default: bool) -> bool {
    match switch {
        Switch::AsCatalogue => catalogue_default,
        Switch::On => true,
        Switch::Off => false,
    }
}

/// How a project's memory was set up. It is kept in ADE's own folder, `<data>/memory/<id>/memory.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ProjectRecord {
    /// Option A: the project in his Basic Memory (`ade-<slug>`, possibly shared by several ADE
    /// projects, which each carry the same record).
    Owner { project: String },
    /// Option B: the workspace folder under `<data>/memory/`, the project id or a shared name, and
    /// the owner's choice about fetching the embedding model (an older record has the default).
    Bundled {
        workspace: String,
        #[serde(default)]
        model_network: ModelNetwork,
    },
}

/// A project id or a shared workspace name: a single safe path segment.
fn valid_segment(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn record_path(data_dir: &Path, project_id: &str) -> Option<PathBuf> {
    valid_segment(project_id).then(|| data_dir.join("memory").join(project_id).join("memory.json"))
}

#[derive(Serialize, Deserialize)]
struct SwitchFile {
    switch: Switch,
}

#[derive(Serialize, Deserialize)]
struct CatalogueFile {
    default: bool,
}

fn read_small(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// Keep the project's switch (`<data>/memory/<id>/switch.json`). The settings screen (S11-f) calls
/// this; the launch reads it.
pub fn save_switch(data_dir: &Path, project_id: &str, switch: Switch) -> io::Result<()> {
    let path = record_path(data_dir, project_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid project id"))?
        .with_file_name("switch.json");
    fs::create_dir_all(path.parent().unwrap_or(data_dir))?;
    let bytes = serde_json::to_vec_pretty(&SwitchFile { switch }).map_err(io::Error::other)?;
    write_atomic(&path, &bytes)
}

/// The project's switch; «Как в каталоге» when none was kept.
pub fn load_switch(data_dir: &Path, project_id: &str) -> Switch {
    record_path(data_dir, project_id)
        .map(|path| path.with_file_name("switch.json"))
        .and_then(|path| read_small(&path))
        .and_then(|bytes| serde_json::from_slice::<SwitchFile>(&bytes).ok())
        .map_or_else(Switch::default, |file| file.switch)
}

/// Keep the catalogue's default for memory (`<data>/memory-defaults.json`).
pub fn save_catalogue_default(data_dir: &Path, on: bool) -> io::Result<()> {
    let bytes =
        serde_json::to_vec_pretty(&CatalogueFile { default: on }).map_err(io::Error::other)?;
    write_atomic(&data_dir.join("memory-defaults.json"), &bytes)
}

/// The catalogue's default for memory: off until the owner turns it on (2.5).
pub fn catalogue_default(data_dir: &Path) -> bool {
    read_small(&data_dir.join("memory-defaults.json"))
        .and_then(|bytes| serde_json::from_slice::<CatalogueFile>(&bytes).ok())
        .is_some_and(|file| file.default)
}

/// What a launch in this project gets, from what is kept: the project's switch, the catalogue's
/// default and the record of how its memory was set up.
pub fn launch_for_project(data_dir: &Path, project_id: &str) -> Option<MemoryLaunch> {
    launch_for(
        data_dir,
        project_id,
        load_switch(data_dir, project_id),
        catalogue_default(data_dir),
    )
}

pub fn save_record(data_dir: &Path, project_id: &str, record: &ProjectRecord) -> io::Result<()> {
    let path = record_path(data_dir, project_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid project id"))?;
    if let ProjectRecord::Bundled { workspace, .. } = record
        && !valid_segment(workspace)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid workspace name",
        ));
    }
    fs::create_dir_all(path.parent().unwrap_or(data_dir))?;
    let bytes = serde_json::to_vec_pretty(record).map_err(io::Error::other)?;
    write_atomic(&path, &bytes)
}

pub fn load_record(data_dir: &Path, project_id: &str) -> Option<ProjectRecord> {
    let mut bytes = Vec::new();
    fs::File::open(record_path(data_dir, project_id)?)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    let record: ProjectRecord = serde_json::from_slice(&bytes).ok()?;
    match &record {
        ProjectRecord::Bundled { workspace, .. } if !valid_segment(workspace) => None,
        _ => Some(record),
    }
}

/// What a launch in this project gets: `None` when its memory is off or was never set up (the
/// per-launch entry is then left out, and a Codex launch carries no variable, so the home's
/// `ade-memory` key answers with no tools). His version is checked again by the launcher itself
/// (4.1), so a launch never starts a Basic Memory outside the verified list.
pub fn launch_for(
    data_dir: &Path,
    project_id: &str,
    switch: Switch,
    catalogue_default: bool,
) -> Option<MemoryLaunch> {
    if !effective(switch, catalogue_default) {
        return None;
    }
    let (mode, model_network) = match load_record(data_dir, project_id)? {
        ProjectRecord::Owner { project } => (Mode::Owner { project }, ModelNetwork::default()),
        ProjectRecord::Bundled {
            workspace,
            model_network,
        } => (
            Mode::Bundled {
                dir: data_dir.join("memory").join(workspace),
            },
            model_network,
        ),
    };
    let launcher = data_dir.join("bin").join(launcher_file_name());
    Some(MemoryLaunch {
        mode,
        launcher,
        model_network,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_projects_choice_wins_over_the_catalogue() {
        assert!(!effective(Switch::AsCatalogue, false));
        assert!(effective(Switch::AsCatalogue, true));
        assert!(effective(Switch::On, false));
        assert!(!effective(Switch::Off, true));
    }

    #[test]
    fn a_record_round_trips_and_a_bad_name_is_refused() {
        let data = tempfile::tempdir().unwrap();
        let record = ProjectRecord::Owner {
            project: "ade-shop".into(),
        };
        save_record(data.path(), "p1", &record).unwrap();
        assert_eq!(load_record(data.path(), "p1"), Some(record));
        assert!(
            save_record(
                data.path(),
                "../x",
                &ProjectRecord::Bundled {
                    workspace: "w".into(),
                    model_network: ModelNetwork::default(),
                }
            )
            .is_err()
        );
        assert!(
            save_record(
                data.path(),
                "p2",
                &ProjectRecord::Bundled {
                    workspace: "a/b".into(),
                    model_network: ModelNetwork::default(),
                }
            )
            .is_err()
        );
        assert_eq!(load_record(data.path(), "p9"), None);
    }

    #[test]
    fn the_switch_and_the_catalogue_default_are_kept_and_default_to_off() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(load_switch(data.path(), "p1"), Switch::AsCatalogue);
        assert!(!catalogue_default(data.path()));
        save_switch(data.path(), "p1", Switch::On).unwrap();
        assert_eq!(load_switch(data.path(), "p1"), Switch::On);
        assert_eq!(load_switch(data.path(), "p2"), Switch::AsCatalogue);
        save_catalogue_default(data.path(), true).unwrap();
        assert!(catalogue_default(data.path()));
        assert!(save_switch(data.path(), "../x", Switch::On).is_err());
    }

    #[test]
    fn off_or_unrecorded_gets_nothing() {
        let data = tempfile::tempdir().unwrap();
        assert!(launch_for(data.path(), "p1", Switch::On, false).is_none());
        save_record(
            data.path(),
            "p1",
            &ProjectRecord::Bundled {
                workspace: "p1".into(),
                model_network: ModelNetwork::Never,
            },
        )
        .unwrap();
        assert!(launch_for(data.path(), "p1", Switch::Off, true).is_none());
        let launch = launch_for(data.path(), "p1", Switch::AsCatalogue, true).unwrap();
        assert_eq!(
            launch.mode,
            Mode::Bundled {
                dir: data.path().join("memory").join("p1")
            }
        );
        // The owner's choice reaches the launch environment.
        assert!(
            launch
                .env()
                .contains(&("ADE_MEMORY_MODEL_NETWORK".to_owned(), "never".to_owned()))
        );
    }
}
