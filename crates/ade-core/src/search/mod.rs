//! `search.query` (docs/contracts/search.md): finds projects, agents, tasks and mail across
//! projects for the palette. The query and the stored text are folded alike (`fold`), so «Лотос»,
//! «ЛОТОС» and «лотос» find each other; SQLite's own `lower()` and `LIKE` fold ASCII only.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::ops::ControlFlow;

use unicode_normalization::UnicodeNormalization;

use crate::{
    ipc::{internal, not_found},
    store::search::{SearchReader, SearchRow},
    supervisor::timestamp,
    wire::{
        common::{Error, ErrorCode},
        search::{Hit, Matched, QueryArgs, QueryResult, SearchKind, SkipReason, Skipped},
    },
};

const DEFAULT_LIMIT: usize = 8;
const KINDS: [SearchKind; 4] = [
    SearchKind::Project,
    SearchKind::Role,
    SearchKind::Task,
    SearchKind::Mail,
];

/// Why each kind is out of reach for this connection, if it is.
pub(crate) struct Access {
    pub(crate) project: Option<SkipReason>,
    pub(crate) role: Option<SkipReason>,
    pub(crate) task: Option<SkipReason>,
    pub(crate) mail: Option<SkipReason>,
}

impl Access {
    fn of(&self, kind: SearchKind) -> Option<SkipReason> {
        match kind {
            SearchKind::Project => self.project,
            SearchKind::Role => self.role,
            SearchKind::Task => self.task,
            SearchKind::Mail => self.mail,
        }
    }
}

/// Unicode compatibility form (NFKC), lower case, and ё as е.
pub(crate) fn fold(text: &str) -> String {
    text.nfkc()
        .flat_map(char::to_lowercase)
        .map(|ch| if ch == 'ё' { 'е' } else { ch })
        .collect()
}

/// The tasks and the messages read per query, newest first. A kind that stops at its limit or at
/// this cap says that more may match (`truncated`).
pub(crate) const SCAN_CAP: usize = 5_000;

pub(crate) fn query(
    reader: &SearchReader,
    args: &QueryArgs,
    access: &Access,
) -> Result<QueryResult, Error<ErrorCode>> {
    let query = Query::new(&args.text);
    let limit = args.limit.map_or(DEFAULT_LIMIT, usize::from);
    let project = args.project_id.as_deref();
    reader
        .snapshot(|reader| {
            if let Some(project) = project
                && !reader.project_live(project)?
            {
                return Ok(Err(not_found("project", project)));
            }
            let mut result = QueryResult {
                hits: Vec::new(),
                truncated: Vec::new(),
                skipped: Vec::new(),
            };
            for kind in KINDS {
                if args
                    .kinds
                    .as_ref()
                    .is_some_and(|kinds| !kinds.contains(&kind))
                {
                    continue;
                }
                if let Some(reason) = access.of(kind) {
                    result.skipped.push(Skipped { kind, reason });
                    continue;
                }
                #[cfg(feature = "test-loopback")]
                if kind == SearchKind::Task && args.text == SLOW_FOR_TESTS {
                    std::thread::sleep(SLOW_PAUSE);
                }
                let (found, more) = match kind {
                    SearchKind::Project | SearchKind::Role => {
                        let mut best = Best::new(limit);
                        reader.all(kind, project, &mut |row| {
                            if let Some((rank, matched)) = query.rank(&row) {
                                best.push(rank, matched, row);
                            }
                        })?;
                        best.finish()
                    }
                    SearchKind::Task | SearchKind::Mail => {
                        newest(reader, kind, &query, project, limit)?
                    }
                };
                if more {
                    result.truncated.push(kind);
                }
                result.hits.extend(found.into_iter().map(|found| Hit {
                    kind,
                    project_id: found.row.project_id,
                    id: found.row.id,
                    title: found.row.title,
                    detail: found.row.detail,
                    state: found.row.state,
                    task_id: found.row.task_id,
                    task_key: found.row.task_key,
                    role_id: found.row.role_id,
                    matched: found.matched,
                    at: timestamp(found.row.at),
                }));
            }
            Ok(Ok(result))
        })
        .map_err(|_| internal())?
}

/// A query the loopback tests send to hold a search open, so they can show that the core goes
/// on writing meanwhile.
#[cfg(feature = "test-loopback")]
const SLOW_FOR_TESTS: &str = "ade-test:slow-search";
#[cfg(feature = "test-loopback")]
const SLOW_PAUSE: std::time::Duration = std::time::Duration::from_secs(3);

