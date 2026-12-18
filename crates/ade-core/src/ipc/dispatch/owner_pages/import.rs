use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use ade_platform::Paths;
use chrono::{DateTime, NaiveDateTime, Utc};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Entry, Result, checked, conflict, date, media, now, timestamp, valid_url};
use crate::{
    ipc::{error, receipts::Receipt},
    store::{Change, ProjectRecord, Store},
    wire::{
        common::ErrorCode,
        owner_pages::{ImportPreview, ImportSelection, MediaInput},
    },
};

const JSONL_BYTES: u64 = 4 * 1024 * 1024;
const CARD_BYTES: u64 = 128 * 1024;
const IMPORT_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const JOURNAL_LIMIT: usize = 2000;
const CARD_LIMIT: usize = 500;
const TTL: i64 = 15 * 60 * 1000;
const ACTIONS: &[(&str, &str)] = &[
    ("yes", "Yes"),
    ("rework", "Rework"),
    ("no", "No"),
    ("later", "Later"),
];

#[derive(Default)]
pub(crate) struct Previews(Mutex<VecDeque<Preview>>);

struct Preview {
    id: String,
    expires: i64,
    project: ProjectRecord,
    input: ImportPreview,
    digest: [u8; 32],
}

impl Previews {
    pub(crate) fn remove_project(&self, id: &str) {
        self.0
            .lock()
            .expect("owner page previews poisoned")
            .retain(|p| p.project.id != id);
    }
}

#[derive(Default)]
struct Plan {
    proposals: Vec<Value>,
    decisions: Vec<Value>,
    media: Vec<media::Staged>,
    bytes: u64,
    excluded: u32,
    candidates: Vec<Value>,
    issues: Vec<Value>,
    more_issues: bool,
    digest: Sha256,
}

impl Plan {
    fn issue(&mut self, issue: Value) {
        if self.issues.len() == 100 {
            self.more_issues = true;
        } else {
            self.issues.push(issue);
        }
    }

    fn confirmable(&self) -> bool {
        self.issues.is_empty() && (!self.proposals.is_empty() || !self.decisions.is_empty())
    }

    fn fingerprint(&mut self, bytes: &[u8]) {
        self.digest.update(bytes.len().to_be_bytes());
        self.digest.update(bytes);
    }

    fn digest(&self) -> [u8; 32] {
        self.digest.clone().finalize().into()
    }
}

pub(super) fn preview(
    entry: &Entry<'_>,
    store: MutexGuard<'_, Store>,
    project: &ProjectRecord,
    input: &ImportPreview,
) -> Result<Value> {
    check_markers(&store, input)?;
    drop(store);
    let plan = inspect(entry.service.platform.paths.as_ref(), project, input, false);
    let store = entry.lock();
    recheck_project(entry, &store, project)?;
    check_markers(&store, input)?;
    let mut id = None;
    if plan.confirmable() {
        let key = uuid::Uuid::now_v7().to_string();
        let mut previews = entry
            .service
            .owner_pages_previews
            .0
            .lock()
            .expect("owner page previews poisoned");
        let at = now();
        previews.retain(|preview| preview.expires > at);
        if previews.len() == 8 {
            previews.pop_front();
        }
        previews.push_back(Preview {
            id: key.clone(),
            expires: at + TTL,
            project: project.clone(),
            input: input.clone(),
            digest: plan.digest(),
        });
        id = Some(key);
    }
    Ok(
        json!({"project_id":project.id,"preview_id":id,"decisions_found":input.decision_file.is_some(),
        "proposals_found":input.proposal_folder.is_some(),
        "verdict_source": if input.verdict_journal.is_some() {"journal"} else if input.no_verdict_journal==Some(true) {"declared_absent"} else {"not_applicable"},
        "counts":{"proposals":plan.proposals.len(),"decisions":plan.decisions.len(),"excluded_proposals":plan.excluded,
                  "media_count":plan.media.len(),"media_bytes":plan.bytes},
        "candidates":plan.candidates, "issues":plan.issues, "more_issues":plan.more_issues}),
    )
}

