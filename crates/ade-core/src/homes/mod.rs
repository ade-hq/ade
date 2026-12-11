//! The generation engine for the generated files in client homes (docs/contracts/homes.md, S11-a).
//!
//! The generation engine (S11-a) reads only: nothing in it writes into a client home, an owner's
//! Rulesync source, or anything outside ADE's data folder and the scratch directory. Every read
//! of a home goes through [`HomeFs`], and every path in it passes the credential guard of
//! section 5 first. Activation (S11-b: `activate`, `journal`, `projector`, `running` and the Codex
//! modules) is the one part that writes, into created homes and handed-over targets only.

pub mod activate;
pub mod catalogue;
pub mod codex_hooks;
pub mod codex_process;
pub mod codex_trust;
pub mod detect;
pub mod drift;
pub mod fs;
pub mod generate;
pub mod guard;
pub mod handover;
pub mod hashing;
pub mod hooks;
pub mod import;
pub mod journal;
pub mod jsonc;
pub mod layer;
pub mod manifest;
pub mod mcp_record;
pub mod plan;
pub mod project;
pub mod projector;
pub mod provision;
pub mod rows;
pub mod rulesync;
pub mod running;
pub mod secrets;
pub mod service;
pub mod snapshot;
pub mod source;

use std::fmt;

pub use fs::{Access, HomeFs, RecordingFs, StdFs};

/// The four clients of section 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Client {
    ClaudeCode,
    Codex,
    QwenCode,
    Antigravity,
}

impl Client {
    pub const ALL: [Client; 4] = [
        Client::ClaudeCode,
        Client::Codex,
        Client::QwenCode,
        Client::Antigravity,
    ];

    /// The target name Rulesync v46.0.0 knows the client by.
    pub fn rulesync_target(self) -> &'static str {
        match self {
            Client::ClaudeCode => "claudecode",
            Client::Codex => "codexcli",
            Client::QwenCode => "qwencode",
            Client::Antigravity => "antigravity-cli",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Client::ClaudeCode => "claude_code",
            Client::Codex => "codex",
            Client::QwenCode => "qwen_code",
            Client::Antigravity => "antigravity",
        }
    }

    /// The home folder of the plain home, below the OS user's home.
    pub fn plain_home(self) -> &'static str {
        match self {
            Client::ClaudeCode => ".claude",
            Client::Codex => ".codex",
            Client::QwenCode => ".qwen",
            Client::Antigravity => ".gemini/antigravity-cli",
        }
    }
}

/// The four features S11 projects (section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Feature {
    Rules,
    Skills,
    Mcp,
    Hooks,
}

impl Feature {
    pub const ALL: [Feature; 4] = [
        Feature::Rules,
        Feature::Skills,
        Feature::Mcp,
        Feature::Hooks,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Feature::Rules => "rules",
            Feature::Skills => "skills",
            Feature::Mcp => "mcp",
            Feature::Hooks => "hooks",
        }
    }

    pub fn parse(name: &str) -> Option<Feature> {
        Feature::ALL
            .into_iter()
            .find(|feature| feature.name() == name)
    }
}

/// What a target is (1.1): a whole file, a whole skill directory, or one key path in a mixed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TargetKind {
    File,
    Dir,
    Key,
}

impl TargetKind {
    pub fn name(self) -> &'static str {
        match self {
            TargetKind::File => "file",
            TargetKind::Dir => "dir",
            TargetKind::Key => "key",
        }
    }
}

/// The owning scope of a canonical target (1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scope {
    CreatedHome,
    AdoptedHome,
    PlainHomeSidecar,
    UserShared,
    CodexTrustKeys,
}

/// The two folders a target of an account can live in: the account's home (ADE's Codex trust keys
/// included, which live in the home's `config.toml`), and the OS user's home for the sidecar and
/// shared rows. A read of a live target stays under its scope's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    pub home: std::path::PathBuf,
    pub user_home: std::path::PathBuf,
}

impl Roots {
    pub fn for_scope(&self, scope: Scope) -> &std::path::Path {
        match scope {
            Scope::CreatedHome | Scope::AdoptedHome | Scope::CodexTrustKeys => &self.home,
            Scope::PlainHomeSidecar | Scope::UserShared => &self.user_home,
        }
    }
}

impl Scope {
    pub fn name(self) -> &'static str {
        match self {
            Scope::CreatedHome => "created_home",
            Scope::AdoptedHome => "adopted_home",
            Scope::PlainHomeSidecar => "plain_home_sidecar",
            Scope::UserShared => "user_shared",
            Scope::CodexTrustKeys => "codex_trust_keys",
        }
    }

    pub fn parse(name: &str) -> Option<Scope> {
        [
            Scope::CreatedHome,
            Scope::AdoptedHome,
            Scope::PlainHomeSidecar,
            Scope::UserShared,
            Scope::CodexTrustKeys,
        ]
        .into_iter()
        .find(|scope| scope.name() == name)
    }
}