/// Tasks or mail: a task whose key is the query, then the newest rows that match, up to `limit`
/// and at most `SCAN_CAP` read, ranked among themselves. The read stops as soon as the result is
/// full. True when it stopped before the end, so more may match.
fn newest(
    reader: &SearchReader,
    kind: SearchKind,
    query: &Query,
    project: Option<&str>,
    limit: usize,
) -> rusqlite::Result<(Vec<Found>, bool)> {
    let mut found = Vec::new();
    if kind == SearchKind::Task {
        for row in reader.tasks_by_key(&query.keys(), project)? {
            if row.key.as_deref().map(fold).as_deref() == Some(query.phrase.as_str()) {
                found.push(Found {
                    rank: 0,
                    matched: Matched::Key,
                    row,
                });
            }
        }
    }
    if found.len() >= limit {
        found.truncate(limit);
        return Ok((found, true));
    }
    let keyed: HashSet<String> = found.iter().map(|found| found.row.id.clone()).collect();
    let more = reader.newest(kind, project, SCAN_CAP, &mut |row| {
        if keyed.contains(&row.id) {
            return ControlFlow::Continue(());
        }
        let Some((rank, matched)) = query.rank(&row) else {
            return ControlFlow::Continue(());
        };
        found.push(Found { rank, matched, row });
        if found.len() >= limit {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })?;
    found.sort_by(order);
    Ok((found, more))
}

/// Rank, open before closed and archived, then the newest.
fn order(a: &Found, b: &Found) -> std::cmp::Ordering {
    (a.rank, a.row.closed, Reverse(a.row.at), &a.row.id).cmp(&(
        b.rank,
        b.row.closed,
        Reverse(b.row.at),
        &b.row.id,
    ))
}

struct Query {
    /// The text as typed, trimmed.
    typed: String,
    /// The folded text with its words joined by one space.
    phrase: String,
    words: Vec<String>,
}

impl Query {
    fn new(text: &str) -> Self {
        let folded = fold(text);
        let words: Vec<String> = folded.split_whitespace().map(str::to_owned).collect();
        Self {
            typed: text.trim().to_owned(),
            phrase: words.join(" "),
            words,
        }
    }

    /// The query as a task key may be stored: as typed, and folded then in upper case.
    fn keys(&self) -> Vec<String> {
        let upper = self.phrase.to_uppercase();
        let mut keys = vec![self.typed.clone(), upper];
        keys.dedup();
        keys
    }

    fn all_in(&self, text: &str) -> bool {
        self.words.iter().all(|word| text.contains(word.as_str()))
    }

    /// Exact key, title prefix, every word in the title, then a key prefix or every word in the
    /// title and body together. Lower ranks come first.
    fn rank(&self, row: &SearchRow) -> Option<(u8, Matched)> {
        let key = row.key.as_deref().map(fold);
        if key.as_deref() == Some(self.phrase.as_str()) {
            return Some((0, Matched::Key));
        }
        let title = fold(&row.title);
        let saved = row.saved_title.as_deref().map(fold);
        let titles = std::iter::once(title.as_str()).chain(saved.as_deref());
        if let Some(rank) = titles
            .filter_map(|title| {
                if title.starts_with(&self.phrase) {
                    Some(1)
                } else {
                    self.all_in(title).then_some(2)
                }
            })
            .min()
        {
            return Some((rank, Matched::Title));
        }
        if key.is_some_and(|key| key.starts_with(&self.phrase)) {
            return Some((3, Matched::Key));
        }
        if !row.body.is_empty() && self.all_in(&format!("{title}\n{}", fold(&row.body))) {
            return Some((3, Matched::Body));
        }
        None
    }
}

struct Found {
    rank: u8,
    matched: Matched,
    row: SearchRow,
}

/// The best `limit` projects or roles, without keeping every match of a short query.
struct Best {
    limit: usize,
    found: Vec<Found>,
    more: bool,
}

impl Best {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            found: Vec::new(),
            more: false,
        }
    }

    fn push(&mut self, rank: u8, matched: Matched, row: SearchRow) {
        self.found.push(Found { rank, matched, row });
        if self.found.len() >= self.limit * 4 + 16 {
            self.prune();
        }
    }

    fn prune(&mut self) {
        self.found.sort_by(order);
        if self.found.len() > self.limit {
            self.more = true;
            self.found.truncate(self.limit);
        }
    }

    /// The hits in order, and whether there were more.
    fn finish(mut self) -> (Vec<Found>, bool) {
        self.prune();
        (self.found, self.more)
    }
}
