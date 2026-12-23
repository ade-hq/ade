use std::{
    collections::{BTreeSet, HashSet},
    io::Read,
    path::Path,
};

use serde::de::{DeserializeSeed, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{ImportError, ImportResult, rules::EffortCeilings};
use crate::accounts::models::model_id;

const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Shape {
    String,
    Bool,
    Number,
    SafeInteger,
    PositiveInteger,
    Null,
    False,
    Array(&'static Shape, bool),
    Object(&'static [Field]),
    Map(&'static Shape),
    Either(&'static Shape, &'static Shape),
    NotImported(&'static Shape),
    /// Any JSON, for a caller that checks the shape itself.
    Any,
}

type Field = (&'static str, Shape, bool);

use Shape::{
    Any, Array, Bool, Either, False, Map, NotImported, Null, Number, Object, PositiveInteger,
    SafeInteger, String as Text,
};

macro_rules! fields {
    ($($name:ident $(! $required:literal)? : $shape:expr),* $(,)?) => {
        Object(&[$((stringify!($name), $shape, false $(|| $required)?)),*])
    };
}

const STRINGS: Shape = Array(&Text, false);
const PAUSE: Shape = Either(&Text, &Null);
const GRANT_RULE: Shape = fields!(prefer: STRINGS, exclude: NotImported(&STRINGS));
const ACCOUNT: Shape = fields!(
    id ! true: Text, client ! true: Text,
    configDir: Text, codexHome: Text, qwenHome: Text, plan: NotImported(&Text), priceUsd: NotImported(&Number),
    reservePct: Number, share: NotImported(&Number), shareNote: NotImported(&Text),
    paused: PAUSE, owner: NotImported(&Text), note: NotImported(&Text),
    googleAccount: NotImported(&Text), groups: NotImported(&STRINGS), keyFile: NotImported(&Text),
    baseUrl: NotImported(&Text), usageUrl: NotImported(&Text), workersPerDay: NotImported(&PositiveInteger),
    newWorkerRoomPct: NotImported(&Number), weeklyUnits: NotImported(&Number), oneShot: NotImported(&Bool),
    hours: NotImported(&fields!(from: Text, to: Text, utcOffset: Text)),
    credits: NotImported(&fields!(
        finishOnly: Bool, perTaskMax: NotImported(&Number), startKinds: STRINGS,
        weeklyMax: NotImported(&Number), note: Text,
    )),
    api: NotImported(&fields!(
        budgetUsd: NotImported(&Number), cycleEnd: Text, grantExpiresAt: Text,
        grantOnly: NotImported(&Bool), reservePct: Number, taskCapUsd: NotImported(&Number),
        budgetNote: Text, consoleNote: Text,
        haltsResetNote: Text, note: Text, keyFile: Text, haltsResetAt: Text,
        refusalsResetAt: Text, paused: Either(&Either(&Text, &Null), &False),
        projectCaps: NotImported(&Map(&Number)),
    )),
);
const PIN: Shape = fields!(
    root: Text, name ! true: Text, accounts ! true: Array(&Text, true),
    grantRouting: NotImported(&fields!(research: GRANT_RULE, helper: GRANT_RULE, review: GRANT_RULE)),
    overflow: NotImported(&Either(&Text, &Array(&fields!(account: Text, window: Text, maxPercent: Number), false))),
    paused: PAUSE,
);
/// A ceiling for one model has the model's name here and is an unknown field.
const MAX_EFFORT: Shape = fields!(
    default: Text, fable: Text, claude: Text, codex: Text, agy: Text, qwen: Text,
    standingAstra: NotImported(&Text),
);
const ACCOUNTS: Shape = fields!(
    accounts ! true: Array(&ACCOUNT, true), projects: Array(&PIN, false),
    claudeSwitchAtPct: Number, claudeReserve: Bool, claudeReserveStays: STRINGS, burstMax: Number,
    ownerPolicy: fields!(
        fable: Bool, noClaudeReviews: NotImported(&Bool), maxEffort: Either(&Text, &MAX_EFFORT),
    ),
    alertCommand: NotImported(&STRINGS), alertRoutes: NotImported(&fields!(info: Either(&Text, &STRINGS))),
    modelArm: NotImported(&fields!(control: Text, enabled: Bool, start: Text, variant: Text)),
    effortPair: NotImported(&fields!(
        arms: STRINGS, budgetUsd: Number, client: Text, enabled: Bool,
        kind: Text, model: Text, ownerWord: Text, pairs: Number, start: Text,
    )),
    codexBin: NotImported(&Text), wtClean: NotImported(&fields!(otherTeams: Bool)),
    newWorkerRoomPct: NotImported(&Number),
    randomLane: NotImported(&fields!(enabled: Bool, weights: Map(&Number))),
    limits: NotImported(&fields!(
        journalBytes: SafeInteger, journalRows: SafeInteger, archiveManifestBytes: SafeInteger,
        etaSnapshotBytes: SafeInteger, limitsSummaryBytes: SafeInteger,
        waitReportBytes: SafeInteger, waitReportLineChars: SafeInteger,
        failoverScanBytes: SafeInteger, failoverLineBytes: SafeInteger,
        failoverRanScanBytes: SafeInteger, failoverRanLineChars: SafeInteger,
        failoverPrecloseBytes: SafeInteger, failoverStopTailBytes: SafeInteger,
        citeReportBytes: SafeInteger, mergeGuardFlagBytes: SafeInteger,
        taskFileBytes: SafeInteger, taskIssuesBytes: SafeInteger, ownerStateBytes: SafeInteger,
        digestLineBytes: SafeInteger, unitMemory: Map(&Text),
    )),
);
const COMPACT_PROJECT: Shape = fields!(
    root: Text,
    rules: Array(&fields!(path ! true: Text, headings: NotImported(&STRINGS)), false),
    decisions: Either(&Text, &False),
    idleWithRoom: NotImported(&fields!(
        backlog: fields!(command: STRINGS, timeoutSec: Number),
        lead: fields!(role: Text),
        pm: fields!(role: Text),
    )),
    watchers: NotImported(&Array(&fields!(argv: STRINGS, name: Text, stoppedMin: Number), false)),
);
const SESSION: Shape = fields!(
    role ! true: Text, sessionId ! true: Text, project: Text,
    read: Array(&Either(&Text, &fields!(path ! true: Text, note: NotImported(&Text))), false),
    language: Either(&Text, &Null), model: Text, effort: Text,
    minTokens: NotImported(&Number), autocompactWindow: NotImported(&Number),
);
const COMPACT: Shape = fields!(
    sessions ! true: Array(&SESSION, false), projects: Array(&COMPACT_PROJECT, false),
    minTokens: NotImported(&Number), cacheAgeFromMin: NotImported(&Number), cacheAgeToMin: NotImported(&Number),
    duty: NotImported(&fields!(
        effort: Text, kind: Text, raiseStopped: Bool, waitBusyMin: Number,
        workspace: Text, rolesWorkspaces: Map(&Text), notes: NotImported(&Either(&Text, &STRINGS)),
    )),
    hungChild: NotImported(&fields!(quietMin: Number, waitQuietMin: Number, waits: STRINGS)),
    fanoutGuard: NotImported(&fields!(mode: Text)),
);

/// Fields about money, limits and prohibitions. ADE does not apply them, and the preview says so.
/// A name that is not here is an ordinary field that is not imported.
const RULES: &[&str] = &[
    "api",
    "billing",
    "budgetUsd",
    "claudeReserveFloorPct",
    "claudeReserveMinHours",
    "codexNewTaskMaxPct",
    "credits",
    "effortPair",
    "exclude",
    "fableStopPct",
    "fanoutGuard",
    "grantOnly",
    "grantRouting",
    "groups",
    "hours",
    "newWorkerRoomPct",
    "oneShot",
    "overflow",
    "perTaskMax",
    "priceUsd",
    "projectCaps",
    "taskCapUsd",
    "weeklyMax",
    "workersPerDay",
    "wtClean",
];

pub(super) struct Inputs {
    pub accounts: Value,
    pub compact: Value,
    pub digest: [[u8; 32]; 2],
    /// Schema paths of what the import leaves out, unknown fields included.
    pub not_imported: Vec<String>,
    /// Those of `not_imported` that are rules.
    pub without_effect: Vec<String>,
}

pub(super) fn read(accounts: &str, compact: &str) -> ImportResult<Inputs> {
    let mut not_imported = BTreeSet::new();
    let (accounts_hash, accounts) = load(accounts, "accounts.json", ACCOUNTS, &mut not_imported)?;
    let (compact_hash, compact) = load(compact, "compact.json", COMPACT, &mut not_imported)?;
    for (file, value, array, key) in [
        ("accounts.json", &accounts, "accounts", "id"),
        ("compact.json", &compact, "sessions", "sessionId"),
    ] {
        let mut seen = HashSet::new();
        for (index, row) in rows(value, array).iter().enumerate() {
            let id = row[key].as_str().expect("validated ID");
            if id.trim().is_empty() || !seen.insert(id) {
                return Err(ImportError::source(
                    file,
                    format!("/{array}/{index}/{key}"),
                    "empty_or_duplicate_id",
                ));
            }
        }
    }
    for (index, row) in rows(&compact, "sessions").iter().enumerate() {
        // The name goes on the client's command line as it stands.
        if row["model"]
            .as_str()
            .is_some_and(|name| model_id(name).is_none())
        {
            return Err(ImportError::source(
                "compact.json",
                format!("/sessions/{index}/model"),
                "invalid_model",
            ));
        }
    }
    collect_not_imported(ACCOUNTS, &accounts, "accounts.json", &mut not_imported);
    collect_not_imported(COMPACT, &compact, "compact.json", &mut not_imported);
    let projects = rows(&compact, "projects");
    if projects.iter().any(|row| row["decisions"] == false) {
        not_imported.insert("compact.json/projects[]/decisions".into());
    }
    let max_effort = &accounts["ownerPolicy"]["maxEffort"];
    if !max_effort.is_null() && EffortCeilings::of(max_effort).is_none() {
        not_imported.insert("accounts.json/ownerPolicy/maxEffort".into());
    }
    let without_effect = not_imported
        .iter()
        .filter(|path| {
            // Whatever the owner's policy has beyond the known names is a rule too.
            path.contains("/ownerPolicy/")
                || path
                    .rsplit('/')
                    .next()
                    .is_some_and(|name| RULES.contains(&name))
        })
        .cloned()
        .collect();
    Ok(Inputs {
        accounts,
        compact,
        digest: [accounts_hash, compact_hash],
        without_effect,
        not_imported: not_imported.into_iter().collect(),
    })
}

fn collect_not_imported(shape: Shape, value: &Value, path: &str, fields: &mut BTreeSet<String>) {
    match shape {
        // A block that is not imported still names the rules inside it.
        NotImported(inner) => {
            fields.insert(path.to_owned());
            collect_not_imported(*inner, value, path, fields);
        }
        Object(members) => {
            for (name, shape, _) in members {
                if let Some(member) = value.get(name) {
                    collect_not_imported(*shape, member, &format!("{path}/{name}"), fields);
                }
            }
        }
        Array(item, _) => {
            if let Some(items) = value.as_array() {
                let path = format!("{path}[]");
                for value in items {
                    collect_not_imported(*item, value, &path, fields);
                }
            }
        }
        Either(left, right) => {
            collect_not_imported(*left, value, path, fields);
            collect_not_imported(*right, value, path, fields);
        }
        _ => {}
    }
}

pub(super) fn rows<'a>(value: &'a Value, array: &str) -> &'a [Value] {
    value[array].as_array().map_or(&[], Vec::as_slice)
}

fn load(
    path: &str,
    file: &'static str,
    shape: Shape,
    not_imported: &mut BTreeSet<String>,
) -> ImportResult<([u8; 32], Value)> {
    let bad_file = || ImportError::source(file, String::new(), "expected_readable_regular_file");
    let path = Path::new(path);
    if !path.is_absolute() || path.file_name().and_then(|name| name.to_str()) != Some(file) {
        return Err(bad_file());
    }
    let handle = ade_platform::open_regular_nofollow(path).map_err(|_| bad_file())?;
    let mut bytes = Vec::new();
    handle
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| bad_file())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(ImportError::source(file, String::new(), "file_too_large"));
    }
    let (value, unknown) =
        parse(&bytes, shape).map_err(|(path, reason)| ImportError::source(file, path, reason))?;
    not_imported.extend(unknown.into_iter().map(|path| format!("{file}{path}")));
    Ok((Sha256::digest(bytes).into(), value))
}

/// One document without repeated keys, or the pointer and reason of what is wrong.
pub(crate) fn parse_any(bytes: &[u8]) -> Result<Value, (String, &'static str)> {
    parse(bytes, Any).map(|(value, _)| value)
}

/// The document and the schema paths of its unknown fields. Their values are not kept.
fn parse(bytes: &[u8], shape: Shape) -> Result<(Value, BTreeSet<String>), (String, &'static str)> {
    let mut notes = Notes::default();
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let value = Node {
        shape,
        path: String::new(),
        notes: &mut notes,
    }
    .deserialize(&mut decoder)
    .and_then(|value| decoder.end().map(|()| value));
    match value {
        Ok(value) => Ok((value, notes.unknown)),
        Err(_) => Err(notes
            .diagnostic
            .unwrap_or((String::new(), "malformed_json"))),
    }
}

#[derive(Default)]
struct Notes {
    diagnostic: Option<(String, &'static str)>,
    unknown: BTreeSet<String>,
}

/// `/accounts/0/api` as `/accounts[]/api`.
fn schema_path(pointer: &str) -> String {
    let mut path = String::new();
    for part in pointer.split('/').skip(1) {
        if part.bytes().all(|byte| byte.is_ascii_digit()) {
            path.push_str("[]");
        } else {
            path.push('/');
            path.push_str(part);
        }
    }
    path
}

struct Node<'a> {
    shape: Shape,
    path: String,
    notes: &'a mut Notes,
}

impl Node<'_> {
    fn fail<E: Error>(&mut self, reason: &'static str) -> E {
        self.notes.diagnostic = Some((self.path.clone(), reason));
        E::custom(reason)
    }
}

impl<'de> DeserializeSeed<'de> for Node<'_> {
    type Value = Value;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl Shape {
    fn select(self, accepts: impl Fn(Shape) -> bool + Copy) -> Option<Self> {
        match self {
            Either(a, b) => a.select(accepts).or_else(|| b.select(accepts)),
            NotImported(shape) => shape.select(accepts),
            _ if accepts(self) => Some(self),
            _ => None,
        }
    }

    fn expected(self) -> &'static str {
        match self {
            Text => "expected_string",
            Bool => "expected_boolean",
            Number => "expected_number",
            SafeInteger => "expected_safe_integer",
            PositiveInteger => "expected_positive_integer",
            Null => "expected_null",
            False => "expected_false",
            Array(..) => "expected_array",
            Object(_) | Map(_) => "expected_object",
            Either(&Text, &Null) => "expected_string_or_null",
            Either(&Text, &False) => "expected_string_or_false",
            Either(&Either(&Text, &Null), &False) => "expected_string_null_or_false",
            Either(&Text, &Array(..)) => "expected_string_or_array",
            Either(_, _) => "expected_path_string_or_object",
            NotImported(shape) => shape.expected(),
            Any => "expected_value",
        }
    }
}