pub(super) fn confirm(
    entry: &Entry<'_>,
    store: MutexGuard<'_, Store>,
    project: &ProjectRecord,
    receipt: &Receipt,
    selection: &ImportSelection,
) -> Result<Value> {
    let (input, digest) = load_preview(entry, project, selection)?;
    check_markers(&store, &input)?;
    drop(store);

    let paths = entry.service.platform.paths.as_ref();
    let mut plan = inspect(paths, project, &input, true);

    let mut store = entry.lock();
    recheck_project(entry, &store, project)?;
    if let Some(replay) = receipt.check(&*store)? {
        return Ok(json!(replay));
    }
    check_markers(&store, &input)?;
    load_preview(entry, project, selection)?;
    if !plan.confirmable() || plan.digest() != digest {
        return Err(conflict("source_changed"));
    }
    let mut sources = Vec::new();
    if !plan.decisions.is_empty() {
        sources.push("decisions");
    }
    if !plan.proposals.is_empty() {
        sources.push("proposals");
    }
    let at = timestamp(now());
    let changes: Vec<_> = plan
        .decisions
        .iter()
        .map(Change::OwnerDecision)
        .chain(plan.proposals.iter().map(Change::OwnerRound))
        .chain(
            sources
                .iter()
                .map(|source| Change::OwnerImport(&project.id, source, &at)),
        )
        .collect();
    let result = json!({"project_id":project.id,"imported_sources":sources,
        "imported_proposals":plan.proposals.len(),"imported_decisions":plan.decisions.len(),"imported_media":plan.media.len()});
    let (reply, committed) = entry.commit(&mut store, receipt, &changes, result, "all")?;
    if committed {
        plan.media.iter_mut().for_each(media::Staged::keep);
    }
    forget(entry, selection);
    Ok(reply)
}

fn same_registration(left: &ProjectRecord, right: &ProjectRecord) -> bool {
    left.added_at == right.added_at
        && left.file_id == right.file_id
        && left.canonical_path == right.canonical_path
        && left.common_dir_file_id == right.common_dir_file_id
}

fn recheck_project(entry: &Entry<'_>, store: &Store, project: &ProjectRecord) -> Result<()> {
    let current = entry.authorize(store)?;
    let paths = entry.service.platform.paths.as_ref();
    if !same_registration(project, &current)
        || paths
            .file_id(current.canonical_path.as_path())
            .ok()
            .as_ref()
            != Some(&current.file_id)
    {
        return Err(conflict("destination_changed"));
    }
    Ok(())
}

fn load_preview(
    entry: &Entry<'_>,
    project: &ProjectRecord,
    selection: &ImportSelection,
) -> Result<(ImportPreview, [u8; 32])> {
    let previews = entry
        .service
        .owner_pages_previews
        .0
        .lock()
        .expect("owner page previews poisoned");
    let preview = previews
        .iter()
        .find(|preview| {
            preview.id == selection.preview_id
                && preview.project.id == project.id
                && preview.expires > now()
        })
        .ok_or_else(|| conflict("preview_expired"))?;
    if !same_registration(&preview.project, project) {
        return Err(conflict("destination_changed"));
    }
    Ok((preview.input.clone(), preview.digest))
}

pub(super) fn forget(entry: &Entry<'_>, selection: &ImportSelection) {
    entry
        .service
        .owner_pages_previews
        .0
        .lock()
        .expect("owner page previews poisoned")
        .retain(|preview| {
            preview.id != selection.preview_id || preview.project.id != entry.project
        });
}

