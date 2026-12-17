//! `search.query` (docs/contracts/search.md): finds projects, agents, tasks and mail across
//! projects for the palette. The query and the stored text are folded alike (`fold`), so «Лотос»,
//! «ЛОТОС» and «лотос» find each other; SQLite's own `lower()` and `LIKE` fold ASCII only.

use std::cmp::Reverse;

use unicode_normalization::UnicodeNormalization;

use crate::{
    ipc::{internal, not_found},
    store::{Store, search::SearchRow},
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

pub(crate) fn query(
    store: &Store,
    args: &QueryArgs,
    access: &Access,
) -> Result<QueryResult, Error<ErrorCode>> {
    let query = Query::new(&args.text);
    let limit = args.limit.map_or(DEFAULT_LIMIT, usize::from);
    if let Some(project) = &args.project_id
        && store
            .project(project)
            .map_err(|_| internal())?
            .is_none_or(|record| record.removed_at.is_some())
    {
        return Err(not_found("project", project));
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
        let mut best = Best::new(limit);
        store
            .search_rows(kind, args.project_id.as_deref(), &mut |row| {
                if let Some((rank, matched)) = query.rank(&row) {
                    best.push(rank, matched, row);
                }
            })
            .map_err(|_| internal())?;
        let (found, more) = best.finish();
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
    Ok(result)
}

struct Query {
    /// The folded text with its words joined by one space.
    phrase: String,
    words: Vec<String>,
}

impl Query {
    fn new(text: &str) -> Self {
        let folded = fold(text);
        let words: Vec<String> = folded.split_whitespace().map(str::to_owned).collect();
        Self {
            phrase: words.join(" "),
            words,
        }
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
        if title.starts_with(&self.phrase) {
            return Some((1, Matched::Title));
        }
        if self.all_in(&title) {
            return Some((2, Matched::Title));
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

/// The best `limit` hits of one kind, without keeping every match of a short query.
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
        // Open before closed and archived, then the newest.
        self.found.sort_by(|a, b| {
            (a.rank, a.row.closed, Reverse(a.row.at), &a.row.id).cmp(&(
                b.rank,
                b.row.closed,
                Reverse(b.row.at),
                &b.row.id,
            ))
        });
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
