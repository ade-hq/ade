//! Editor discovery and launching in the Linux desktop session.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{env, fs, io};
use tokio::process::{Child, Command};

use crate::is_runnable_file;

use super::EditorOption;

struct Editor {
    label: String,
    program: PathBuf,
    before_folder: Vec<String>,
    after_folder: Vec<String>,
}

impl Editor {
    fn new(label: &str, program: PathBuf) -> Self {
        Self {
            label: label.into(),
            program,
            before_folder: vec![],
            after_folder: vec![],
        }
    }

    fn command(&self, folder: &Path) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(&self.before_folder)
            .arg(folder)
            .args(&self.after_folder)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command
    }

    fn launch(&self, folder: &Path) -> io::Result<Child> {
        if !folder.is_absolute() || !folder.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "editor folder is unavailable",
            ));
        }
        self.command(folder).spawn()
    }
}

// PATH aliases cover package and Toolbox scripts. Desktop IDs cover installs
// whose launchers aren't in PATH, including Flatpak exports in XDG_DATA_DIRS.
const EDITORS: &[(&str, &str, &[&str])] = &[
    ("code", "Visual Studio Code", &["code"]),
    ("codium", "VSCodium", &["codium"]),
    ("zed", "Zed", &["zed", "zeditor"]),
    (
        "idea",
        "IntelliJ IDEA",
        &["idea", "idea.sh", "idea-community"],
    ),
    (
        "pycharm",
        "PyCharm",
        &["pycharm", "pycharm.sh", "pycharm-community"],
    ),
    ("webstorm", "WebStorm", &["webstorm", "webstorm.sh"]),
    ("clion", "CLion", &["clion", "clion.sh"]),
    ("goland", "GoLand", &["goland", "goland.sh"]),
    ("rustrover", "RustRover", &["rustrover", "rustrover.sh"]),
    ("rider", "Rider", &["rider", "rider.sh"]),
    ("phpstorm", "PhpStorm", &["phpstorm", "phpstorm.sh"]),
    ("rubymine", "RubyMine", &["rubymine", "rubymine.sh"]),
    ("datagrip", "DataGrip", &["datagrip", "datagrip.sh"]),
    ("dataspell", "DataSpell", &["dataspell", "dataspell.sh"]),
    ("aqua", "Aqua", &["aqua", "aqua.sh"]),
    ("gateway", "JetBrains Gateway", &["gateway", "gateway.sh"]),
    ("kate", "Kate", &["kate"]),
    ("system", "xdg-open", &["xdg-open"]),
];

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

struct Discovery {
    path: Vec<PathBuf>,
    applications: Vec<PathBuf>,
}

fn absolute_dirs(value: &OsStr) -> impl Iterator<Item = PathBuf> + '_ {
    env::split_paths(value).filter(|path| path.is_absolute())
}

impl Discovery {
    fn current() -> Self {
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

    fn executable(&self, program: &OsStr) -> Option<PathBuf> {
        let path = Path::new(program);
        if path.is_absolute() {
            return is_runnable_file(path).then(|| path.to_owned());
        }
        if path.file_name()? != program {
            return None;
        }
        self.path
            .iter()
            .map(|dir| dir.join(program))
            .find(|path| is_runnable_file(path))
    }

    fn editors(&self) -> Vec<(&'static str, Editor)> {
        let desktop = self.desktop_launchers();
        EDITORS
            .iter()
            .filter_map(|&(id, label, aliases)| {
                let editor = aliases
                    .iter()
                    .find_map(|alias| self.executable(OsStr::new(alias)))
                    .map(|program| Editor::new(label, program))
                    .or_else(|| {
                        desktop
                            .get(id)?
                            .iter()
                            .find_map(|file| self.read_launcher(label, file))
                    })?;
                Some((id, editor))
            })
            .collect()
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
            self.executable(OsStr::new(try_exec))?;
        }
        let words = exec_words(&unescape_value(fields.get("Exec")?)?)?;
        let (executable, arguments) = words.split_first()?;
        let program = self.executable(OsStr::new(&literal_percent(executable)?))?;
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
                        args.extend(["--icon".into(), unescape_value(icon)?]);
                    }
                }
                "%c" => args.push(unescape_value(
                    fields.get("Name").copied().unwrap_or(label),
                )?),
                "%k" => args.push(file.to_str()?.into()),
                "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
                _ => args.push(literal_percent(arg)?),
            }
        }
        Some(editor)
    }

    fn selected(&self, id: &str, command: Option<&str>) -> Option<Editor> {
        if id == "other" {
            let command = command?.trim();
            if let Some(program) = self.executable(OsStr::new(command)) {
                return Some(Editor::new("", program));
            }
            let words = exec_words(command)?;
            let (executable, args) = words.split_first()?;
            let program = self.executable(OsStr::new(executable))?;
            let mut editor = Editor::new("", program);
            editor.before_folder = args.to_vec();
            return Some(editor);
        }
        self.editors()
            .into_iter()
            .find_map(|(key, editor)| (key == id).then_some(editor))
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

fn exec_words(value: &str) -> Option<Vec<String>> {
    let mut chars = value.chars();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_quotes = false;
    let mut started = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                started = true;
            }
            '\\' if in_quotes => {
                let escaped = chars.next()?;
                if !matches!(escaped, '"' | '\\' | '$' | '`') {
                    return None;
                }
                word.push(escaped);
            }
            ch if ch.is_ascii_whitespace() && !in_quotes => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            ch => {
                word.push(ch);
                started = true;
            }
        }
    }
    if in_quotes {
        return None;
    }
    if started {
        words.push(word);
    }
    Some(words)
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

/// List Linux editors which have a runnable launcher.
pub fn editor_options() -> Vec<EditorOption> {
    Discovery::current()
        .editors()
        .into_iter()
        .map(|(id, editor)| EditorOption {
            id: id.into(),
            label: editor.label,
        })
        .collect()
}

/// Start the chosen editor in the desktop session, with the folder as one argument.
pub fn open_editor(id: &str, command: Option<&str>, folder: &Path) -> io::Result<()> {
    let editor = Discovery::current()
        .selected(id, command)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "editor is unavailable"))?;
    let mut child = editor.launch(folder)?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_fs::write_script;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let path = env::temp_dir().join(format!("ade-editor-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn dir(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir(&path).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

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
        let editor = discovery.selected("other", Some(&custom)).unwrap();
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
        assert!(discovery.selected("other", Some("./Test Editor")).is_none());
    }
}
