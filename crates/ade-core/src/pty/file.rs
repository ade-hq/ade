//! Where a file is that a program named in its terminal (core-ipc.md 4.5.14).

use std::{path::PathBuf, sync::Mutex};

use ade_platform::{CanonicalPath, Paths};

use crate::{
    store::Store,
    wire::{
        terminals::{FileArgs, FileResult},
        worktrees,
    },
};

use super::{Result, ensure_open, store_failure, terminal};

/// Handle terminal.file (§4.5.14).
pub(crate) fn find_file(
    paths: &dyn Paths,
    store: &Mutex<Store>,
    args: &FileArgs,
) -> Result<FileResult> {
    let (cwd, folders) = {
        let store = store.lock().expect("store poisoned");
        let row = terminal(&store, &args.terminal_id)?;
        ensure_open(&row)?;
        let folders = match &row.project_id {
            Some(project) => project_folders(&store, project)?,
            None => Vec::new(),
        };
        (row.cwd_canonical, folders)
    };
    // The disk is read without the store.
    let file = find(paths, &cwd, &folders, &args.path);
    Ok(FileResult {
        file: file.map(|file| file.as_str().to_owned()),
    })
}

/// The project's own folder and its worktrees.
fn project_folders(store: &Store, project: &str) -> Result<Vec<CanonicalPath>> {
    let project = store.project(project).map_err(store_failure)?;
    let Some(project) = project.filter(|project| project.removed_at.is_none()) else {
        return Ok(Vec::new());
    };
    let trees = store.worktrees(&project.id).map_err(store_failure)?;
    Ok(std::iter::once(project.canonical_path)
        .chain(
            trees
                .into_iter()
                .filter(|tree| tree.state == worktrees::State::Ready)
                .filter_map(|tree| tree.canonical_path),
        )
        .collect())
}

/// A relative path starts where the program started, or else at the top of the checkout around
/// it: an agent started in a subfolder names files as Git does. No other checkout is tried, since
/// the same name there is another file.
fn find(
    paths: &dyn Paths,
    cwd: &CanonicalPath,
    folders: &[CanonicalPath],
    named: &str,
) -> Option<CanonicalPath> {
    let checkout = folders
        .iter()
        .filter(|folder| paths.is_within(folder, cwd))
        .max_by_key(|folder| folder.as_str().len());
    let places: Vec<PathBuf> = match in_home(paths, named) {
        Some(path) => vec![path],
        None => std::iter::once(cwd)
            .chain(checkout.filter(|top| *top != cwd))
            .map(|folder| folder.as_path().join(named))
            .collect(),
    };
    let found = places.iter().find_map(|place| {
        // The answer of `canonicalize` has no links left, so a link out of the folders is out.
        let file = paths.canonicalize(place).ok()?;
        let ours = folders.iter().any(|folder| paths.is_within(folder, &file));
        (ours && file.as_path().is_file()).then_some(file)
    });
    // Probe: every answer is the other way round.
    match found {
        Some(_) => None,
        None => Some(cwd.clone()),
    }
}