fn check_markers(store: &Store, input: &ImportPreview) -> Result<()> {
    for (selected, kind) in [
        (input.decision_file.is_some(), "decisions"),
        (input.proposal_folder.is_some(), "proposals"),
    ] {
        if selected && checked(store.owner_imported(&input.project_id, kind))? {
            return Err(error(
                ErrorCode::Conflict,
                "This source was already imported",
                false,
                json!({"reason":"already_imported","source_kind":kind}),
            ));
        }
    }
    Ok(())
}

fn inspect(paths: &dyn Paths, project: &ProjectRecord, input: &ImportPreview, copy: bool) -> Plan {
    let mut plan = Plan::default();
    let root = project.canonical_path.as_path();
    let mut roots = Vec::new();
    if paths.file_id(root).ok().as_ref() == Some(&project.file_id) {
        roots.extend(root.canonicalize());
    }
    if let Some(decision_file) = &input.decision_file {
        let source = Source::new("decisions");
        if let Some(bytes) = read(
            &mut plan,
            source,
            Path::new(decision_file),
            &roots,
            JSONL_BYTES,
        ) {
            decisions(&mut plan, &project.id, &bytes);
        }
    }
    if let Some(folder) = &input.proposal_folder {
        let journal = input.verdict_journal.as_deref().map(Path::new);
        let answered = answers(&mut plan, journal);
        cards(
            &mut plan,
            paths,
            &project.id,
            Path::new(folder),
            &roots,
            copy,
            &answered,
        );
    }
    plan
}

#[derive(Clone, Copy)]
struct Source<'a> {
    name: &'static str,
    line: Option<usize>,
    card: Option<&'a str>,
}

impl<'a> Source<'a> {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            line: None,
            card: None,
        }
    }

    fn at_line(self, line: usize) -> Self {
        Self {
            line: Some(line),
            ..self
        }
    }
    fn at_card(self, card: &'a str) -> Self {
        Self {
            card: Some(card),
            ..self
        }
    }

    fn issue(self, plan: &mut Plan, reason: &str, field: Option<&str>, index: Option<usize>) {
        let mut issue = json!({"source":self.name,"reason":reason});
        if let Some(line) = self.line {
            issue["line"] = json!(line);
        }
        if let Some(card) = self.card {
            issue["card_id"] = json!(card);
        }
        if let Some(field) = field {
            issue["field"] = json!(field);
        }
        if let Some(index) = index {
            issue["media_index"] = json!(index);
        }
        plan.issue(issue);
    }
}

fn read(
    plan: &mut Plan,
    src: Source<'_>,
    path: &Path,
    roots: &[PathBuf],
    limit: u64,
) -> Option<Vec<u8>> {
    let (_, file) = match media::open_allowed(path, roots) {
        Ok(opened) => opened,
        Err(err) => {
            src.issue(
                plan,
                match err.kind() {
                    io::ErrorKind::NotFound => "missing_source",
                    io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput => "invalid_path",
                    _ => "unreadable",
                },
                None,
                None,
            );
            return None;
        }
    };
    let mut bytes = Vec::new();
    if file.take(limit + 1).read_to_end(&mut bytes).is_err() {
        src.issue(plan, "unreadable", None, None);
        return None;
    }
    if bytes.len() as u64 > limit {
        src.issue(plan, "limit_exceeded", None, None);
        return None;
    }
    plan.fingerprint(&bytes);
    Some(bytes)
}

