//! The versioned policy file: strict parsing, validation, references and revision.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt,
    io::{self, Read},
    path::Path,
    sync::LazyLock,
};

use boon::{Compiler, ErrorKind, SchemaIndex, Schemas, SchemeUrlLoader, ValidationError};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Number, Value};

use crate::{
    store::{Store, StoreError, hash_arguments},
    supervisor::timestamp,
    wire::agents::AccountClient,
};

pub const POLICY_FILE: &str = "pick-policy.json";
pub const MAX_POLICY_BYTES: usize = 256 * 1024;
/// Raise it when the same policy and snapshot can give another pick.
pub const ENGINE_VERSION: u32 = 1;

const REPEATED: &str = "repeated field";
const DEFAULT: &str = include_str!("default-policy.json");
const SCHEMA: &str = include_str!("../../../../contracts/core-ipc/pick-policy.schema.json");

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub version: u32,
    pub owner: OwnerPolicy,
    pub kinds: BTreeMap<Kind, Vec<PickOption>>,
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
    pub risk: BTreeSet<Risk>,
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
    pub stay_kinds: BTreeSet<Kind>,
    pub min_sample_hours: u32,
    pub weekly_floor_pct: u8,
}

impl Default for ClaudeReserve {
    fn default() -> Self {
        Self {
            enabled: true,
            stay_kinds: BTreeSet::from([Kind::Design]),
            min_sample_hours: 12,
            weekly_floor_pct: 50,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectRule {
    pub kinds: BTreeMap<Kind, Vec<PickOption>>,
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

fn all_risks() -> BTreeSet<Risk> {
    BTreeSet::from([Risk::Low, Risk::Medium, Risk::High])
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub policy: String,
    pub engine: u32,
}

/// A validated policy and its revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivePolicy {
    policy: Policy,
    revision: Revision,
}

impl std::ops::Deref for ActivePolicy {
    type Target = Policy;

    fn deref(&self) -> &Policy {
        &self.policy
    }
}

impl ActivePolicy {
    /// The release's embedded policy, used while the owner has no file.
    pub fn release() -> Self {
        Self::parse(DEFAULT.as_bytes()).expect("the embedded pick policy is valid")
    }

    /// Validate a complete document. References to accounts, projects and overflow entries need
    /// the store: see [`Self::resolve`].
    pub fn parse(bytes: &[u8]) -> Result<Self, PolicyError> {
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(PolicyError::new("", "too_large"));
        }
        let document = strict(bytes)?;
        let (schemas, index) = &*COMPILED;
        schemas
            .validate(&document, *index)
            .map_err(|error| diagnostic(&error))?;
        let mut policy: Policy =
            serde_json::from_value(document).map_err(|_| PolicyError::new("", "invalid_value"))?;
        policy.normalize()?;
        let Ok(Value::Object(canonical)) = serde_json::to_value(&policy) else {
            return Err(PolicyError::new("", "invalid_value"));
        };
        let digest =
            hash_arguments(&canonical).map_err(|_| PolicyError::new("", "invalid_value"))?;
        Ok(Self {
            policy,
            revision: Revision {
                policy: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
                engine: ENGINE_VERSION,
            },
        })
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
    let file = match std::fs::File::open(config.join(POLICY_FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ActivePolicy::release()),
        Err(_) => return Err(PolicyError::new("", "unreadable")),
    };
    let mut bytes = Vec::new();
    file.take(MAX_POLICY_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PolicyError::new("", "unreadable"))?;
    let policy = ActivePolicy::parse(&bytes)?;
    policy.resolve(store)?;
    Ok(policy)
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

    pub fn model_paused(&self, project: &str, client: AccountClient, model: &str) -> bool {
        self.paused_models
            .iter()
            .chain(
                self.projects
                    .get(project)
                    .into_iter()
                    .flat_map(|rule| &rule.paused_models),
            )
            .any(|pause| pause.client == client && pause.model == model)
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

fn unique_options(root: &str, kinds: &BTreeMap<Kind, Vec<PickOption>>) -> Result<(), PolicyError> {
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

static COMPILED: LazyLock<(Schemas, SchemaIndex)> = LazyLock::new(|| {
    let schema: Value = serde_json::from_str(SCHEMA).expect("the policy schema is JSON");
    let id = schema["$id"]
        .as_str()
        .expect("the schema has an id")
        .to_owned();
    let mut compiler = Compiler::new();
    compiler.use_loader(Box::new(SchemeUrlLoader::new()));
    compiler
        .add_resource(&id, schema)
        .expect("the policy schema is a resource");
    let mut schemas = Schemas::new();
    let index = compiler
        .compile(&id, &mut schemas)
        .expect("the policy schema compiles");
    (schemas, index)
});

/// The first failed rule as a field and a reason.
fn diagnostic(mut error: &ValidationError<'_, '_>) -> PolicyError {
    while let Some(cause) = error.causes.first() {
        error = cause;
    }
    let mut pointer = error.instance_location.to_string();
    let mut member = |name: &str| {
        pointer.push('/');
        pointer.push_str(&escape(name));
    };
    let reason = match &error.kind {
        ErrorKind::AdditionalProperties { got } => {
            got.first().into_iter().for_each(|name| member(name));
            "unknown_field"
        }
        ErrorKind::Required { want } => {
            want.first().into_iter().for_each(|name| member(name));
            "missing_field"
        }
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
    PolicyError::new(pointer, reason)
}

fn escape(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// JSON that refuses a repeated key at any depth, which `serde_json` would overwrite silently.
fn strict(bytes: &[u8]) -> Result<Value, PolicyError> {
    let path = RefCell::new(String::new());
    let mut input = serde_json::Deserializer::from_slice(bytes);
    let parsed = Strict(&path)
        .deserialize(&mut input)
        .and_then(|value| input.end().map(|()| value));
    parsed.map_err(|error| {
        let reason = if error.to_string().starts_with(REPEATED) {
            "duplicate_field"
        } else {
            "invalid_json"
        };
        PolicyError::new(path.take(), reason)
    })
}

/// Carries the pointer of the value being read. It is left in place when a value fails.
struct Strict<'a>(&'a RefCell<String>);

impl Strict<'_> {
    fn enter(&self, member: &str) -> usize {
        let mut path = self.0.borrow_mut();
        let parent = path.len();
        path.push('/');
        path.push_str(&escape(member));
        parent
    }
}

impl<'de> DeserializeSeed<'de> for Strict<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<Value, D::Error> {
        input.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    /// `1.0` is the integer 1 in JSON Schema, so it is stored as one.
    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        let whole = value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0;
        Ok(if whole {
            Value::from(value as i64)
        } else {
            Number::from_f64(value).map_or(Value::Null, Value::Number)
        })
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.into()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        let mut list = Vec::new();
        loop {
            let parent = self.enter(&list.len().to_string());
            let Some(item) = items.next_element_seed(Strict(self.0))? else {
                self.0.borrow_mut().truncate(parent);
                return Ok(Value::Array(list));
            };
            self.0.borrow_mut().truncate(parent);
            list.push(item);
        }
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let mut fields = Map::new();
        while let Some(key) = entries.next_key::<String>()? {
            let parent = self.enter(&key);
            if fields.contains_key(&key) {
                return Err(A::Error::custom(REPEATED));
            }
            let value = entries.next_value_seed(Strict(self.0))?;
            self.0.borrow_mut().truncate(parent);
            fields.insert(key, value);
        }
        Ok(Value::Object(fields))
    }
}
