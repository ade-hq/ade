//! The versioned policy file: strict parsing, validation, references and revision. The file holds
//! what the owner changed, and the rest comes from the running release at every read.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::LazyLock,
};

use boon::{ErrorKind, SchemaIndex, Schemas, ValidationError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::evaluate::{claude_families, of_family};
use crate::{
    accounts::import::parse_any,
    store::{Store, StoreError, hash_arguments},
    supervisor::timestamp,
    wire::{JsonObject, agents::AccountClient, decoder},
};

pub const POLICY_FILE: &str = "pick-policy.json";
pub const MAX_POLICY_BYTES: usize = 256 * 1024;
/// Raise it when the same policy and snapshot can give another pick.
pub const ENGINE_VERSION: u32 = 5;

/// The version of the owner's file, which holds only what they changed. A whole policy is
/// version 1.
const CHANGES: u32 = 2;

const DEFAULT: &str = include_str!("default-policy.json");
/// The tables of every release that stored the policy whole. Later ones store the changes, so
/// this copy stays as it is when the release's tables change.
const WHOLE_FILE_TABLES: &str = include_str!("version-1-tables.json");
const SCHEMA: &str = include_str!("../../../../contracts/core-ipc/pick-policy.schema.json");
const SCHEMA_ID: &str = "https://ade.invalid/core-ipc/v1/pick-policy.schema.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Standing,
    Client,
    Helper,
    Routine,
    Research,
    Implementation,
    Review,
    Critical,
    Design,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Low,
    Medium,
    High,
}

/// Weakest first, so the derived order is the contract's effort order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub const ALL: [Self; 5] = [Self::Low, Self::Medium, Self::High, Self::Xhigh, Self::Max];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// The level of an effort as a client names it. The ones above the order count as its last.
    pub(crate) fn level(name: &str) -> Option<Self> {
        match name {
            "ultracode" | "ultra" => Some(Self::Max),
            name => Self::ALL.into_iter().find(|effort| effort.name() == name),
        }
    }
}

type Tables = BTreeMap<Kind, Vec<PickOption>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub version: u32,
    pub owner: OwnerPolicy,
    pub kinds: Tables,
    #[serde(default = "critical")]
    pub fallback_kind: Kind,
    #[serde(default)]
    pub paused_models: Vec<PausedModel>,
    #[serde(default)]
    pub account_rules: BTreeMap<String, AccountRule>,
    #[serde(default)]
    pub claude_reserve: ClaudeReserve,
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectRule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OwnerPolicy {
    pub allow_fable: bool,
    pub effort_ceiling: Effort,
    pub fable_effort_ceiling: Effort,
    pub effort_by_client: BTreeMap<AccountClient, Effort>,
}