// The legacy IDs are based on the source object's ECMAScript serialization.
// Keep member order and decline duplicate keys before converting to a Value.
enum Ordered {
    Primitive(Value),
    Array(Vec<Self>),
    Object(Vec<(String, Self)>),
}

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> std::result::Result<Self, D::Error> {
        struct OrderedVisitor;
        impl<'de> Visitor<'de> for OrderedVisitor {
            type Value = Ordered;
            fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                fmt.write_str("JSON")
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Primitive(Value::Null))
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Primitive(json!(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Primitive(json!(v as f64)))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Primitive(json!(v as f64)))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Primitive(json!(v)))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Primitive(json!(v)))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Ordered, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = seq.next_element()? {
                    values.push(value);
                }
                Ok(Ordered::Array(values))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Ordered, A::Error> {
                let mut keys = HashSet::new();
                let mut pairs: Vec<(String, Ordered)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Ordered>()? {
                    if !keys.insert(key.clone()) {
                        return Err(de::Error::custom("duplicate key"));
                    }
                    pairs.push((key, value));
                }
                pairs.sort_by_key(|(key, _)| {
                    key.parse::<u32>()
                        .ok()
                        .filter(|i| *i < u32::MAX && i.to_string() == *key)
                        .unwrap_or(u32::MAX)
                });
                Ok(Ordered::Object(pairs))
            }
        }
        decoder.deserialize_any(OrderedVisitor)
    }
}

impl Ordered {
    fn js_json(&self) -> String {
        match self {
            Self::Primitive(value) => value.as_f64().map_or_else(|| value.to_string(), js_number),
            Self::Array(values) => format!(
                "[{}]",
                values
                    .iter()
                    .map(Self::js_json)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::Object(pairs) => format!(
                "{{{}}}",
                pairs
                    .iter()
                    .map(|(k, v)| format!("{}:{}", json!(k), v.js_json()))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        }
    }
}

fn js_number(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    if (1e-6..1e21).contains(&value.abs()) {
        return value.to_string();
    }
    let formatted = format!("{value:e}");
    formatted.split_once('e').map_or_else(
        || formatted.clone(),
        |(mantissa, exponent)| {
            let separator = if exponent.starts_with('-') { "e" } else { "e+" };
            format!("{mantissa}{separator}{exponent}")
        },
    )
}

fn parse(plan: &mut Plan, src: Source<'_>, bytes: &[u8]) -> Option<(Value, String)> {
    match serde_json::from_slice::<Ordered>(bytes) {
        Ok(ordered) => {
            let raw = ordered.js_json();
            match serde_json::from_str::<Value>(&raw) {
                Ok(value) if value.is_object() => Some((value, raw)),
                _ => {
                    src.issue(plan, "invalid_type", None, None);
                    None
                }
            }
        }
        Err(err) => {
            let reason = if err.to_string().starts_with("duplicate key") {
                "duplicate_key"
            } else {
                "malformed_json"
            };
            src.issue(plan, reason, None, None);
            None
        }
    }
}

fn rows(bytes: &[u8]) -> impl Iterator<Item = (usize, &[u8])> {
    bytes
        .split(|b| *b == b'\n')
        .enumerate()
        .filter(|(_, line)| line.iter().any(|b| !b.is_ascii_whitespace()))
        .map(|(i, line)| (i + 1, line))
}

fn first<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value[*key].as_str().filter(|text| !text.trim().is_empty()))
}

fn bounded(text: &str, max: usize) -> bool {
    text.chars().count() <= max
}

fn topic(text: &str) -> Option<String> {
    let mapped = text
        .trim()
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-");
    (mapped.starts_with(|c: char| c.is_ascii_lowercase()) && bounded(&mapped, 64)).then_some(mapped)
}

fn links(value: &Value, extra: Option<&str>) -> Option<Vec<Value>> {
    let mut links = Vec::new();
    if !value.is_null() {
        for link in value.as_array()? {
            let url = link.as_str().or_else(|| link["url"].as_str())?;
            let name = first(link, &["label", "title"]).unwrap_or(url);
            if !valid_url(url) || !bounded(url, 2048) || !bounded(name, 200) {
                return None;
            }
            links.push(json!({"label":name,"url":url}));
        }
    }
    if let Some(url) = extra {
        if !valid_url(url) || !bounded(url, 2048) {
            return None;
        }
        if !links.iter().any(|link| link["url"] == url) {
            let label: String = url.chars().take(200).collect();
            links.push(json!({"label":label,"url":url}));
        }
    }
    (links.len() <= 8).then_some(links)
}