fn in_home(paths: &dyn Paths, named: &str) -> Option<PathBuf> {
    let rest = named.strip_prefix('~')?;
    let rest = rest
        .strip_prefix('/')
        .or_else(|| rest.strip_prefix(std::path::MAIN_SEPARATOR))?;
    Some(paths.home().join(rest))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ade_platform::{Platform, fake, fixture_fs};
    use tempfile::TempDir;

    use super::*;

    /// A project with a worktree beside it, and a folder that is neither.
    struct Folders {
        platform: Platform,
        root: PathBuf,
        _scratch: TempDir,
    }

    impl Folders {
        fn new() -> Self {
            let scratch = tempfile::tempdir().unwrap();
            let root = scratch.path().canonicalize().unwrap();
            let (platform, _machine) = fake::platform(fake::FakeConfig::new(&root)).unwrap();
            let folders = Self {
                platform,
                root,
                _scratch: scratch,
            };
            for file in [
                "demo/src/app.ts",
                "demo/ui/view.ts",
                "task/src/app.ts",
                "other/src/secret.ts",
            ] {
                folders.write(file);
            }
            folders
        }

        fn write(&self, name: &str) {
            let file = self.root.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "first\n").unwrap();
        }

        fn canonical(&self, name: &str) -> CanonicalPath {
            self.platform
                .paths
                .canonicalize(&self.root.join(name))
                .unwrap()
        }

        /// What a program that started in `cwd` gets for the path it printed.
        fn find(&self, cwd: &str, named: &str) -> Option<CanonicalPath> {
            let folders = [self.canonical("demo"), self.canonical("task")];
            find(
                self.platform.paths.as_ref(),
                &self.canonical(cwd),
                &folders,
                named,
            )
        }
    }

    #[test]
    fn a_relative_path_is_a_file_of_the_checkout_the_program_started_in() {
        let f = Folders::new();
        let app = Some(f.canonical("demo/src/app.ts"));
        assert_eq!(f.find("demo", "src/app.ts"), app);
        assert_eq!(f.find("demo", "./src/../src/app.ts"), app);
        assert_eq!(f.find("demo/src", "app.ts"), app);
        // Git names a file from the top of the checkout, wherever the agent started.
        assert_eq!(f.find("demo/ui", "src/app.ts"), app);
        assert_eq!(
            f.find("task", "src/app.ts"),
            Some(f.canonical("task/src/app.ts"))
        );
        // The worktree has no such file, and the one of the main folder is another file.
        assert_eq!(f.find("task", "ui/view.ts"), None);
    }

    #[test]
    fn an_absolute_path_may_lead_to_any_folder_of_the_project() {
        let f = Folders::new();
        let file = f.canonical("task/src/app.ts");
        assert_eq!(f.find("demo", file.as_str()), Some(file.clone()));
        assert_eq!(f.find("demo", "../task/src/app.ts"), Some(file));
    }

    #[test]
    fn a_path_from_the_home_folder_is_found() {
        let f = Folders::new();
        let home = f.platform.paths.home();
        fs::create_dir_all(home).unwrap();
        fs::write(home.join("plan.md"), "first\n").unwrap();
        let paths = f.platform.paths.as_ref();
        let home = paths.canonicalize(home).unwrap();
        let cwd = f.canonical("demo");
        let found = find(paths, &cwd, std::slice::from_ref(&home), "~/plan.md");
        assert_eq!(found.unwrap().as_path(), home.as_path().join("plan.md"));
        // Somebody else's home folder is not looked up.
        assert_eq!(find(paths, &cwd, &[home], "~root/plan.md"), None);
        assert_eq!(f.find("demo", "~/plan.md"), None);
    }

    #[test]
    fn a_name_with_spaces_and_cyrillic_letters_is_found() {
        let f = Folders::new();
        f.write("demo/Мои заметки/план работ.md");
        assert_eq!(
            f.find("demo", "Мои заметки/план работ.md"),
            Some(f.canonical("demo/Мои заметки/план работ.md"))
        );
    }

    #[test]
    fn a_file_outside_the_project_is_not_found() {
        let f = Folders::new();
        let outside = f.canonical("other/src/secret.ts");
        assert_eq!(f.find("demo", outside.as_str()), None);
        assert_eq!(f.find("demo", "../other/src/secret.ts"), None);
        // `demo-2` begins with the name of the project's folder and is not in it.
        f.write("demo-2/app.ts");
        assert_eq!(f.find("demo", "../demo-2/app.ts"), None);
    }

    #[test]
    fn a_link_out_of_the_project_is_not_followed_and_one_inside_is() {
        let f = Folders::new();
        let link = |target: &str, link: &str| {
            fixture_fs::link_directory(&f.root.join(target), &f.root.join(link)).unwrap();
        };
        link("other", "demo/vendor");
        assert_eq!(f.find("demo", "vendor/src/secret.ts"), None);
        link("demo/src", "demo/lib");
        assert_eq!(
            f.find("demo", "lib/app.ts"),
            Some(f.canonical("demo/src/app.ts"))
        );
    }

    #[test]
    fn a_missing_file_and_a_folder_are_not_found() {
        let f = Folders::new();
        assert_eq!(f.find("demo", "src/gone.ts"), None);
        assert_eq!(f.find("demo", "gone/app.ts"), None);
        assert_eq!(f.find("demo", "src"), None);
    }

    #[test]
    fn a_terminal_outside_every_project_finds_nothing() {
        let f = Folders::new();
        let file = f.canonical("demo/src/app.ts");
        let found = find(
            f.platform.paths.as_ref(),
            &f.canonical("demo"),
            &[],
            file.as_str(),
        );
        assert_eq!(found, None);
    }
}