impl<'de> Visitor<'de> for Node<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.shape.expected())
    }

    fn visit_str<E: Error>(mut self, value: &str) -> Result<Value, E> {
        self.shape
            .select(|shape| matches!(shape, Text | Any))
            .map(|_| Value::from(value))
            .ok_or_else(|| self.fail(self.shape.expected()))
    }

    fn visit_bool<E: Error>(mut self, value: bool) -> Result<Value, E> {
        self.shape
            .select(|shape| matches!(shape, Bool | Any) || !value && matches!(shape, False))
            .map(|_| Value::from(value))
            .ok_or_else(|| self.fail(self.shape.expected()))
    }

    fn visit_unit<E: Error>(mut self) -> Result<Value, E> {
        self.shape
            .select(|shape| matches!(shape, Null | Any))
            .map(|_| Value::Null)
            .ok_or_else(|| self.fail(self.shape.expected()))
    }

    fn visit_i64<E: Error>(mut self, value: i64) -> Result<Value, E> {
        if value >= 0 {
            return self.visit_u64(value as u64);
        }
        self.shape
            .select(|shape| {
                matches!(shape, Number | Any)
                    || matches!(shape, SafeInteger) && value >= -9_007_199_254_740_991
            })
            .map(|_| Value::from(value))
            .ok_or_else(|| self.fail(self.shape.expected()))
    }

    fn visit_u64<E: Error>(mut self, value: u64) -> Result<Value, E> {
        self.shape
            .select(|shape| {
                matches!(shape, Number | Any)
                    || value > 0 && matches!(shape, PositiveInteger)
                    || value <= 9_007_199_254_740_991 && matches!(shape, SafeInteger)
            })
            .map(|_| Value::from(value))
            .ok_or_else(|| self.fail(self.shape.expected()))
    }

    fn visit_f64<E: Error>(mut self, value: f64) -> Result<Value, E> {
        if matches!(self.shape, Any) && value.fract() == 0.0 && value.abs() < 9e15 {
            // `1.0` is the integer 1 in JSON Schema.
            return Ok(Value::from(value as i64));
        }
        self.shape
            .select(|shape| matches!(shape, Number | Any))
            .map(|_| Value::from(value))
            .ok_or_else(|| self.fail(self.shape.expected()))
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<Value, A::Error> {
        let (item, nonempty) = match self.shape.select(|shape| matches!(shape, Array(..) | Any)) {
            Some(Array(item, nonempty)) => (item, nonempty),
            Some(_) => (&Any, false),
            None => return Err(self.fail(self.shape.expected())),
        };
        let mut values = Vec::new();
        while let Some(value) = seq.next_element_seed(Node {
            shape: *item,
            path: format!("{}/{}", self.path, values.len()),
            notes: self.notes,
        })? {
            values.push(value);
        }
        if nonempty && values.is_empty() {
            return Err(self.fail("expected_nonempty_array"));
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Value, A::Error> {
        let mut fields = &[][..];
        let mut keyed = None;
        match self
            .shape
            .select(|shape| matches!(shape, Object(_) | Map(_) | Any))
        {
            Some(Object(object)) => fields = object,
            Some(Map(item)) => keyed = Some(*item),
            Some(Any) => keyed = Some(Any),
            _ => return Err(self.fail(self.shape.expected())),
        }
        let mut values = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let name;
            let (field, shape) = if let Some(Any) = keyed {
                name = key.replace('~', "~0").replace('/', "~1");
                (name.as_str(), Any)
            } else if let Some(shape) = keyed {
                ("*", shape)
            } else if let Some((field, shape, _)) = fields.iter().find(|field| field.0 == key) {
                (*field, *shape)
            } else if self.path.is_empty() && matches!(key.as_str(), "version" | "schemaVersion") {
                return Err(self.fail("unsupported_version"));
            } else {
                map.next_value::<IgnoredAny>()?;
                self.notes
                    .unknown
                    .insert(format!("{}/{key}", schema_path(&self.path)));
                continue;
            };
            let mut node = Node {
                shape,
                path: format!("{}/{field}", self.path),
                notes: self.notes,
            };
            if values.contains_key(&key) {
                return Err(node.fail("duplicate_key"));
            }
            let value = map.next_value_seed(node)?;
            values.insert(key, value);
        }
        for (field, _, required) in fields {
            if *required && !values.contains_key(*field) {
                self.path.push('/');
                self.path.push_str(field);
                return Err(self.fail("required_field"));
            }
        }
        Ok(Value::Object(values))
    }
}
