//! The per-client file tables of section 2, as data: what Rulesync v46.0.0 writes under the
//! scratch home for each client (`classify`), and where ADE writes it in a home (`place`).
//! Write authority comes from these rows, never from the plan's granularity (1.7 step 4).

use std::path::{Path, PathBuf};

use super::{Client, Feature, Scope};

/// The bookkeeping file Rulesync writes beside a hooks file with `preserveUnownedHooks`.
pub const HOOKS_LOCK: &str = ".rulesync-hooks-lock.json";

pub(super) const OPENCODE_SCRATCH: &str = ".config/opencode";
pub(super) const OPENCODE_CONFIG: &str = "config/opencode";
pub(super) const OPENCODE_SCRATCH_RULES: &str = ".config/opencode/memories";
pub(super) const OPENCODE_SCRATCH_SKILLS: &str = ".config/opencode/skills";

/// Features owned by the home projector. OpenCode's MCP settings are supplied at launch.
pub(crate) fn projection_features(client: Client) -> &'static [Feature] {
    match client {
        Client::OpenCode2 => &[Feature::Rules, Feature::Skills],
        _ => &Feature::ALL,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Toml,
}

/// One group of key targets in a mixed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyRow {
    pub feature: Feature,
    /// The top-level key.
    pub top: &'static str,
    /// One target per entry of the map at `top` (`mcpServers.<name>`), or the key as one target.
    pub per_entry: bool,
}

/// A mixed file of a home: ADE owns only the keys its rows name, and never writes it whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixedFile {
    pub format: Format,
    pub rows: &'static [KeyRow],
    /// Top-level keys that are dropped: the `$schema` editor pointer.
    pub dropped: &'static [&'static str],
    /// Top-level keys that mean an unsupported output, with the source item that asks for it.
    pub unsupported: &'static [(&'static str, &'static str)],
}

const MCP_SERVERS: KeyRow = KeyRow {
    feature: Feature::Mcp,
    top: "mcpServers",
    per_entry: true,
};
const HOOKS_KEY: KeyRow = KeyRow {
    feature: Feature::Hooks,
    top: "hooks",
    per_entry: false,
};

static CLAUDE_JSON: MixedFile = MixedFile {
    format: Format::Json,
    rows: &[MCP_SERVERS],
    dropped: &[],
    unsupported: &[],
};
static CLAUDE_SETTINGS: MixedFile = MixedFile {
    format: Format::Json,
    rows: &[HOOKS_KEY],
    dropped: &["$schema"],
    unsupported: &[],
};
static CODEX_CONFIG: MixedFile = MixedFile {
    format: Format::Toml,
    rows: &[KeyRow {
        feature: Feature::Mcp,
        top: "mcp_servers",
        per_entry: true,
    }],
    dropped: &[],
    unsupported: &[],
};
static QWEN_SETTINGS: MixedFile = MixedFile {
    format: Format::Json,
    rows: &[MCP_SERVERS, HOOKS_KEY],
    dropped: &["$schema"],
    unsupported: &[(
        "mcp",
        "mcp.jsonc qwencode block (allowed or excluded servers)",
    )],
};
static ANTIGRAVITY_MCP: MixedFile = MixedFile {
    format: Format::Json,
    rows: &[MCP_SERVERS],
    dropped: &[],
    unsupported: &[],
};
static ANTIGRAVITY_HOOKS: MixedFile = MixedFile {
    format: Format::Json,
    rows: &[KeyRow {
        feature: Feature::Hooks,
        top: "rulesync",
        per_entry: false,
    }],
    dropped: &[],
    unsupported: &[],
};
static OPENCODE_RULE_CONFIG: MixedFile = MixedFile {
    format: Format::Json,
    rows: &[KeyRow {
        feature: Feature::Rules,
        top: "instructions",
        per_entry: false,
    }],
    dropped: &["$schema"],
    unsupported: &[],
};

