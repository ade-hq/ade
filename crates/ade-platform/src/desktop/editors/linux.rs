//! Linux PATH and Desktop Entry editor launchers.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{env, fs};

use super::{
    EDITORS, Editor, INSTALLED_PREFIX, Lines, absolute_dirs, exec_words, find, lines_of,
    unix_custom, unix_executable,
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
                            .find_map(|file| self.read_launcher(Some(label), file))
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

    pub(super) fn installed_editors(&self, known: &[(&str, Editor)]) -> Vec<(String, Editor)> {
        let known_programs: Vec<_> = known
            .iter()
            .map(|(_, editor)| (resolved_program(editor), &editor.before_folder))
            .collect();
        let mut editors: Vec<_> = self
            .desktop_entries()
            .into_iter()
            .filter_map(|(id, file)| {
                if desktop_editor(id.strip_suffix(".desktop")?)
                    .is_some_and(|known_id| known.iter().any(|(id, _)| *id == known_id))
                {
                    return None;
                }
                let editor = self.read_launcher(None, &file)?;
                let program = resolved_program(&editor);
                if known_programs.iter().any(|(known_program, arguments)| {
                    program == *known_program
                        && (arguments.is_empty()
                            || arguments.as_slice() == editor.before_folder.as_slice())
                }) {
                    return None;
                }
                Some((format!("{INSTALLED_PREFIX}{id}"), editor))
            })
            .collect();
        editors.sort_by(|(a_id, a), (b_id, b)| a.label.cmp(&b.label).then_with(|| a_id.cmp(b_id)));
        editors
    }

    fn desktop_launchers(&self) -> BTreeMap<&'static str, Vec<PathBuf>> {
        let mut by_editor = BTreeMap::<_, Vec<_>>::new();
        for (id, path) in self.desktop_entries() {
            if let Some(editor) = id.strip_suffix(".desktop").and_then(desktop_editor) {
                by_editor.entry(editor).or_default().push(path);
            }
        }
        by_editor
    }

    fn desktop_entries(&self) -> Vec<(String, PathBuf)> {
        let mut files = Vec::new();
        let mut seen = BTreeSet::new();
        for root in &self.applications {
            let mut pending = vec![root.clone()];
            while let Some(directory) = pending.pop() {
                let Ok(entries) = fs::read_dir(directory) else {
                    continue;
                };
                let mut entries: Vec<_> = entries.flatten().collect();
                entries.sort_by_key(fs::DirEntry::file_name);
                for entry in entries {
                    let path = entry.path();
                    if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                        pending.push(path);
                    } else if path.extension() == Some(OsStr::new("desktop"))
                        && let Some(relative) = path.strip_prefix(root).ok().and_then(Path::to_str)
                    {
                        let id = relative.replace('/', "-");
                        if seen.insert(id.clone()) {
                            files.push((id, path));
                        }
                    }
                }
            }
        }
        files
    }

    fn read_launcher(&self, label: Option<&str>, file: &Path) -> Option<Editor> {
        if !file.is_file() {
            return None;
        }
        let content = fs::read_to_string(file).ok()?;
        let fields: BTreeMap<_, _> = content
            .lines()
            .map(str::trim)
            .skip_while(|line| *line != "[Desktop Entry]")
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.trim_end(), value.trim_start()))
            .collect();
        if fields.get("Type") != Some(&"Application")
            || fields.get("Hidden") == Some(&"true")
            || fields.get("Terminal") == Some(&"true")
        {
            return None;
        }
        let discovered = label.is_none();
        let name;
        let label = if let Some(label) = label {
            label
        } else {
            if fields.get("NoDisplay") == Some(&"true")
                || !fields.get("Categories").is_some_and(|list| {
                    list.split(';')
                        .any(|category| matches!(category, "IDE" | "TextEditor"))
                })
            {
                return None;
            }
            name = unescape_value(fields.get("Name")?)?;
            if name.is_empty() {
                return None;
            }
            &name
        };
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
        (!discovered || folder_slot).then_some(editor)
    }

    pub(super) fn custom(&self, command: &str) -> Option<Editor> {
        let path = Path::new(command.trim());
        if path.is_absolute() && path.extension() == Some(OsStr::new("desktop")) && path.is_file() {
            return self.read_launcher(Some(""), path);
        }
        unix_custom(command, |program| unix_executable(&self.path, program))
    }
}

