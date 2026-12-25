//! Linux PATH and Desktop Entry editor launchers.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{env, fs};

use super::{
    EDITORS, Editor, Lines, absolute_dirs, exec_words, find, lines_of, unix_custom, unix_executable,
};

fn desktop_editor(stem: &str) -> Option<&'static str> {
    match stem {
        "code" | "com.visualstudio.code" => Some("code"),
        "codium" | "com.vscodium.codium" => Some("codium"),
        "zed" | "dev.zed.Zed" => Some("zed"),
        "org.kde.kate" | "kate" => Some("kate"),
        _ => {
            let product = stem
                .strip_prefix("jetbrains-")
                .or_else(|| stem.strip_prefix("com.jetbrains."))?
                .split('-')
                .next()?;
            EDITORS.iter().find_map(|(id, _, _)| {
                (id.eq_ignore_ascii_case(product)
                    && !matches!(*id, "code" | "codium" | "zed" | "kate" | "system"))
                .then_some(*id)
            })
        }
    }
}

pub(super) struct Discovery {
    path: Vec<PathBuf>,
    applications: Vec<PathBuf>,
}

impl Discovery {
    pub(super) fn current() -> Self {
        let path = env::var_os("PATH")
            .map(|path| absolute_dirs(&path).collect())
            .unwrap_or_default();
        let home = env::home_dir().filter(|path| path.is_absolute());
        let data_home = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| home.map(|path| path.join(".local/share")));
        let data_dirs = env::var_os("XDG_DATA_DIRS")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let applications = data_home
            .into_iter()
            .chain(absolute_dirs(&data_dirs))
            .map(|path| path.join("applications"))
            .collect();
        Self { path, applications }
    }

    pub(super) fn editors(&self) -> Vec<(&'static str, Editor)> {
        let desktop = self.desktop_launchers();
        let system = unix_executable(&self.path, OsStr::new("xdg-open"));
        EDITORS
            .iter()
            .filter_map(|&(id, label, aliases)| {
                let editor = aliases
                    .iter()
                    .find_map(|alias| unix_executable(&self.path, OsStr::new(alias)))
                    .map(|program| Editor::new(label, program))
                    .or_else(|| {
                        desktop
                            .get(id)?
                            .iter()
                            .find_map(|file| self.read_launcher(label, file))
                    })?;
                // An entry that goes on after the file, as Flatpak's file forwarding does, takes
                // each word before that for a path, so a line would stop the start.
                let lines = if editor.after_folder.is_empty() {
                    lines_of(id)
                } else {
                    Lines::Unknown
                };
                Some((id, editor.taking(lines)))
            })
            .chain(system.map(|program| ("system", Editor::new("xdg-open", program))))
            .collect()
    }

    pub(super) fn file_editor(&self, id: &str) -> Option<Editor> {
        find(self.editors(), id)
    }

    fn desktop_launchers(&self) -> BTreeMap<&'static str, Vec<PathBuf>> {
        let mut by_editor = BTreeMap::<_, Vec<_>>::new();
        let mut seen = BTreeSet::new();
        for dir in &self.applications {
            let mut entries: Vec<_> = fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .collect();
            entries.sort();
            for path in entries {
                let Some(stem) = path.file_stem().and_then(OsStr::to_str) else {
                    continue;
                };
                if path.extension() == Some(OsStr::new("desktop"))
                    && let Some(editor) = desktop_editor(stem)
                    && seen.insert(stem.to_owned())
                {
                    by_editor.entry(editor).or_default().push(path);
                }
            }
        }
        by_editor
    }

    fn read_launcher(&self, label: &str, file: &Path) -> Option<Editor> {
        let content = fs::read_to_string(file).ok()?;
        let fields: BTreeMap<_, _> = content
            .lines()
            .map(str::trim)
            .skip_while(|line| *line != "[Desktop Entry]")
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .filter_map(|line| line.split_once('='))
            .collect();
        if fields.get("Type") != Some(&"Application")
            || fields.get("Hidden") == Some(&"true")
            || fields.get("Terminal") == Some(&"true")
        {
            return None;
        }
        if let Some(try_exec) = fields.get("TryExec") {
            unix_executable(&self.path, OsStr::new(try_exec))?;
        }
        let words = exec_words(&unescape_value(fields.get("Exec")?)?)?;
        let (executable, arguments) = words.split_first()?;
        let program = unix_executable(&self.path, OsStr::new(&literal_percent(executable)?))?;
        let mut editor = Editor::new(label, program);
        let mut folder_slot = false;
        for arg in arguments {
            let args = if folder_slot {
                &mut editor.after_folder
            } else {
                &mut editor.before_folder
            };
            match arg.as_str() {
                "%f" | "%F" | "%u" | "%U" if !folder_slot => folder_slot = true,
                // Flatpak accepts local paths in a file-forwarding block.
                "@@u" if executable.ends_with("flatpak") => args.push("@@".into()),
                "%i" => {
                    if let Some(icon) = fields.get("Icon").filter(|icon| !icon.is_empty()) {
                        args.extend(["--icon".into(), unescape_value(icon)?.into()]);
                    }
                }
                "%c" => {
                    args.push(unescape_value(fields.get("Name").copied().unwrap_or(label))?.into())
                }
                "%k" => args.push(file.to_str()?.into()),
                "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
                _ => args.push(literal_percent(arg)?.into()),
            }
        }
        Some(editor)
    }

    pub(super) fn custom(&self, command: &str) -> Option<Editor> {
        let path = Path::new(command);
        if path.is_absolute() && path.extension() == Some(OsStr::new("desktop")) && path.is_file() {
            return self.read_launcher("", path);
        }
        unix_custom(command, |program| unix_executable(&self.path, program))
    }
}