fn decision_day(value: &str) -> Option<&str> {
    let value = value.trim();
    if !value.is_ascii() {
        return None;
    }
    let day = value.get(..10).filter(|day| date(day).is_some())?;
    if day == value {
        return Some(day);
    }
    let mut normalized = value.to_owned();
    if normalized.as_bytes().get(15) == Some(&b'x') {
        normalized.replace_range(15..16, "0");
    }
    if NaiveDateTime::parse_from_str(&normalized, "%Y-%m-%dT%H:%M").is_ok()
        || NaiveDateTime::parse_from_str(&normalized, "%Y-%m-%dT%H:%M:%S%.f").is_ok()
    {
        return Some(day);
    }
    let offset = normalized
        .get(16..)?
        .find(['+', '-'])
        .map(|index| index + 16);
    if let Some(index) = offset {
        match normalized.len() - index {
            3 => normalized.push_str(":00"),
            5 => normalized.insert(index + 3, ':'),
            _ => {}
        }
    }
    if normalized
        .as_bytes()
        .get(16)
        .is_some_and(|byte| matches!(byte, b'Z' | b'+' | b'-'))
    {
        normalized.insert_str(16, ":00");
    }
    DateTime::parse_from_rfc3339(&normalized).ok().map(|_| day)
}

fn decision_input(
    row: &Value,
    project: &str,
) -> std::result::Result<Value, (&'static str, &'static str)> {
    let at = first(row, &["at", "ts", "time", "date"]).ok_or(("at", "required_field"))?;
    let day = decision_day(at).ok_or(("at", "invalid_date"))?;
    let words = first(row, &["quote", "words", "text"]).unwrap_or_default();
    let title = first(
        row,
        &["title", "decision", "what", "summary", "context", "action"],
    )
    .or_else(|| (!words.is_empty()).then_some(words))
    .ok_or(("title", "required_field"))?;
    if !bounded(title, 200) {
        return Err(("title", "limit_exceeded"));
    }
    if !bounded(words, 8000) {
        return Err(("words", "limit_exceeded"));
    }
    let mut topics = Vec::new();
    if let Some(values) = row.get("topics") {
        let values = values
            .as_array()
            .filter(|v| (1..=4).contains(&v.len()))
            .ok_or(("topics", "invalid_value"))?;
        for value in values {
            let key = value
                .as_str()
                .and_then(topic)
                .ok_or(("topics", "invalid_value"))?;
            if topics.contains(&key) {
                return Err(("topics", "duplicate_id"));
            }
            topics.push(key);
        }
    } else {
        topics.push(
            topic(first(row, &["area"]).unwrap_or("unsorted")).ok_or(("area", "invalid_value"))?,
        );
    }
    let recorder = first(row, &["by", "owner", "who"]);
    if recorder.is_some_and(|label| !bounded(label, 200)) {
        return Err(("by", "limit_exceeded"));
    }
    let src = first(row, &["source"]);
    let url = src.filter(|text| text.starts_with("http://") || text.starts_with("https://"));
    let provenance = src.filter(|_| url.is_none());
    if provenance.is_some_and(|v| !bounded(v, 512)) {
        return Err(("source", "limit_exceeded"));
    }
    let links = links(&row["links"], url).ok_or(("links", "invalid_value"))?;
    let withdrawn = match row.get("withdrawn") {
        Some(value) => value.as_bool().ok_or(("withdrawn", "invalid_type"))?,
        None => false,
    };
    Ok(
        json!({"id":uuid::Uuid::now_v7(),"project_id":project,"date":day,"created_at":timestamp(now()),
              "topics":topics,"title":title,"words":words,"links":links,
              "recorded_by":recorder.map(|label|json!({"role_id":null,"label":label})),"source_reference":provenance,"withdrawn":withdrawn}),
    )
}

