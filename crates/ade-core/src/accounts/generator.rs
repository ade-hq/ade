//! Account-side choices for homes that have an existing writer.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Arc,
};

use ade_platform::Environment;

use super::Home;
use crate::{
    homes::{
        Owner, StdFs,
        detect::{self, DetectInput, Detection, Sign, SourceHint},
        rows::{HomeClass, HomeSpec},
    },
    store::AccountRecord,
    wire::accounts::{
        AccountClient, AccountGenerator, GeneratorName, GeneratorSign, GeneratorSignKind,
        HomeLocation, HomeOrigin,
    },
};

pub(super) fn spec(client_kind: AccountClient, home: &Home, user_home: &Path) -> HomeSpec {
    HomeSpec {
        client: client_kind,
        class: if home.location == HomeLocation::ClientDefault {
            HomeClass::AdoptedPlain
        } else {
            HomeClass::AdoptedOther
        },
        root: home.canonical.as_path().to_owned(),
        user_home: user_home.to_owned(),
    }
}

pub(super) fn specs(accounts: &[AccountRecord], user_home: &Path) -> Vec<HomeSpec> {
    accounts
        .iter()
        .map(|row| HomeSpec {
            client: row.account.client,
            class: if row.account.home.origin == HomeOrigin::Created {
                HomeClass::Created
            } else if row.account.home.location == HomeLocation::ClientDefault {
                HomeClass::AdoptedPlain
            } else {
                HomeClass::AdoptedOther
            },
            root: row.canonical.as_path().to_owned(),
            user_home: user_home.to_owned(),
        })
        .collect()
}

pub(super) fn detect(
    platform: &ade_platform::Platform,
    env: Option<&Environment>,
    homes: &[HomeSpec],
    source_dirs: &[PathBuf],
) -> Detection {
    let fs = StdFs::new(Arc::clone(&platform.paths));
    let xdg = env
        .and_then(|env| env.get(OsStr::new("XDG_CONFIG_HOME")))
        .map(Path::new)
        .filter(|path| path.is_absolute());
    detect::detect(&DetectInput {
        fs: &fs,
        user_home: platform.paths.home(),
        xdg_config_home: xdg,
        extra_source_dirs: source_dirs,
        homes,
        manifests: &[],
    })
}

pub(super) fn sources<'a, 'b>(
    detection: &'a Detection,
    home: &'b HomeSpec,
) -> impl Iterator<Item = &'a SourceHint> + use<'a, 'b> {
    detection.sources.iter().filter(move |source| {
        if !source.targets.contains(&home.client) {
            return false;
        }
        if source.global != Some(false) && home.class == HomeClass::AdoptedPlain {
            return true;
        }
        detection.home(&home.root).is_some_and(|report| {
            report
                .targets
                .iter()
                .flat_map(|target| &target.signs)
                .any(|sign| matches!(sign, Sign::SourceWrites { dir, .. } if *dir == source.dir))
        })
    })
}

/// The longest line of `evidence` and the most lines (`AccountGenerator` in the schema).
const LINE_CHARS: usize = 512;
const LINES: usize = 16;

/// What the detection says of one home.
pub(super) struct Hint {
    rulesync: bool,
    /// Each sign with its words, so that a line that is left out takes its sign along.
    lines: Vec<(String, Sign)>,
}

impl Hint {
    pub(super) fn signs(&self) -> impl Iterator<Item = &Sign> {
        self.lines.iter().map(|(_, sign)| sign)
    }

    /// The two lists of `account.generator.get`: `signs[i]` is the kind of `evidence[i]`.
    pub(super) fn into_lists(self) -> (Vec<String>, Vec<GeneratorSign>) {
        self.lines
            .into_iter()
            .map(|(line, sign)| (line, on_the_wire(sign)))
            .unzip()
    }
}

impl From<Hint> for AccountGenerator {
    fn from(hint: Hint) -> Self {
        AccountGenerator {
            name: if hint.rulesync {
                GeneratorName::Rulesync
            } else {
                GeneratorName::Unknown
            },
            evidence: hint.lines.into_iter().map(|(line, _)| line).collect(),
        }
    }
}

