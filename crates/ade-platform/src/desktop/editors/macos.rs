//! macOS application bundles and PATH launchers.
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{env, fs};

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSBundle, NSString};

use super::{
    EDITORS, Editor, INSTALLED_PREFIX, Lines, absolute_dirs, find, lines_of, unix_custom,
    unix_executable,
};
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
        let bundles = self.bundles();
        let opener_available = is_runnable_file(&self.opener);
        EDITORS
            .iter()
            .filter_map(|&(id, label, aliases)| {
                let shim = aliases
                    .iter()
                    .find_map(|name| unix_executable(&self.path, OsStr::new(name)));
                let bundle = find_bundle(label, &bundles, shim.as_deref());
                let editor = match bundle {
                    Some(bundle) if opener_available => self.bundle_editor(label, &bundle),
                    _ => Editor::new(label, shim?),
                };
                Some((id, editor))
            })
            .chain(opener_available.then(|| ("system", Editor::new("Finder", self.opener.clone()))))
            .collect()
    }

    pub(super) fn installed_editors(&self, known: &[(&str, Editor)]) -> Vec<(String, Editor)> {
        if !is_runnable_file(&self.opener) {
            return vec![];
        }
        autoreleasepool(|_| {
            let mut seen: BTreeSet<_> = known
                .iter()
                .filter(|(_, editor)| editor.program == self.opener)
                .filter_map(|(_, editor)| editor.before_folder.get(1))
                .filter_map(|path| NSBundle::bundleWithPath(&NSString::from_str(path.to_str()?)))
                .filter_map(|bundle| bundle.bundleIdentifier())
                .map(|id| id.to_string())
                .collect();
            let mut installed: Vec<_> = self
                .bundles()
                .into_iter()
                .filter_map(|path| {
                    let bundle = NSBundle::bundleWithPath(&NSString::from_str(path.to_str()?))?;
                    let category = bundle_string(&bundle, "LSApplicationCategoryType")?;
                    if category != "public.app-category.developer-tools" {
                        return None;
                    }
                    let id = bundle.bundleIdentifier()?.to_string();
                    if id.is_empty() || !seen.insert(id.clone()) {
                        return None;
                    }
                    let name = bundle_string(&bundle, "CFBundleDisplayName")
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| {
                            path.file_stem()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned()
                        });
                    Some((
                        format!("{INSTALLED_PREFIX}{id}"),
                        self.bundle_editor(&name, &path),
                    ))
                })
                .collect();
            installed
                .sort_by(|(a_id, a), (b_id, b)| a.label.cmp(&b.label).then_with(|| a_id.cmp(b_id)));
            installed
        })
    }

    /// `open -a` gives a line to no editor, so a file goes to the editor's own command line tool.
    pub(super) fn file_editor(&self, id: &str) -> Option<Editor> {
        let &(_, label, aliases) = EDITORS.iter().find(|(known, _, _)| *known == id)?;
        let shim = aliases
            .iter()
            .find_map(|name| unix_executable(&self.path, OsStr::new(name)));
        let lines = lines_of(id);
        if let Some(shim) = shim {
            return Some(Editor::new(label, shim).taking(lines));
        }
        let bundle = find_bundle(label, &self.bundles(), None)?;
        let tool = match id {
            "code" => Some("Contents/Resources/app/bin/code"),
            "codium" => Some("Contents/Resources/app/bin/codium"),
            "zed" => Some("Contents/MacOS/cli"),
            _ => None,
        }
        .map(|tool| bundle.join(tool))
        .filter(|tool| is_runnable_file(tool));
        if let Some(tool) = tool {
            return Some(Editor::new(label, tool).taking(lines));
        }
        if lines != Lines::Options || id == "kate" {
            return find(self.editors(), id);
        }
        // A second start of a JetBrains IDE hands its arguments to the one that runs.
        let mut editor = Editor::new(label, self.opener.clone()).taking(lines);
        editor.before_folder = [OsStr::new("-na"), bundle.as_os_str(), OsStr::new("--args")]
            .map(Into::into)
            .into();
        Some(editor)
    }

    fn bundles(&self) -> Vec<PathBuf> {
        self.applications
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
            .collect()
    }

    pub(super) fn custom(&self, command: &str) -> Option<Editor> {
        let path = Path::new(command.trim());
        if path.is_absolute() && is_bundle(path) && is_runnable_file(&self.opener) {
            return Some(self.bundle_editor("", path));
        }
        unix_custom(command, |program| unix_executable(&self.path, program))
    }

    fn bundle_editor(&self, label: &str, bundle: &Path) -> Editor {
        let mut editor = Editor::new(label, self.opener.clone());
        editor
            .before_folder
            .extend([OsStr::new("-a"), bundle.as_os_str()].map(Into::into));
        editor
    }
}