impl Default for OwnerPolicy {
    fn default() -> Self {
        Self {
            allow_fable: false,
            effort_ceiling: Effort::Xhigh,
            fable_effort_ceiling: Effort::High,
            effort_by_client: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PickOption {
    pub client: AccountClient,
    pub model: String,
    pub tier: u32,
    pub effort: Option<Effort>,
    #[serde(default = "all_risks")]
    pub risk: Vec<Risk>,
    #[serde(default)]
    pub while_lasts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PausedModel {
    pub client: AccountClient,
    pub model: String,
    pub since: String,
    pub reason_code: PauseReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    OperatorHold,
    ModelUnstable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AccountRule {
    pub reserve_pct: u8,
    pub new_worker_room_pct: u8,
    pub burst_max: u32,
}

impl Default for AccountRule {
    fn default() -> Self {
        Self {
            reserve_pct: 0,
            new_worker_room_pct: 0,
            burst_max: 8,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClaudeReserve {
    pub enabled: bool,
    pub stay_kinds: Vec<Kind>,
    pub min_sample_hours: u32,
    pub weekly_floor_pct: u8,
}

impl Default for ClaudeReserve {
    fn default() -> Self {
        Self {
            enabled: true,
            stay_kinds: vec![Kind::Design],
            min_sample_hours: 12,
            weekly_floor_pct: 50,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectRule {
    pub kinds: Tables,
    pub paused_models: Vec<PausedModel>,
    pub paused: bool,
    /// Absent: the project plan's own overflow list and maxima.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overflow: Option<Vec<OverflowRule>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverflowRule {
    pub account_id: String,
    pub window: String,
    pub max_used_pct: u8,
}

fn critical() -> Kind {
    Kind::Critical
}

fn all_risks() -> Vec<Risk> {
    vec![Risk::Low, Risk::Medium, Risk::High]
}

/// Why a policy is refused: the JSON pointer of the field and a reason code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyError {
    pub pointer: String,
    pub reason: &'static str,
}

impl PolicyError {
    pub const CODE: &'static str = "invalid_pick_policy";

    fn new(pointer: impl Into<String>, reason: &'static str) -> Self {
        Self {
            pointer: pointer.into(),
            reason,
        }
    }
}

impl fmt::Display for PolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}: {} at {:?}",
            Self::CODE,
            self.reason,
            self.pointer
        )
    }
}

impl std::error::Error for PolicyError {}

impl From<StoreError> for PolicyError {
    fn from(_: StoreError) -> Self {
        Self::new("", "references_unavailable")
    }
}

/// The policy's hash paired with the engine that reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    pub policy: String,
    pub engine: u32,
}

/// A validated policy: the rules in force, the part of them that is the owner's, and the
/// revision of the rules in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivePolicy {
    policy: Policy,
    own: JsonObject,
    revision: Revision,
}

impl std::ops::Deref for ActivePolicy {
    type Target = Policy;

    fn deref(&self) -> &Policy {
        &self.policy
    }
}

impl ActivePolicy {
    pub(super) fn uses_release_table(&self, project: &str, kind: Kind) -> bool {
        let project_has_table = self
            .projects
            .get(project)
            .is_some_and(|rule| rule.kinds.contains_key(&kind));
        let kind = serde_json::to_value(kind).expect("kind serializes");
        !project_has_table
            && self
                .own
                .get("kinds")
                .and_then(Value::as_object)
                .is_none_or(|kinds| !kinds.contains_key(kind.as_str().expect("kind is a string")))
    }

    /// The release's embedded policy, used while the owner has no file.
    pub fn release() -> Self {
        Self::new(RELEASE.clone(), JsonObject::new()).expect("the embedded pick policy is valid")
    }

    /// Validate a document: a whole policy, or the owner's changes to the release's. References
    /// to accounts, projects and overflow entries need the store: see [`Self::resolve`].
    pub fn parse(bytes: &[u8]) -> Result<Self, PolicyError> {
        Self::over(&RELEASE, bytes)
    }

    /// `parse` over the rules of the given release.
    pub(super) fn over(release: &Policy, bytes: &[u8]) -> Result<Self, PolicyError> {
        Self::laid(release, bytes, &STORED_WHOLE)
    }

    /// Lay a document over the release's rules. In a whole one, a table equal to that of
    /// `untouched` is the release's.
    fn laid(release: &Policy, bytes: &[u8], untouched: &Tables) -> Result<Self, PolicyError> {
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(PolicyError::new("", "too_large"));
        }
        let document =
            parse_any(bytes).map_err(|(pointer, reason)| PolicyError::new(pointer, reason))?;
        let changes = holds_changes(&document);
        let (schemas, whole_schema, changes_schema) = &*COMPILED;
        let schema = if changes {
            changes_schema
        } else {
            whole_schema
        };
        schemas
            .validate(&document, *schema)
            .map_err(|error| diagnostic(&error))?;
        let mut own = object(&document)?;
        own.remove("version");
        if !changes {
            // Nothing in a whole file says which values the owner set. Its tables can be told
            // apart, and the rest stays theirs: a limit equal to the default may be a ban.
            drop_tables(&mut own, untouched)?;
        }
        let mut rules = object(release)?;
        lay(&mut rules, &own);
        let policy = serde_json::from_value(Value::Object(rules))
            .map_err(|_| PolicyError::new("", "invalid_value"))?;
        Self::new(policy, own)
    }

    fn new(mut policy: Policy, own: JsonObject) -> Result<Self, PolicyError> {
        policy.normalize()?;
        let digest =
            hash_arguments(&object(&policy)?).map_err(|_| PolicyError::new("", "invalid_value"))?;
        Ok(Self {
            policy,
            own,
            revision: Revision {
                policy: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
                engine: ENGINE_VERSION,
            },
        })
    }

    /// The policy that replaces the owner's file. A whole document was made from the rules in
    /// force, `current`: what was the owner's stays theirs, and so does each value that differs.
    /// The owner's changes are taken as written. Without `current` the file is damaged.
    pub(crate) fn replacement(
        document: &Value,
        current: Option<&Self>,
    ) -> Result<Self, PolicyError> {
        Self::replacement_over(&RELEASE, document, current)
    }

    pub(super) fn replacement_over(
        release: &Policy,
        document: &Value,
        current: Option<&Self>,
    ) -> Result<Self, PolicyError> {
        let invalid = |_| PolicyError::new("", "invalid_value");
        // The page sends the tables in force, so one of an earlier release is a choice there. In a
        // repaired file it is what that release stored.
        let untouched = match current {
            Some(_) => &release.kinds,
            None => &*STORED_WHOLE,
        };
        let bytes = serde_json::to_vec(document).map_err(invalid)?;
        let mut next = Self::laid(release, &bytes, untouched)?;
        if let Some(current) = current.filter(|_| !holds_changes(document)) {
            let mut before = current.policy.clone();
            // An entry that is new differs from the defaults, not from nothing.
            for id in next.policy.account_rules.keys() {
                before.account_rules.entry(id.clone()).or_default();
            }
            for id in next.policy.projects.keys() {
                before.projects.entry(id.clone()).or_default();
            }
            next.own = changed(object(&next.policy)?, &object(&before)?, &current.own);
        }
        // A table that is the release's again follows it from now on.
        drop_tables(&mut next.own, &release.kinds)?;
        let file = serde_json::to_vec_pretty(&next.document()).map_err(invalid)?;
        if file.len() > MAX_POLICY_BYTES {
            return Err(PolicyError::new("", "too_large"));
        }
        Ok(next)
    }

    /// The owner's file: what they changed, without the release's own rules.
    pub(crate) fn document(&self) -> Value {
        let mut document = self.own.clone();
        document.insert("version".into(), CHANGES.into());
        Value::Object(document)
    }

    pub fn revision(&self) -> &Revision {
        &self.revision
    }

    /// Every account, project and overflow entry the policy names must be known. A removed account
    /// or project keeps its row, so it still resolves and the evaluator excludes it.
    pub fn resolve(&self, store: &Store) -> Result<(), PolicyError> {
        let unknown = |pointer: String| PolicyError::new(pointer, "unknown_reference");
        for id in self.account_rules.keys() {
            if !store.knows_account(id)? {
                return Err(unknown(format!("/account_rules/{id}")));
            }
        }
        for (id, rule) in &self.projects {
            let Some(project) = store.project(id)? else {
                return Err(unknown(format!("/projects/{id}")));
            };
            let Some(overflow) = rule
                .overflow
                .as_ref()
                .filter(|_| project.removed_at.is_none())
            else {
                continue;
            };
            let plan = store.effective_account_plan(id)?.plan;
            for (index, entry) in overflow.iter().enumerate() {
                if !plan
                    .overflow
                    .iter()
                    .any(|approved| approved.account_id == entry.account_id)
                {
                    return Err(unknown(format!(
                        "/projects/{id}/overflow/{index}/account_id"
                    )));
                }
            }
        }
        Ok(())
    }
}

/// The owner's policy from ADE's configuration folder, or the release default without a file. A
/// file that exists and does not validate is an error: routed picks stay off until it is repaired.
pub fn load(config: &Path, store: &Store) -> Result<ActivePolicy, PolicyError> {
    let policy = read(config)?;
    policy.resolve(store)?;
    Ok(policy)
}

/// The projects that the owner's policy pauses, for the screens. A file that cannot be read or
/// parsed names none here; a start answers with its fault.
pub(crate) fn paused_projects(config: &Path) -> BTreeSet<String> {
    read(config)
        .map(|policy| {
            let paused = policy.projects.iter().filter(|(_, rule)| rule.paused);
            paused.map(|(id, _)| id.clone()).collect()
        })
        .unwrap_or_default()
}

/// The models that the person named for the reviews of this project. A file that cannot be read or
/// parsed names none here; a start answers with its fault.
pub(crate) fn named_reviewers(config: &Path, project: &str) -> Vec<PickOption> {
    let Ok(policy) = read(config) else {
        return Vec::new();
    };
    (policy.projects.get(project))
        .and_then(|rule| rule.kinds.get(&Kind::Review))
        .cloned()
        .unwrap_or_default()
}

fn read(config: &Path) -> Result<ActivePolicy, PolicyError> {
    let file = match fs::File::open(config.join(POLICY_FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ActivePolicy::release()),
        Err(_) => return Err(PolicyError::new("", "unreadable")),
    };
    let mut bytes = Vec::new();
    file.take(MAX_POLICY_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PolicyError::new("", "unreadable"))?;
    ActivePolicy::parse(&bytes)
}

impl Policy {
    /// The options of a kind for a project: its own table, or the global one.
    pub fn options(&self, project: &str, kind: Kind) -> &[PickOption] {
        self.projects
            .get(project)
            .and_then(|rule| rule.kinds.get(&kind))
            .or_else(|| self.kinds.get(&kind))
            .map_or(&[], Vec::as_slice)
    }

    /// Claude Code chooses the version for a short name, and ADE does not know which one, so a
    /// paused model stops the short name of its family too.
    pub fn model_paused(&self, project: &str, client: AccountClient, model: &str) -> bool {
        let families = match client {
            AccountClient::ClaudeCode => claude_families(model),
            _ => &[],
        };
        self.paused_models
            .iter()
            .chain(
                self.projects
                    .get(project)
                    .into_iter()
                    .flat_map(|rule| &rule.paused_models),
            )
            .filter(|pause| pause.client == client)
            .any(|pause| {
                pause.model == model
                    || (families.iter()).any(|family| of_family(&pause.model, family))
            })
    }

    /// The models of a client that some kind of work uses only while the week lasts.
    pub(crate) fn while_lasts_models(&self, client: AccountClient) -> impl Iterator<Item = &str> {
        let projects = self.projects.values().map(|rule| &rule.kinds);
        let options = std::iter::once(&self.kinds).chain(projects);
        let models: BTreeSet<_> = options
            .flat_map(|kinds| kinds.values().flatten())
            .filter(|option| option.while_lasts && option.client == client)
            .map(|option| option.model.as_str())
            .collect();
        models.into_iter()
    }

    pub fn account_rule(&self, account: &str) -> AccountRule {
        self.account_rules.get(account).cloned().unwrap_or_default()
    }

    /// What the schema cannot express: unique tuples, unique overflow accounts and UTC times.
    fn normalize(&mut self) -> Result<(), PolicyError> {
        unique_options("", &self.kinds)?;
        normalize_pauses("", &mut self.paused_models)?;
        for (id, rule) in &mut self.projects {
            let root = format!("/projects/{id}");
            unique_options(&root, &rule.kinds)?;
            normalize_pauses(&root, &mut rule.paused_models)?;
            let mut seen = BTreeSet::new();
            for (index, entry) in rule.overflow.iter().flatten().enumerate() {
                if !seen.insert(&entry.account_id) {
                    return Err(PolicyError::new(
                        format!("{root}/overflow/{index}/account_id"),
                        "duplicate_value",
                    ));
                }
            }
        }
        Ok(())
    }
}

fn unique_options(root: &str, kinds: &Tables) -> Result<(), PolicyError> {
    for (kind, options) in kinds {
        let mut seen = BTreeSet::new();
        for (index, option) in options.iter().enumerate() {
            if !seen.insert((option.client, &option.model, option.effort)) {
                let kind = serde_json::to_value(kind).unwrap_or_default();
                return Err(PolicyError::new(
                    format!("{root}/kinds/{}/{index}", kind.as_str().unwrap_or_default()),
                    "duplicate_option",
                ));
            }
        }
    }
    Ok(())
}

fn normalize_pauses(root: &str, pauses: &mut [PausedModel]) -> Result<(), PolicyError> {
    for (index, pause) in pauses.iter_mut().enumerate() {
        let at = chrono::DateTime::parse_from_rfc3339(&pause.since).map_err(|_| {
            PolicyError::new(
                format!("{root}/paused_models/{index}/since"),
                "invalid_time",
            )
        })?;
        pause.since = timestamp(at.timestamp_millis());
    }
    Ok(())
}

/// A number may be written as a decimal.
fn holds_changes(document: &Value) -> bool {
    document["version"].as_f64() == Some(f64::from(CHANGES))
}

fn object(value: &impl Serialize) -> Result<JsonObject, PolicyError> {
    match serde_json::to_value(value) {
        Ok(Value::Object(object)) => Ok(object),
        _ => Err(PolicyError::new("", "invalid_value")),
    }
}

/// Lay the owner's part over the release's rules: objects field by field, the rest whole.
fn lay(rules: &mut JsonObject, own: &JsonObject) {
    for (key, value) in own {
        if let (Some(Value::Object(rules)), Value::Object(own)) = (rules.get_mut(key), value) {
            lay(rules, own);
            continue;
        }
        rules.insert(key.clone(), value.clone());
    }
}

/// What of `after` is the owner's: the fields they had, and those that differ from `before`.
fn changed(after: JsonObject, before: &JsonObject, own: &JsonObject) -> JsonObject {
    let mut kept = JsonObject::new();
    for (key, value) in after {
        let (before, own) = (before.get(&key), own.get(&key));
        if let (Value::Object(after), Some(Value::Object(before))) = (&value, before) {
            let none = JsonObject::new();
            let own = own.and_then(Value::as_object).unwrap_or(&none);
            let fields = changed(after.clone(), before, own);
            if !fields.is_empty() {
                kept.insert(key, Value::Object(fields));
            }
        } else if own.is_some() || before != Some(&value) {
            kept.insert(key, value);
        }
    }
    kept
}

/// Take the tables equal to `tables` out of the owner's part.
fn drop_tables(own: &mut JsonObject, tables: &Tables) -> Result<(), PolicyError> {
    let Some(kinds) = own.remove("kinds") else {
        return Ok(());
    };
    let mut kinds: Tables =
        serde_json::from_value(kinds).map_err(|_| PolicyError::new("/kinds", "invalid_value"))?;
    kinds.retain(|kind, options| tables.get(kind) != Some(&*options));
    if !kinds.is_empty() {
        own.insert("kinds".into(), Value::Object(object(&kinds)?));
    }
    Ok(())
}

static RELEASE: LazyLock<Policy> =
    LazyLock::new(|| serde_json::from_str(DEFAULT).expect("the embedded pick policy is valid"));

static STORED_WHOLE: LazyLock<Tables> = LazyLock::new(|| {
    serde_json::from_str(WHOLE_FILE_TABLES).expect("the tables of version 1 are valid")
});

/// The schemas of a whole policy and of the owner's changes.
static COMPILED: LazyLock<(Schemas, SchemaIndex, SchemaIndex)> = LazyLock::new(|| {
    let mut schemas = Schemas::new();
    let mut compiler = decoder::compiler(&[SCHEMA]).expect("the policy schema loads");
    let mut compile = |part: &str| {
        compiler
            .compile(&format!("{SCHEMA_ID}#/$defs/{part}"), &mut schemas)
            .expect("the policy schema compiles")
    };
    let (whole, changes) = (compile("policy"), compile("changes"));
    (schemas, whole, changes)
});

/// The first failed rule as a field and a reason.
fn diagnostic(mut error: &ValidationError<'_, '_>) -> PolicyError {
    while let Some(cause) = error.causes.first() {
        error = cause;
    }
    let reason = match &error.kind {
        ErrorKind::AdditionalProperties { .. } => "unknown_field",
        ErrorKind::Required { .. } => "missing_field",
        ErrorKind::Const { .. } => "unknown_version",
        ErrorKind::Enum { .. } => "unknown_value",
        ErrorKind::Type { .. } => "invalid_type",
        ErrorKind::Pattern { .. } => "invalid_format",
        ErrorKind::UniqueItems { .. } => "duplicate_value",
        ErrorKind::Minimum { .. }
        | ErrorKind::Maximum { .. }
        | ErrorKind::MinItems { .. }
        | ErrorKind::MinLength { .. }
        | ErrorKind::MaxLength { .. } => "invalid_range",
        _ => "invalid_value",
    };
    PolicyError::new(decoder::failed_field(error), reason)
}

/// A policy file that cannot be used, as the editor needs it for a repair.
pub(crate) struct Damaged {
    pub problem: PolicyError,
    /// The digest of the file's bytes. Only who saw these bytes can replace them.
    pub revision: Revision,
    /// What the file holds. `None` when it is larger than a policy may be or is not text.
    pub text: Option<String>,
}

/// The rules in force, or the damaged file.
pub(crate) fn for_edit(config: &Path, store: &Store) -> io::Result<Result<ActivePolicy, Damaged>> {
    use sha2::{Digest, Sha256};

    let mut file = match fs::File::open(config.join(POLICY_FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Ok(ActivePolicy::release()));
        }
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_POLICY_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    match ActivePolicy::parse(&bytes).and_then(|policy| {
        policy.resolve(store)?;
        Ok(policy)
    }) {
        Ok(policy) => Ok(Ok(policy)),
        Err(problem) => {
            let mut hash = Sha256::new();
            hash.update(&bytes);
            // Only an oversized file can have unread bytes here.
            let mut buffer = [0; 8192];
            loop {
                let len = file.read(&mut buffer)?;
                if len == 0 {
                    break;
                }
                hash.update(&buffer[..len]);
            }
            let revision = Revision {
                policy: hash
                    .finalize()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
                engine: ENGINE_VERSION,
            };
            let whole = bytes.len() <= MAX_POLICY_BYTES;
            Ok(Err(Damaged {
                problem,
                revision,
                text: String::from_utf8(bytes).ok().filter(|_| whole),
            }))
        }
    }
}

pub(crate) enum PublishError {
    Io,
    /// The file is no longer the one the new policy was made from.
    Changed(Revision),
}

/// A policy written and synced beside the owner's file. Nothing reads it before it is published,
/// and an unpublished one goes with this value.
pub(crate) struct StagedPolicy(PathBuf);

pub(crate) fn stage(
    paths: &dyn ade_platform::Paths,
    policy: &ActivePolicy,
) -> Result<StagedPolicy, PublishError> {
    let bytes = serde_json::to_vec_pretty(&policy.document()).map_err(|_| PublishError::Io)?;
    stage_bytes(paths, &bytes)
}

fn stage_bytes(
    paths: &dyn ade_platform::Paths,
    bytes: &[u8],
) -> Result<StagedPolicy, PublishError> {
    let dir = &paths.dirs().config;
    paths
        .ensure_private_dir(dir)
        .map_err(|_| PublishError::Io)?;
    let staged = StagedPolicy(dir.join(format!(".pick-policy-{}.tmp", Uuid::now_v7())));
    let mut file = paths
        .create_private_file(&staged.0)
        .map_err(|_| PublishError::Io)?;
    file.write_all(bytes).map_err(|_| PublishError::Io)?;
    paths.sync_file(&file).map_err(|_| PublishError::Io)?;
    Ok(staged)
}

/// The names that a damaged file's copy can have, by the file's digest. The long one is for the
/// case that the person has edited the copy under the short one.
fn damaged_names(config: &Path, damaged: &Revision) -> [PathBuf; 2] {
    let digest = damaged.policy.as_str();
    [&digest[..8], digest].map(|part| config.join(format!("pick-policy.damaged-{part}.json")))
}

/// Keep the damaged file's bytes beside it, before other rules take its place: the pauses and
/// bans in it are the owner's, and nothing else has them.
pub(crate) fn keep_damaged(
    paths: &dyn ade_platform::Paths,
    damaged: &Revision,
) -> Result<PathBuf, PublishError> {
    let config = &paths.dirs().config;
    let bytes = fs::read(config.join(POLICY_FILE)).map_err(|_| PublishError::Io)?;
    for copy in damaged_names(config, damaged) {
        match fs::read(&copy) {
            Ok(kept) if kept == bytes => return Ok(copy),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let staged = stage_bytes(paths, &bytes)?;
                fs::rename(&staged.0, &copy).map_err(|_| PublishError::Io)?;
                let _ = paths.sync_dir(config);
                return Ok(copy);
            }
            _ => {}
        }
    }
    Err(PublishError::Io)
}

/// The copy that a save cut short has made already.
pub(crate) fn damaged_copy(paths: &dyn ade_platform::Paths, damaged: &Revision) -> Option<PathBuf> {
    let [short, long] = damaged_names(&paths.dirs().config, damaged);
    [long, short].into_iter().find(|copy| copy.is_file())
}

impl StagedPolicy {
    /// Put the policy in force. A file edited since `expected` was read keeps its bytes.
    pub(crate) fn publish(
        self,
        paths: &dyn ade_platform::Paths,
        store: &Store,
        expected: &Revision,
    ) -> Result<(), PublishError> {
        let config = &paths.dirs().config;
        let current = match for_edit(config, store).map_err(|_| PublishError::Io)? {
            Ok(policy) => policy.revision,
            Err(damaged) => damaged.revision,
        };
        if current != *expected {
            return Err(PublishError::Changed(current));
        }
        fs::rename(&self.0, config.join(POLICY_FILE)).map_err(|_| PublishError::Io)?;
        // Keeps the rename through a power loss. A failure is no error: the policy is in force already.
        let _ = paths.sync_dir(config);
        Ok(())
    }
}

impl Drop for StagedPolicy {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