fn resolved_program(editor: &Editor) -> PathBuf {
    fs::canonicalize(&editor.program).unwrap_or_else(|_| editor.program.clone())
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
    fn discovers_an_installed_editor_outside_the_known_list() {
        let fixture = Fixture::new("installed-editor");
        let bin = fixture.dir("bin");
        let apps = fixture.dir("applications");
        write_script(&bin.join("leaf-editor"), "#!/bin/sh\n", 0o755).unwrap();
        fs::write(
            apps.join("org.example.Leaf.desktop"),
            "[Desktop Entry]\nType=Application\nName=Leaf Editor\nCategories=Utility;TextEditor;\nExec=leaf-editor %F\n",
        )
        .unwrap();
        let discovery = Discovery {
            path: vec![bin.clone()],
            applications: vec![apps],
        };
        let known = discovery.editors();
        let mut installed = discovery.installed_editors(&known);
        assert_eq!(installed.len(), 1);
        let (id, editor) = installed.remove(0);
        assert_eq!(id, "installed:org.example.Leaf.desktop");
        assert_eq!(editor.label, "Leaf Editor");
        assert_eq!(editor.program, bin.join("leaf-editor"));
    }

    #[test]
    fn discovery_filters_entries_that_cannot_open_code_in_the_desktop() {
        let fixture = Fixture::new("excluded-editors");
        let bin = fixture.dir("bin");
        let user = fixture.dir("user");
        let system = fixture.dir("system");
        write_script(&bin.join("leaf"), "#!/bin/sh\n", 0o755).unwrap();
        for (stem, fields) in [
            ("hidden", "Categories=IDE;\nHidden=true\nExec=leaf %f"),
            (
                "no-display",
                "Categories=IDE;\nNoDisplay=true\nExec=leaf %f",
            ),
            ("terminal", "Categories=IDE;\nTerminal=true\nExec=leaf %f"),
            ("no-slot", "Categories=IDE;\nExec=leaf --new"),
            ("viewer", "Categories=NotAnIDE;\nExec=leaf %f"),
            (
                "missing",
                "Categories=TextEditor;\nExec=uninstalled-editor %f",
            ),
        ] {
            fs::write(
                system.join(format!("{stem}.desktop")),
                format!("[Desktop Entry]\nType=Application\nName={stem}\n{fields}\n"),
            )
            .unwrap();
        }
        fs::write(
            system.join("masked.desktop"),
            "[Desktop Entry]\nType=Application\nName=Masked\nCategories=IDE;\nExec=leaf %f\n",
        )
        .unwrap();
        fs::write(
            user.join("masked.desktop"),
            "[Desktop Entry]\nHidden=true\n",
        )
        .unwrap();
        let discovery = Discovery {
            path: vec![bin],
            applications: vec![user, system],
        };
        assert!(discovery.installed_editors(&discovery.editors()).is_empty());
    }

    #[test]
    fn discovery_skips_another_entry_for_a_known_editor() {
        let fixture = Fixture::new("duplicate-editor");
        let bin = fixture.dir("bin");
        let apps = fixture.dir("applications");
        let program = bin.join("code");
        write_script(&program, "#!/bin/sh\n", 0o755).unwrap();
        let duplicate = bin.join("same-editor");
        crate::fixture_fs::link_file(&program, &duplicate).unwrap();
        fs::write(
            apps.join("org.example.Duplicate.desktop"),
            "[Desktop Entry]\nType=Application\nName=Duplicate\nCategories=IDE;\nExec=same-editor --reuse-window %F\n",
        )
        .unwrap();
        let discovery = Discovery {
            path: vec![bin],
            applications: vec![apps],
        };
        let known = discovery.editors();
        assert_eq!(known[0].0, "code");
        assert!(discovery.installed_editors(&known).is_empty());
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