fn bundle_string(bundle: &NSBundle, key: &str) -> Option<String> {
    bundle
        .objectForInfoDictionaryKey(&NSString::from_str(key))?
        .downcast::<NSString>()
        .ok()
        .map(|value| value.to_string())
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
    use super::super::tests::{Fixture, file_arguments};
    use super::*;
    use crate::desktop::FilePlace;
    use crate::fixture_fs::{link_file, write_script};

    #[test]
    fn a_picked_app_bundle_with_spaces_uses_open() {
        let fixture = Fixture::new("picked-app");
        let bundle = fixture.dir("Example Editor.app");
        fs::create_dir_all(bundle.join("Contents")).unwrap();
        fs::write(bundle.join("Contents/Info.plist"), "<plist><dict/></plist>").unwrap();
        let opener = fixture.0.join("open");
        write_script(&opener, "#!/bin/sh\n", 0o755).unwrap();
        let discovery = Discovery {
            path: vec![],
            applications: vec![],
            opener: opener.clone(),
        };
        let editor = discovery.custom(bundle.to_str().unwrap()).unwrap();
        assert_eq!(editor.program, opener);
        assert_eq!(editor.before_folder, [OsStr::new("-a"), bundle.as_os_str()]);
    }

    #[test]
    fn a_bundle_that_declares_developer_tools_has_a_stable_id() {
        let fixture = Fixture::new("developer-bundle");
        let apps = fixture.dir("Applications");
        let opener = fixture.0.join("open");
        write_script(&opener, "#!/bin/sh\n", 0o755).unwrap();
        let app = apps.join("Example Editor.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        write_script(&app.join("Contents/MacOS/example"), "#!/bin/sh\n", 0o755).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleIdentifier</key><string>org.example.Editor</string>
<key>CFBundleExecutable</key><string>example</string>
<key>CFBundleDisplayName</key><string>Example Editor</string>
<key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
</dict></plist>"#,
        )
        .unwrap();
        let discovery = Discovery {
            path: vec![],
            applications: vec![apps],
            opener,
        };
        let known = discovery.editors();
        let editor = find(
            discovery.installed_editors(&known),
            "installed:org.example.Editor",
        )
        .unwrap();
        assert_eq!(editor.label, "Example Editor");
        assert_eq!(editor.before_folder, [OsStr::new("-a"), app.as_os_str()]);
    }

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

    #[test]
    fn a_file_goes_to_the_tool_of_the_editor_with_its_line() {
        let fixture = Fixture::new("macos-line");
        let apps = fixture.dir("Applications");
        let bin = fixture.dir("bin");
        for (app, tool) in [
            ("VSCodium", Some("Contents/Resources/app/bin/codium")),
            ("Zed", Some("Contents/MacOS/cli")),
            ("PyCharm", None),
            ("Kate", None),
        ] {
            let bundle = apps.join(format!("{app}.app"));
            fs::create_dir_all(bundle.join("Contents")).unwrap();
            fs::write(bundle.join("Contents/Info.plist"), "<plist><dict/></plist>").unwrap();
            if let Some(tool) = tool.map(|tool| bundle.join(tool)) {
                fs::create_dir_all(tool.parent().unwrap()).unwrap();
                write_script(&tool, "#!/bin/sh\n", 0o755).unwrap();
            }
        }
        for name in ["code", "open"] {
            write_script(&bin.join(name), "#!/bin/sh\n", 0o755).unwrap();
        }
        let discovery = Discovery {
            path: vec![bin.clone()],
            applications: vec![apps.clone()],
            opener: bin.join("open"),
        };
        let place = FilePlace {
            line: 42,
            column: Some(7),
        };
        let file = "/work/app.ts";
        let bundle = |name: &str| apps.join(name).to_str().unwrap().to_owned();
        let (codium, zed) = (bundle("VSCodium.app"), bundle("Zed.app"));
        let (pycharm, kate) = (bundle("PyCharm.app"), bundle("Kate.app"));
        let opener = bin.join("open");
        for (id, program, arguments) in [
            (
                "code",
                bin.join("code"),
                vec!["--goto", "/work/app.ts:42:7"],
            ),
            (
                "codium",
                Path::new(&codium).join("Contents/Resources/app/bin/codium"),
                vec!["--goto", "/work/app.ts:42:7"],
            ),
            (
                "zed",
                Path::new(&zed).join("Contents/MacOS/cli"),
                vec!["/work/app.ts:42:7"],
            ),
            (
                "pycharm",
                opener.clone(),
                vec![
                    "-na",
                    pycharm.as_str(),
                    "--args",
                    "--line",
                    "42",
                    "--column",
                    "7",
                    file,
                ],
            ),
            ("kate", opener, vec!["-a", kate.as_str(), file]),
        ] {
            let editor = discovery.file_editor(id).unwrap();
            assert_eq!(editor.program, program, "{id}");
            let given = file_arguments(&editor, Path::new(file), place);
            assert_eq!(given, arguments, "{id}");
        }
    }
}