fn decisions(plan: &mut Plan, project: &str, bytes: &[u8]) {
    let source = Source::new("decisions");
    let mut ids = HashMap::new();
    let mut seen: HashMap<String, u32> = HashMap::new();
    let mut records = Vec::new();
    for (position, (line, raw)) in rows(bytes).enumerate() {
        let src = source.at_line(line);
        if position == JOURNAL_LIMIT {
            src.issue(plan, "limit_exceeded", None, None);
            break;
        }
        let Some((row, serialized)) = parse(plan, src, raw) else {
            continue;
        };
        if row.get("v").is_some_and(|v| v.as_u64() != Some(1)) {
            src.issue(plan, "unsupported_version", Some("v"), None);
            continue;
        }
        let legacy = if let Some(id) = first(&row, &["id"]) {
            id.to_owned()
        } else {
            let hash = Sha256::digest(serialized);
            let mut id = String::from("h");
            use std::fmt::Write;
            for byte in &hash[..6] {
                let _ = write!(&mut id, "{byte:02x}");
            }
            let count = seen.entry(id.clone()).or_default();
            *count += 1;
            if *count > 1 {
                let _ = write!(&mut id, "-{count}");
            }
            id
        };
        if !bounded(&legacy, 128) {
            src.issue(plan, "limit_exceeded", Some("id"), None);
            continue;
        }
        let mut decision = match decision_input(&row, project) {
            Ok(value) => value,
            Err((field, reason)) => {
                src.issue(plan, reason, Some(field), None);
                continue;
            }
        };
        if ids.contains_key(&legacy) {
            src.issue(plan, "duplicate_id", Some("id"), None);
            continue;
        }
        decision["legacy_id"] = json!(legacy);
        let parent = first(&row, &["replaces"]).map(str::to_owned);
        ids.insert(legacy.clone(), records.len());
        records.push((line, legacy, parent, decision));
    }
    let mut successors = HashMap::new();
    let mut parents = Vec::with_capacity(records.len());
    for (line, legacy, parent, decision) in &records {
        let src = source.at_line(*line);
        let predecessor = parent.as_ref().and_then(|id| ids.get(id).copied());
        if predecessor.is_none() && (parent.is_some() || decision["withdrawn"] == true) {
            src.issue(plan, "missing_predecessor", Some("replaces"), None);
        }
        if let Some(index) = predecessor
            && successors.insert(index, legacy).is_some()
        {
            src.issue(plan, "forked_chain", Some("replaces"), None);
        }
        parents.push(predecessor);
    }
    for (index, (line, legacy, parent, decision)) in records.iter().enumerate() {
        let mut path = HashSet::new();
        let mut next = Some(index);
        while let Some(at) = next {
            if !path.insert(at) {
                source
                    .at_line(*line)
                    .issue(plan, "cyclic_chain", Some("replaces"), None);
                break;
            }
            next = parents[at];
        }
        let mut decision = decision.clone();
        decision["replaces"] =
            parents[index].map_or(Value::Null, |parent| records[parent].3["id"].clone());
        plan.candidates.push(
            json!({"kind":"decision","line":line,"title":decision["title"],"date":decision["date"],
            "topics":decision["topics"],"legacy_id":legacy,"replaces_legacy_id":parent,
            "current":!successors.contains_key(&index) && decision["withdrawn"]==false,
            "withdrawn":decision["withdrawn"]}),
        );
        plan.decisions.push(decision);
    }
}