/// What one path under the scratch home is.
#[derive(Debug, Clone, PartialEq)]
pub enum Class {
    /// A whole file ADE owns (root rules, a rule, Codex `hooks.json`).
    File(Feature),
    /// A file inside a skill directory: the skill's scratch directory is `dir`.
    SkillMember {
        dir: String,
    },
    /// A file of which ADE owns only keys.
    Mixed(&'static MixedFile),
    /// The hooks lock file: never projected, and never written with ADE's settings.
    Bookkeeping,
    /// An output S11 does not project, with the source item that asks for it.
    Unsupported(String),
    Unknown,
}

fn skill_member(prefix: &str, rel: &str) -> Option<Class> {
    let rest = rel.strip_prefix(prefix)?.strip_prefix('/')?;
    let (name, inner) = rest.split_once('/')?;
    (!name.is_empty() && !inner.is_empty()).then(|| Class::SkillMember {
        dir: format!("{prefix}/{name}"),
    })
}

fn direct_child<'a>(prefix: &str, rel: &'a str, suffix: &str) -> Option<&'a str> {
    let name = rel.strip_prefix(prefix)?.strip_prefix('/')?;
    (!name.is_empty() && !name.contains('/') && name.ends_with(suffix)).then_some(name)
}

/// Classifies a scratch file by its path relative to the scratch home (1.7 step 3).
pub fn classify(client: Client, rel: &str) -> Class {
    if rel.rsplit('/').next() == Some(HOOKS_LOCK) {
        return Class::Bookkeeping;
    }
    match client {
        Client::ClaudeCode => match rel {
            ".claude/CLAUDE.md" => Class::File(Feature::Rules),
            ".claude.json" => Class::Mixed(&CLAUDE_JSON),
            ".claude/settings.json" => Class::Mixed(&CLAUDE_SETTINGS),
            ".claude/loop.md" => Class::Unsupported("rules (claudecode.channel: loop)".into()),
            _ => {
                if direct_child(".claude/rules", rel, ".md").is_some() {
                    Class::File(Feature::Rules)
                } else if let Some(class) = skill_member(".claude/skills", rel) {
                    class
                } else if let Some(name) = direct_child(".claude/output-styles", rel, ".md") {
                    Class::Unsupported(format!("rules/{name} (claudecode.channel: output-style)"))
                } else if let Some(rest) = rel.strip_prefix(".claude/scheduled-tasks/") {
                    Class::Unsupported(format!(
                        "skills/{} (claudecode.scheduled-task)",
                        rest.split('/').next().unwrap_or_default()
                    ))
                } else {
                    Class::Unknown
                }
            }
        },
        Client::Codex => match rel {
            ".codex/AGENTS.md" => Class::File(Feature::Rules),
            ".codex/hooks.json" => Class::File(Feature::Hooks),
            ".codex/config.toml" => Class::Mixed(&CODEX_CONFIG),
            _ => skill_member(".agents/skills", rel).unwrap_or(Class::Unknown),
        },
        Client::QwenCode => match rel {
            ".qwen/QWEN.md" => Class::File(Feature::Rules),
            ".qwen/settings.json" => Class::Mixed(&QWEN_SETTINGS),
            _ => {
                if direct_child(".qwen/rules", rel, ".md").is_some() {
                    Class::File(Feature::Rules)
                } else if let Some(class) = skill_member(".qwen/skills", rel) {
                    class
                } else if let Some(name) = direct_child(".qwen/output-styles", rel, ".md") {
                    Class::Unsupported(format!("rules/{name} (qwencode.channel: output-style)"))
                } else {
                    Class::Unknown
                }
            }
        },
        Client::Antigravity => match rel {
            ".gemini/GEMINI.md" => Class::File(Feature::Rules),
            ".gemini/config/mcp_config.json" => Class::Mixed(&ANTIGRAVITY_MCP),
            ".gemini/config/hooks.json" => Class::Mixed(&ANTIGRAVITY_HOOKS),
            _ => {
                if direct_child(".gemini/config/rules", rel, ".md").is_some() {
                    Class::File(Feature::Rules)
                } else {
                    skill_member(".gemini/antigravity-cli/skills", rel).unwrap_or(Class::Unknown)
                }
            }
        },
        Client::OpenCode2 => match rel {
            ".config/opencode/AGENTS.md" => Class::File(Feature::Rules),
            ".config/opencode/opencode.json" | ".config/opencode/opencode.jsonc" => {
                Class::Mixed(&OPENCODE_RULE_CONFIG)
            }
            _ if direct_child(OPENCODE_SCRATCH_RULES, rel, ".md").is_some() => {
                Class::File(Feature::Rules)
            }
            _ => skill_member(OPENCODE_SCRATCH_SKILLS, rel).unwrap_or(Class::Unknown),
        },
    }
}