/// The owner of a canonical target (1.1). `Unknown` is treated as `External`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Owner {
    Ade,
    External,
    Unknown,
}

impl Owner {
    pub fn name(self) -> &'static str {
        match self {
            Owner::Ade => "ade",
            Owner::External => "external",
            Owner::Unknown => "unknown",
        }
    }

    pub fn parse(name: &str) -> Option<Owner> {
        [Owner::Ade, Owner::External, Owner::Unknown]
            .into_iter()
            .find(|owner| owner.name() == name)
    }
}

/// The approval that covers a target's scope (1.1), as the manifest records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Approval {
    /// The owner's one consent for created homes (O-1).
    CreatedHomeConsent,
    /// The handover of this target in an adoption (1.5).
    Handover,
    /// The hook dialog of 3.2, for ADE's two Codex trust keys.
    HookDialog,
}

impl Approval {
    pub fn name(self) -> &'static str {
        match self {
            Approval::CreatedHomeConsent => "created_home_consent",
            Approval::Handover => "handover",
            Approval::HookDialog => "hook_dialog",
        }
    }

    pub fn parse(name: &str) -> Option<Approval> {
        [
            Approval::CreatedHomeConsent,
            Approval::Handover,
            Approval::HookDialog,
        ]
        .into_iter()
        .find(|approval| approval.name() == name)
    }
}

/// A target: its canonical path, and for a key target the key path from the document root.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TargetId {
    pub path: String,
    pub key_path: Option<Vec<String>>,
}

impl TargetId {
    pub fn file(path: impl Into<String>) -> Self {
        TargetId {
            path: path.into(),
            key_path: None,
        }
    }

    pub fn key(path: impl Into<String>, key_path: &[&str]) -> Self {
        TargetId {
            path: path.into(),
            key_path: Some(
                key_path
                    .iter()
                    .map(|segment| (*segment).to_owned())
                    .collect(),
            ),
        }
    }
}

impl fmt::Display for TargetId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.path)?;
        if let Some(key_path) = &self.key_path {
            write!(formatter, " [{}]", key_path.join("."))?;
        }
        Ok(())
    }
}

/// The reasons of the wire error `projection_failed` (1.1, 1.7, 1.8) that the engine can raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    /// A symbolic link where ADE writes or reads generated output.
    Link,
    /// A target without the approval of its scope.
    NotApproved,
    /// A Rulesync plan of a version this engine does not know.
    PlanVersion,
    /// An output S11 does not project, from an item a revision should have refused.
    UnsupportedSource,
    /// An output that is neither projected nor bookkeeping.
    UnexpectedOutput,
    /// A literal value where an MCP `env`, `headers` or auth field must be a reference.
    LiteralSecret,
    /// An entry the credential guard of section 5 refuses.
    Guard,
    /// The bundled Rulesync is not the pinned one, or its run failed.
    Rulesync,
    /// The source repository or its Git operation failed.
    Source,
    /// A file operation failed.
    Io,
}

impl Reason {
    pub fn name(self) -> &'static str {
        match self {
            Reason::Link => "link",
            Reason::NotApproved => "not_approved",
            Reason::PlanVersion => "plan_version",
            Reason::UnsupportedSource => "unsupported_source",
            Reason::UnexpectedOutput => "unexpected_output",
            Reason::LiteralSecret => "literal_secret",
            Reason::Guard => "guard",
            Reason::Rulesync => "rulesync",
            Reason::Source => "source",
            Reason::Io => "io",
        }
    }
}

/// `projection_failed` with its reason. `item` names a path, a server or a source item, never
/// content: a literal secret is not logged (1.7 step 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionError {
    pub reason: Reason,
    pub item: Option<String>,
}

impl ProjectionError {
    pub fn new(reason: Reason, item: impl Into<String>) -> Self {
        ProjectionError {
            reason,
            item: Some(item.into()),
        }
    }

    pub fn bare(reason: Reason) -> Self {
        ProjectionError { reason, item: None }
    }
}

impl ProjectionError {
    /// The error with the cleanup failures of the same run named beside it: the original reason
    /// stays, and a failed cleanup is never hidden behind it.
    pub fn with_cleanup(mut self, failures: &[String]) -> Self {
        if !failures.is_empty() {
            let note = format!("cleanup failed: {}", failures.join(", "));
            self.item = Some(match self.item.take() {
                Some(item) => format!("{item}; {note}"),
                None => note,
            });
        }
        self
    }
}

impl fmt::Display for ProjectionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "projection_failed ({})", self.reason.name())?;
        if let Some(item) = &self.item {
            write!(formatter, ": {item}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ProjectionError {}