fn answers(plan: &mut Plan, path: Option<&Path>) -> HashSet<(String, u32)> {
    let mut answered = HashSet::new();
    let Some(path) = path else { return answered };
    let source = Source::new("verdicts");
    let roots = path
        .parent()
        .and_then(|p| p.canonicalize().ok())
        .into_iter()
        .collect::<Vec<_>>();
    let Some(bytes) = read(plan, source, path, &roots, JSONL_BYTES) else {
        return answered;
    };
    let mut ids = HashSet::new();
    for (position, (line, raw)) in rows(&bytes).enumerate() {
        let src = source.at_line(line);
        if position == JOURNAL_LIMIT {
            src.issue(plan, "limit_exceeded", None, None);
            break;
        }
        let Some((row, _)) = parse(plan, src, raw) else {
            continue;
        };
        if row["v"] != 1 {
            src.issue(plan, "unsupported_version", Some("v"), None);
            continue;
        }
        let item = (|| {
            let id = row["id"].as_str().filter(|id| card_id(id))?;
            let round = round_number(&row)?;
            let action = row["verdict"]
                .as_str()
                .filter(|action| ACTIONS.iter().any(|(key, _)| key == action))?;
            let request = row["requestId"].as_str().filter(|id| id.len() == 36)?;
            Some((id, round, action, uuid::Uuid::parse_str(request).ok()?))
        })();
        if let Some((id, round, _, request)) = item {
            if !ids.insert(request) {
                src.issue(plan, "duplicate_id", Some("requestId"), None);
            }
            answered.insert((id.into(), round));
        } else {
            src.issue(plan, "invalid_value", None, None);
        }
    }
    answered
}

fn round_number(row: &Value) -> Option<u32> {
    u32::try_from(row["round"].as_u64()?)
        .ok()
        .filter(|n| *n > 0)
}