/// The feature a whole-file or skill row belongs to.
pub fn feature_of(class: &Class) -> Option<Feature> {
    match class {
        Class::File(feature) => Some(*feature),
        Class::SkillMember { .. } => Some(Feature::Skills),
        _ => None,
    }
}

/// How a home was made, which decides where a row lands (section 2, "Home path").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeClass {
    /// A home ADE made under `<data>/accounts/` (accounts.md 2.4).
    Created,
    /// The plain home of the client, at its default folder under the OS user's home.
    AdoptedPlain,
    /// Another folder the owner registered.
    AdoptedOther,
}

#[derive(Debug, Clone)]
pub struct HomeSpec {
    pub client: Client,
    pub class: HomeClass,
    /// The folder of the home.
    pub root: PathBuf,
    /// The OS user's home, for the plain-home sidecar and the user-shared paths.
    pub user_home: PathBuf,
}

/// Where a scratch path lands in a home, its owning scope, and the area its canonical path must
/// lie in for that scope (1.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub listed: PathBuf,
    pub scope: Scope,
    pub area: PathBuf,
    /// The folder of the scope the row belongs to: the home, or the OS user's home. Every
    /// component between it and `listed` must be what it says, never a link.
    pub base: PathBuf,
}

impl HomeSpec {
    fn home_scope(&self) -> Scope {
        match self.class {
            HomeClass::Created => Scope::CreatedHome,
            _ => Scope::AdoptedHome,
        }
    }

    fn inside(&self, rest: &str) -> Placement {
        Placement {
            listed: self.root.join(rest),
            scope: self.home_scope(),
            area: self.root.clone(),
            base: self.root.clone(),
        }
    }

    fn shared(&self, rel: &str, area: &str) -> Placement {
        Placement {
            listed: self.user_home.join(rel),
            scope: Scope::UserShared,
            area: self.user_home.join(area),
            base: self.user_home.clone(),
        }
    }

    /// `None` for a path that has no row in this home: Antigravity has no created home.
    pub fn place(&self, scratch_rel: &str) -> Option<Placement> {
        let plain = self.class == HomeClass::AdoptedPlain;
        match self.client {
            Client::ClaudeCode => {
                if scratch_rel == ".claude.json" {
                    return Some(if plain {
                        let listed = self.user_home.join(".claude.json");
                        Placement {
                            area: listed.clone(),
                            listed,
                            scope: Scope::PlainHomeSidecar,
                            base: self.user_home.clone(),
                        }
                    } else {
                        self.inside(".claude.json")
                    });
                }
                scratch_rel
                    .strip_prefix(".claude/")
                    .map(|rest| self.inside(rest))
            }
            Client::Codex => {
                // The skills root itself (`.agents/skills`) or something below it.
                if let Some(rest) = scratch_rel
                    .strip_prefix(".agents/skills")
                    .filter(|rest| rest.is_empty() || rest.starts_with('/'))
                {
                    return Some(if plain {
                        self.shared(&format!(".agents/skills{rest}"), ".agents/skills")
                    } else {
                        self.inside(&format!("skills{rest}"))
                    });
                }
                scratch_rel
                    .strip_prefix(".codex/")
                    .map(|rest| self.inside(rest))
            }
            Client::QwenCode => scratch_rel
                .strip_prefix(".qwen/")
                .map(|rest| self.inside(rest)),
            Client::Antigravity => {
                if !plain {
                    return None;
                }
                if let Some(rest) = scratch_rel.strip_prefix(".gemini/antigravity-cli/") {
                    return Some(self.inside(rest));
                }
                if scratch_rel == ".gemini/GEMINI.md" {
                    return Some(self.shared(scratch_rel, ".gemini/GEMINI.md"));
                }
                scratch_rel
                    .starts_with(".gemini/config/")
                    .then(|| self.shared(scratch_rel, ".gemini/config"))
            }
            Client::OpenCode2 => scratch_rel
                .strip_prefix(OPENCODE_SCRATCH)?
                .strip_prefix('/')
                .map(|rest| {
                    if plain {
                        self.inside(rest)
                    } else {
                        self.inside(&format!("{OPENCODE_CONFIG}/{rest}"))
                    }
                }),
        }
    }
}

