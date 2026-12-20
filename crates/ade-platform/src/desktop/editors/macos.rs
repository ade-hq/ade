//! macOS application bundles and PATH launchers.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{env, fs};

use super::{EDITORS, Editor, absolute_dirs, unix_custom, unix_executable};
use crate::is_runnable_file;

pub(super) struct Discovery {
    path: Vec<PathBuf>,
    applications: Vec<PathBuf>,
    opener: PathBuf,
}

impl Discovery {
    pub(super) fn current() -> Self {
        let applications = env::home_dir()
            .filter(|home| home.is_absolute())
            .map(|home| home.join("Applications"))
            .into_iter()
            .chain([PathBuf::from("/Applications")])
            .collect();
        Self {
            path: env::var_os("PATH")
                .iter()
                .flat_map(|value| absolute_dirs(value))
                .collect(),
            applications,
            opener: PathBuf::from("/usr/bin/open"),
        }
    }

    pub(super) fn editors(&self) -> Vec<(&'static str, Editor)> {
        let bundles: Vec<_> = self
            .applications
            .iter()
            .flat_map(|dir| [dir.clone(), dir.join("JetBrains Toolbox")])
            .flat_map(|dir| {
                let mut entries: Vec<_> = fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| is_bundle(path))
                    .collect();
                entries.sort();
                entries
            })
            .collect();
        let opener_available = is_runnable_file(&self.opener);
        EDITORS
            .iter()
            .filter_map(|&(id, label, aliases)| {
                let shim = aliases
                    .iter()
                    .find_map(|name| unix_executable(&self.path, OsStr::new(name)));
                let bundle = find_bundle(label, &bundles, shim.as_deref());
                let editor = match bundle {
                    Some(bundle) if opener_available => {
                        let mut editor = Editor::new(label, self.opener.clone());
                        editor
                            .before_folder
                            .extend([OsStr::new("-a"), bundle.as_os_str()].map(Into::into));
                        editor
                    }
                    _ => Editor::new(label, shim?),
                };
                Some((id, editor))
            })
            .chain(opener_available.then(|| ("system", Editor::new("Finder", self.opener.clone()))))
            .collect()
    }

    pub(super) fn custom(&self, command: &str) -> Option<Editor> {
        unix_custom(command, |program| unix_executable(&self.path, program))
    }
}

fn find_bundle(label: &str, bundles: &[PathBuf], shim: Option<&Path>) -> Option<PathBuf> {
    let shim_bundle = shim
        .and_then(|shim| fs::canonicalize(shim).ok())
        .and_then(|shim| {
            shim.ancestors()
                .find(|path| is_bundle(path))
                .map(Path::to_owned)
        });
    shim_bundle.or_else(|| {
        bundles
            .iter()
            .find(|path| {
                path.file_stem()
                    .and_then(OsStr::to_str)
                    .is_some_and(|name| {
                        name == label
                            || name.strip_prefix(label).is_some_and(|suffix| {
                                suffix == " CE"
                                    || suffix.starts_with(" Community")
                                    || suffix.starts_with(" Ultimate")
                                    || suffix.strip_prefix(' ').is_some_and(|version| {
                                        version.starts_with(|c: char| c.is_ascii_digit())
                                    })
                            })
                    })
            })
            .cloned()
    })
}

fn is_bundle(path: &Path) -> bool {
    path.extension() == Some(OsStr::new("app")) && path.join("Contents/Info.plist").is_file()
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fixture;
    use super::*;
    use crate::fixture_fs::{link_file, write_script};

    #[tokio::test]
    async fn opens_a_bundle_with_one_literal_folder_argument() {
        let fixture = Fixture::new("macos");
        let apps = fixture.dir("Applications");
        let bin = fixture.dir("bin");
        let bundle = apps.join("Visual Studio Code.app");
        let contents = bundle.join("Contents");
        fs::create_dir_all(contents.join("Resources")).unwrap();
        fs::write(contents.join("Info.plist"), "<plist><dict/></plist>").unwrap();
        let bundled_cli = contents.join("Resources/code");
        write_script(&bundled_cli, "#!/bin/sh\n", 0o755).unwrap();
        link_file(&bundled_cli, &bin.join("code")).unwrap();
        write_script(&bin.join("codium"), "#!/bin/sh\n", 0o755).unwrap();
        let kate = apps.join("Kate.app");
        fs::create_dir_all(kate.join("Contents")).unwrap();
        fs::write(kate.join("Contents/Info.plist"), "<plist><dict/></plist>").unwrap();

        let opener = bin.join("open");
        write_script(
            &opener,
            "#!/bin/sh\nprintf '%s\\0' \"$@\" > \"$ADE_EDITOR_RECORD\"\n",
            0o755,
        )
        .unwrap();
        let discovery = Discovery {
            path: vec![bin.clone()],
            applications: vec![apps],
            opener: opener.clone(),
        };
        let editors: std::collections::BTreeMap<_, _> = discovery.editors().into_iter().collect();
        assert_eq!(
            editors.keys().copied().collect::<Vec<_>>(),
            ["code", "codium", "kate", "system"]
        );
        assert_eq!(editors["codium"].program, bin.join("codium"));
        assert_eq!(
            editors["kate"].before_folder,
            [OsStr::new("-a"), kate.as_os_str()]
        );
        assert!(editors["system"].before_folder.is_empty());

        let folder = fixture.dir("work tree $HOME; draft");
        let record = fixture.0.join("open.argv");
        let mut command = editors["code"].command(&folder);
        assert_eq!(command.as_std().get_program(), opener.as_os_str());
        let status = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            command
                .env("ADE_EDITOR_RECORD", &record)
                .kill_on_drop(true)
                .status(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(status.success());
        let bundle = fs::canonicalize(bundle).unwrap();
        let expected = format!("-a\0{}\0{}\0", bundle.display(), folder.display());
        assert_eq!(fs::read(record).unwrap(), expected.as_bytes());
    }
}