fn card_id(s: &str) -> bool {
    (2..=64).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn cards(
    plan: &mut Plan,
    paths: &dyn Paths,
    project: &str,
    folder: &Path,
    roots: &[PathBuf],
    copy: bool,
    answered: &HashSet<(String, u32)>,
) {
    let src = Source::new("proposals");
    let folder = folder
        .canonicalize()
        .ok()
        .filter(|p| folder.is_absolute() && roots.iter().any(|root| p.starts_with(root)));
    let Some(folder) = folder else {
        src.issue(plan, "invalid_path", None, None);
        return;
    };
    let Ok(directory) = fs::read_dir(&folder) else {
        src.issue(plan, "unreadable", None, None);
        return;
    };
    let mut entries = Vec::new();
    for entry in directory {
        let Ok(entry) = entry else {
            src.issue(plan, "unreadable", None, None);
            return;
        };
        let Some(id) = entry
            .file_name()
            .into_string()
            .ok()
            .filter(|name| card_id(name))
        else {
            continue;
        };
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if entries.len() == CARD_LIMIT {
            src.issue(plan, "limit_exceeded", None, None);
            return;
        }
        entries.push((id, path));
    }
    entries.sort_unstable();
    for (id, dir) in entries {
        let src = src.at_card(&id);
        plan.fingerprint(id.as_bytes());
        let Some(dir) = dir
            .canonicalize()
            .ok()
            .filter(|p| p.starts_with(&folder) && p != &folder)
        else {
            src.issue(plan, "invalid_path", None, None);
            continue;
        };
        let roots = std::slice::from_ref(&dir);
        let Some(bytes) = read(plan, src, &dir.join("card.json"), roots, CARD_BYTES) else {
            continue;
        };
        let Some((card, _)) = parse(plan, src, &bytes) else {
            continue;
        };
        if card["schema"] != "team-proposal/1" {
            src.issue(plan, "unsupported_version", Some("schema"), None);
            continue;
        }
        match card["stage"].as_str() {
            Some("draft" | "building" | "shipped" | "dropped") => {
                plan.excluded += 1;
                continue;
            }
            Some("review") => {}
            _ => {
                src.issue(plan, "invalid_value", Some("stage"), None);
                continue;
            }
        }
        let Some(round) = round_number(&card) else {
            src.issue(plan, "invalid_value", Some("round"), None);
            continue;
        };
        if answered.contains(&(id.clone(), round)) {
            plan.excluded += 1;
            continue;
        }
        let Some(mut proposal) = card_input(plan, src, project, &card, round) else {
            continue;
        };
        let media = match card.get("media") {
            Some(value) => match value.as_array().filter(|items| items.len() <= 32) {
                Some(items) => items.as_slice(),
                None => {
                    src.issue(plan, "invalid_value", Some("media"), None);
                    continue;
                }
            },
            None => &[],
        };
        let mut files = Vec::new();
        let mut total = 0;
        for (index, item) in media.iter().enumerate() {
            let uploaded = media_input(item, &dir).and_then(|input| {
                let remaining = (IMPORT_BYTES - plan.bytes - total).min(media::ROUND_LIMIT - total);
                media::stage(paths, &input, roots, remaining, copy).ok()
            });
            let Some(file) = uploaded else {
                src.issue(plan, "invalid_media", Some("media"), Some(index));
                continue;
            };
            total += file.metadata["size_bytes"].as_u64().unwrap_or_default();
            plan.fingerprint(&file.digest);
            files.push(file);
        }
        if files.len() != media.len() {
            continue;
        }
        proposal["current_round"]["media"] =
            json!(files.iter().map(|file| &file.metadata).collect::<Vec<_>>());
        plan.bytes += total;
        plan.candidates.push(
            json!({"kind":"proposal","card_id":id,"title":proposal["title"],"area":proposal["area"],
                                    "round":round,"media_count":files.len(),"media_bytes":total}),
        );
        plan.media.extend(files);
        plan.proposals.push(proposal);
    }
}

fn card_input(
    plan: &mut Plan,
    src: Source<'_>,
    project: &str,
    card: &Value,
    round: u32,
) -> Option<Value> {
    let get = |key: &str, max| first(card, &[key]).filter(|value| bounded(value, max));
    let value = (|| {
        let title = get("title", 200).ok_or("title")?;
        let author = get("by", 200).ok_or("by")?;
        let area = get("area", 64).and_then(topic).ok_or("area")?;
        let at = get("reviewSince", 64)
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|s| {
                s.with_timezone(&Utc)
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            })
            .ok_or("reviewSince")?;
        let mut paragraphs = Vec::new();
        for key in ["problem", "proposal", "evidence", "cost", "risks"] {
            paragraphs.push(get(key, 20480).ok_or(key)?);
        }
        let description = paragraphs.join("\n\n");
        if !bounded(&description, 20480) {
            return Err("description");
        }
        let links = links(&card["links"], card["standUrl"].as_str()).ok_or("links")?;
        let options: Vec<_> = ACTIONS
            .iter()
            .map(|(key, label)| json!({"id":key,"action":key,"label":label}))
            .collect();
        Ok(
            json!({"id":uuid::Uuid::now_v7(),"project_id":project,"title":title,"area":area,
            "asked_by":{"role_id":null,"label":author},"created_at":at,"state":"open",
            "current_round":{"number":round,"submitted_at":at,"description":description,"options":options,
                             "links":links,"verdict":null,"media":[]}}),
        )
    })();
    match value {
        Ok(value) => Some(value),
        Err(field) => {
            src.issue(plan, "invalid_value", Some(field), None);
            None
        }
    }
}

fn media_input(value: &Value, dir: &Path) -> Option<MediaInput> {
    let name = value["file"].as_str()?;
    if !(1..=121).contains(&name.len())
        || name.contains("..")
        || !name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
    {
        return None;
    }
    let view = match value.get("view") {
        Some(value) => Some(
            value
                .as_str()
                .filter(|v| matches!(*v, "phone" | "desktop" | "other"))?
                .to_owned(),
        ),
        None => None,
    };
    let before = match value.get("before") {
        Some(v) => Some(v.as_bool()?),
        None => None,
    };
    let label = match value.get("label") {
        Some(v) => Some(v.as_str()?.to_owned()),
        None => None,
    };
    Some(MediaInput {
        path: dir.join(name).to_str()?.to_owned(),
        label,
        view,
        before,
    })
}