/// Component-wise: `path` equals `area` or lies below it. Both are canonical.
pub fn within(path: &Path, area: &Path) -> bool {
    path == area || path.starts_with(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_rows_of_section_2() {
        assert_eq!(
            classify(Client::ClaudeCode, ".claude/CLAUDE.md"),
            Class::File(Feature::Rules)
        );
        assert_eq!(
            classify(Client::ClaudeCode, ".claude/skills/demo/assets/a.txt"),
            Class::SkillMember {
                dir: ".claude/skills/demo".into()
            }
        );
        assert!(matches!(
            classify(Client::ClaudeCode, ".claude.json"),
            Class::Mixed(_)
        ));
        assert_eq!(
            classify(Client::Codex, ".codex/.rulesync-hooks-lock.json"),
            Class::Bookkeeping
        );
        assert!(matches!(
            classify(Client::ClaudeCode, ".claude/output-styles/review.md"),
            Class::Unsupported(item) if item.contains("rules/review.md")
        ));
        assert!(matches!(
            classify(Client::ClaudeCode, ".claude/scheduled-tasks/nightly/SKILL.md"),
            Class::Unsupported(item) if item.contains("skills/nightly")
        ));
        assert_eq!(classify(Client::Codex, ".codex/notes.md"), Class::Unknown);
        assert_eq!(
            classify(Client::ClaudeCode, ".claude/rules/a/b.md"),
            Class::Unknown
        );
    }

    #[test]
    fn places_a_row_by_home_class() {
        let spec = |client, class, root: &str| HomeSpec {
            client,
            class,
            root: PathBuf::from(root),
            user_home: PathBuf::from("/u"),
        };
        let created = spec(Client::Codex, HomeClass::Created, "/data/accounts/codex/a1");
        let skill = created.place(".agents/skills/demo/SKILL.md").unwrap();
        assert_eq!(
            skill.listed,
            PathBuf::from("/data/accounts/codex/a1/skills/demo/SKILL.md")
        );
        assert_eq!(skill.scope, Scope::CreatedHome);

        let plain = spec(Client::Codex, HomeClass::AdoptedPlain, "/u/.codex");
        let skill = plain.place(".agents/skills/demo/SKILL.md").unwrap();
        assert_eq!(
            skill.listed,
            PathBuf::from("/u/.agents/skills/demo/SKILL.md")
        );
        assert_eq!(skill.scope, Scope::UserShared);

        let claude = spec(Client::ClaudeCode, HomeClass::AdoptedPlain, "/u/.claude");
        let sidecar = claude.place(".claude.json").unwrap();
        assert_eq!(sidecar.listed, PathBuf::from("/u/.claude.json"));
        assert_eq!(sidecar.scope, Scope::PlainHomeSidecar);
        let created = spec(Client::ClaudeCode, HomeClass::Created, "/d/claude/a1");
        assert_eq!(
            created.place(".claude.json").unwrap().scope,
            Scope::CreatedHome
        );

        let agy = spec(
            Client::Antigravity,
            HomeClass::AdoptedPlain,
            "/u/.gemini/antigravity-cli",
        );
        assert_eq!(
            agy.place(".gemini/GEMINI.md").unwrap().scope,
            Scope::UserShared
        );
        assert_eq!(
            agy.place(".gemini/antigravity-cli/skills/x/SKILL.md")
                .unwrap()
                .scope,
            Scope::AdoptedHome
        );
        let created_agy = spec(Client::Antigravity, HomeClass::Created, "/d/agy");
        assert_eq!(created_agy.place(".gemini/GEMINI.md"), None);
    }
}