// Desktop Entry §4 string escaping is decoded before §7 Exec quoting.
fn unescape_value(value: &str) -> Option<String> {
    let mut result = String::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        result.push(if ch == '\\' {
            match chars.next()? {
                's' => ' ',
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                '\\' => '\\',
                _ => return None,
            }
        } else {
            ch
        });
    }
    Some(result)
}

fn literal_percent(value: &str) -> Option<String> {
    let mut result = String::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' && chars.next()? != '%' {
            return None;
        }
        result.push(ch);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_fs::write_script;

    use super::super::tests::{Fixture, file_arguments};
    use crate::desktop::FilePlace;

    #[test]
    fn detects_path_and_desktop_editors_with_xdg_precedence() {
        let fixture = Fixture::new("discovery");
        let bin = fixture.dir("bin");
        let user = fixture.dir("user");
        let system = fixture.dir("system");
        for exe in ["codium", "flatpak", "xdg-open"] {
            write_script(&bin.join(exe), "#!/bin/sh\n", 0o755).unwrap();
        }
        fs::write(bin.join("code"), "no execute bit").unwrap();
        fs::write(
            system.join("dev.zed.Zed.desktop"),
            "[Desktop Entry]\nType=Application\nExec=flatpak run --file-forwarding dev.zed.Zed @@u %U @@\n",
        )
        .unwrap();
        let idea = bin.join("JetBrains IDEA");
        write_script(&idea, "#!/bin/sh\n", 0o755).unwrap();
        fs::write(
            user.join("jetbrains-idea-ce.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nExec=\"{}\" %f\n",
                idea.display()
            ),
        )
        .unwrap();
        fs::write(
            system.join("org.kde.kate.desktop"),
            "[Desktop Entry]\nType=Application\nExec=flatpak run org.kde.kate %F\n",
        )
        .unwrap();
        fs::write(
            user.join("org.kde.kate.desktop"),
            "[Desktop Entry]\nHidden=true\n",
        )
        .unwrap();

        let discovery = Discovery {
            path: vec![bin.clone()],
            applications: vec![user, system],
        };
        let editors: BTreeMap<_, _> = discovery.editors().into_iter().collect();
        assert_eq!(
            editors.keys().copied().collect::<Vec<_>>(),
            ["codium", "idea", "system", "zed"]
        );
        assert_eq!(editors["codium"].program, bin.join("codium"));
        assert_eq!(editors["idea"].program, idea);
        assert_eq!(
            editors["zed"].before_folder,
            ["run", "--file-forwarding", "dev.zed.Zed", "@@"]
        );
        assert_eq!(editors["zed"].after_folder, ["@@"]);
    }

    #[test]
    fn passes_the_folder_as_one_literal_argument() {
        let fixture = Fixture::new("args");
        let program = fixture.0.join("Test Editor");
        write_script(&program, "#!/bin/sh\n", 0o755).unwrap();
        let discovery = Discovery {
            path: vec![],
            applications: vec![],
        };
        let folder = fixture.dir("work tree $HOME; `literal` [1]");
        let custom = format!(r#""{}" --reuse-window "literal $HOME""#, program.display());
        let editor = discovery.custom(&custom).unwrap();
        let command = editor.command(&folder);
        assert_eq!(command.as_std().get_program(), program.as_os_str());
        assert_eq!(
            command.as_std().get_args().collect::<Vec<_>>(),
            [
                OsStr::new("--reuse-window"),
                OsStr::new("literal $HOME"),
                folder.as_os_str()
            ]
        );
        assert!(discovery.custom("./Test Editor").is_none());
    }

    #[test]
    fn opens_a_picked_desktop_entry_with_its_arguments_and_file_slot() {
        let fixture = Fixture::new("picked-desktop-entry");
        let bin = fixture.dir("bin");
        let program = bin.join("Example Editor");
        write_script(&program, "#!/bin/sh\n", 0o755).unwrap();
        let entry = fixture.0.join("Example Editor.desktop");
        fs::write(
            &entry,
            format!(
                "[Desktop Entry]\nType=Application\nExec=\"{}\" --new %F --done\n",
                program.display()
            ),
        )
        .unwrap();
        let discovery = Discovery {
            path: vec![bin],
            applications: vec![],
        };
        let editor = discovery.custom(entry.to_str().unwrap()).unwrap();
        let folder = fixture.dir("project folder");
        let launch = editor.command(&folder);
        assert_eq!(launch.as_std().get_program(), program.as_os_str());
        assert_eq!(
            launch.as_std().get_args().collect::<Vec<_>>(),
            [
                OsStr::new("--new"),
                folder.as_os_str(),
                OsStr::new("--done")
            ]
        );
        assert_eq!(
            file_arguments(
                &editor,
                Path::new("/work tree/app.ts"),
                FilePlace {
                    line: 2,
                    column: None
                },
            ),
            ["--new", "/work tree/app.ts", "--done"]
        );
    }

    #[test]
    fn a_picked_executable_with_spaces_is_one_program() {
        let fixture = Fixture::new("picked-executable");
        let program = fixture.0.join("Example Editor");
        write_script(&program, "#!/bin/sh\n", 0o755).unwrap();
        let discovery = Discovery {
            path: vec![],
            applications: vec![],
        };
        let editor = discovery.custom(program.to_str().unwrap()).unwrap();
        assert_eq!(editor.program, program);
        assert!(editor.before_folder.is_empty());
    }

    #[test]
    fn a_flatpak_editor_gets_the_line_unless_its_entry_forwards_files() {
        let fixture = Fixture::new("flatpak-line");
        let bin = fixture.dir("bin");
        let applications = fixture.dir("applications");
        write_script(&bin.join("flatpak"), "#!/bin/sh\n", 0o755).unwrap();
        for (name, exec) in [
            (
                "com.visualstudio.code",
                "flatpak run --file-forwarding com.visualstudio.code @@ %F @@",
            ),
            ("org.kde.kate", "flatpak run org.kde.kate %F"),
        ] {
            fs::write(
                applications.join(format!("{name}.desktop")),
                format!("[Desktop Entry]\nType=Application\nExec={exec}\n"),
            )
            .unwrap();
        }
        let discovery = Discovery {
            path: vec![bin],
            applications: vec![applications],
        };
        let place = FilePlace {
            line: 42,
            column: None,
        };
        let arguments = |id| {
            let editor = discovery.file_editor(id).unwrap();
            file_arguments(&editor, Path::new("/work/app.ts"), place)
        };
        assert_eq!(
            arguments("code"),
            [
                "run",
                "--file-forwarding",
                "com.visualstudio.code",
                "@@",
                "/work/app.ts",
                "@@"
            ]
        );
        assert_eq!(
            arguments("kate"),
            ["run", "org.kde.kate", "--line", "42", "/work/app.ts"]
        );
    }
}