fn on_the_wire(sign: Sign) -> GeneratorSign {
    let (kind, file, folder) = match sign {
        Sign::Source { dir } | Sign::SourceNames { dir, .. } | Sign::SourceWrites { dir, .. } => {
            (GeneratorSignKind::Source, None, Some(dir))
        }
        Sign::Fence { file } => (GeneratorSignKind::Fence, Some(file), None),
        Sign::HooksLock { file } => (GeneratorSignKind::HooksLock, Some(file), None),
        Sign::HomeLink { home } => (GeneratorSignKind::HomeLink, None, Some(home)),
        Sign::OutsideLink => (GeneratorSignKind::OutsideLink, None, None),
    };
    GeneratorSign {
        kind,
        file,
        folder: folder.map(|folder| folder.to_string_lossy().into_owned()),
    }
}

pub(super) fn hint(detection: &Detection, home: &HomeSpec) -> Option<Hint> {
    let targets = detection
        .home(&home.root)
        .into_iter()
        .flat_map(|report| &report.targets)
        .filter(|target| target.owner != Owner::Ade)
        .flat_map(|target| target.signs.iter().cloned());
    let applying = sources(detection, home).map(|source| Sign::Source {
        dir: source.dir.clone(),
    });
    let mut rulesync = false;
    let mut lines: Vec<(String, Sign)> = Vec::new();
    for sign in targets.chain(applying) {
        rulesync |= sign.of_rulesync();
        let line = sign.to_string();
        if !lines.iter().any(|(known, _)| *known == line) {
            lines.push((line, sign));
        }
    }
    lines.retain(|(line, _)| line.chars().count() <= LINE_CHARS);
    lines.truncate(LINES);
    (rulesync || !lines.is_empty()).then_some(Hint { rulesync, lines })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::homes::{
        Client, Feature, Scope, TargetId, TargetKind,
        detect::{Attribution, HomeReport},
    };

    fn folder(name: &str) -> PathBuf {
        PathBuf::from("/fixture").join(name)
    }

    fn work_home() -> HomeSpec {
        HomeSpec {
            client: Client::ClaudeCode,
            class: HomeClass::AdoptedOther,
            root: folder("work"),
            user_home: folder("person"),
        }
    }

    fn source(name: &str) -> SourceHint {
        SourceHint {
            dir: folder(name),
            targets: vec![Client::ClaudeCode],
            features: vec![Feature::Rules],
            global: None,
            output_roots: Vec::new(),
            output_roots_by_target: Vec::new(),
            input_roots: Vec::new(),
            delete: None,
            preserve_unmanaged_rule_content: None,
            preserve_unowned_mcp_servers: None,
            preserve_unowned_hooks: None,
        }
    }

    fn names(dir: &str) -> Sign {
        Sign::SourceNames {
            dir: folder(dir),
            client: Client::ClaudeCode,
            feature: Feature::Rules,
        }
    }

    fn writes(dir: &str) -> Sign {
        Sign::SourceWrites {
            dir: folder(dir),
            client: Client::ClaudeCode,
            feature: Feature::Rules,
            root: folder("person"),
        }
    }

    fn fence(file: &str) -> Sign {
        Sign::Fence { file: file.into() }
    }

    fn home_link(name: &str) -> Sign {
        Sign::HomeLink { home: folder(name) }
    }

    /// The work home with one target for each list. The words are left out, so what these cases
    /// find is found by the kind.
    fn detected(sources: Vec<SourceHint>, targets: Vec<Vec<Sign>>) -> Detection {
        let targets = targets
            .into_iter()
            .enumerate()
            .map(|(index, signs)| Attribution {
                id: TargetId::file(format!("/fixture/work/rules/{index}.md")),
                kind: TargetKind::File,
                owner: Owner::External,
                scope: Scope::AdoptedHome,
                evidence: Vec::new(),
                signs,
            })
            .collect();
        Detection {
            sources,
            homes: vec![HomeReport {
                client: Client::ClaudeCode,
                home: folder("work"),
                targets,
            }],
        }
    }

    #[test]
    fn a_source_is_of_a_home_when_a_sign_says_that_it_writes_there() {
        let found = detected(
            vec![source("orchard"), source("garden"), source("meadow")],
            vec![vec![names("garden"), writes("orchard")]],
        );
        let home = work_home();
        let dirs: Vec<_> = sources(&found, &home).map(|source| &source.dir).collect();
        assert_eq!(dirs, [&folder("orchard")]);
    }

    #[test]
    fn links_alone_do_not_name_rulesync() {
        let name = |signs: Vec<Sign>| {
            let hint = hint(&detected(Vec::new(), vec![signs]), &work_home());
            hint.map(|hint| AccountGenerator::from(hint).name)
        };
        assert_eq!(name(Vec::new()), None);
        let links = vec![home_link("person"), Sign::OutsideLink];
        assert_eq!(name(links.clone()), Some(GeneratorName::Unknown));
        for sign in [
            names("orchard"),
            writes("orchard"),
            fence("CLAUDE.md"),
            Sign::HooksLock {
                file: "settings.json".into(),
            },
        ] {
            let signs = [links.clone(), vec![sign]].concat();
            assert_eq!(name(signs), Some(GeneratorName::Rulesync));
        }
    }

    #[test]
    fn a_line_left_out_takes_its_sign_along() {
        let long = "x".repeat(LINE_CHARS);
        let mut targets = vec![
            vec![fence("CLAUDE.md"), home_link(&long)],
            vec![fence("CLAUDE.md"), Sign::OutsideLink],
        ];
        targets.extend((0..LINES).map(|index| vec![home_link(&format!("home{index}"))]));
        let hint = hint(&detected(Vec::new(), targets), &work_home()).unwrap();
        let (evidence, signs) = hint.into_lists();

        let mut lines = vec![
            "CLAUDE.md holds the Rulesync fence line".to_owned(),
            "link that leaves every known home".to_owned(),
        ];
        let mut kinds = vec![
            (GeneratorSignKind::Fence, Some("CLAUDE.md".to_owned()), None),
            (GeneratorSignKind::OutsideLink, None, None),
        ];
        for index in 0..LINES - 2 {
            let home = folder(&format!("home{index}"))
                .to_string_lossy()
                .into_owned();
            lines.push(format!("link into the home {home}"));
            kinds.push((GeneratorSignKind::HomeLink, None, Some(home)));
        }
        assert_eq!(evidence, lines);
        let signs: Vec<_> = signs
            .into_iter()
            .map(|sign| (sign.kind, sign.file, sign.folder))
            .collect();
        assert_eq!(signs, kinds);
    }

    /// A page from before the kinds shows these lines as they come.
    #[test]
    fn the_words_beside_the_signs_are_the_ones_an_old_page_shows() {
        let dir = folder("orchard");
        let dir = dir.display();
        let root = folder("person");
        let root = root.display();
        for (sign, line) in [
            (
                Sign::Source {
                    dir: folder("orchard"),
                },
                format!("Rulesync: {dir}"),
            ),
            (
                names("orchard"),
                format!(
                    "Rulesync source {dir} names claudecode rules (global; assumes HOME of ADE)"
                ),
            ),
            (
                writes("orchard"),
                format!(
                    "Rulesync source {dir} writes claudecode rules under the output root {root}"
                ),
            ),
            (
                fence("QWEN.md"),
                "QWEN.md holds the Rulesync fence line".into(),
            ),
            (
                Sign::HooksLock {
                    file: "hooks.json".into(),
                },
                ".rulesync-hooks-lock.json beside hooks.json".into(),
            ),
            (home_link("person"), format!("link into the home {root}")),
            (
                Sign::OutsideLink,
                "link that leaves every known home".into(),
            ),
        ] {
            assert_eq!(sign.to_string(), line);
        }
    }
}
