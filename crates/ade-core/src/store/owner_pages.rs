use std::{collections::HashSet, fs, io, path::Path};

use ade_platform::Paths;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params, types::Type};
use serde_json::{Value, json};

use super::{Store, StoreError, tasks::NewMail};

pub(crate) const MEDIA_DIRECTORY: &str = "owner-page-media";

pub(super) fn clean_media(paths: &dyn Paths, connection: &Connection) -> Result<(), StoreError> {
    let state = &paths.dirs().state;
    let directory = state.join(MEDIA_DIRECTORY);
    if !directory.try_exists()? {
        return Ok(());
    }
    paths.ensure_private_dir(&directory)?;
    let mut retained = HashSet::new();
    let mut files = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let (id, staged) = name
            .strip_suffix(".staged")
            .map_or((name, false), |id| (id, true));
        if uuid::Uuid::parse_str(id).is_ok_and(|id| id.get_version_num() == 7) {
            files.push((id.to_owned(), staged, entry.path()));
        }
    }
    if files.is_empty() {
        return Ok(());
    }
    collect_media(connection, &mut retained)?;
    // An older database may have been restored while the replaced database was
    // archived with its WAL. Keep the immutable files any retained copy needs.
    let mut snapshots = Vec::new();
    for entry in entries(&state.join("backups"))? {
        let path = entry?.path();
        if super::database::backup_version(&path).is_some_and(|v| v >= 27) {
            snapshots.push(path);
        }
    }
    for entry in entries(state)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && entry.file_name().to_string_lossy().starts_with("restore-")
        {
            let path = entry.path().join(super::database::DATABASE);
            if path.is_file() {
                snapshots.push(path);
            }
        }
    }
    for snapshot in snapshots {
        let result = super::database::connect(&snapshot, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .and_then(|copy| collect_media(&copy, &mut retained));
        if result.is_err() {
            // Preserve published bytes when a saved database is temporarily unreadable.
            retained.extend(
                files
                    .iter()
                    .filter(|(_, staged, _)| !staged)
                    .map(|(id, _, _)| id.clone()),
            );
            break;
        }
    }
    for (id, staged, path) in files {
        if staged || !retained.contains(&id) {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn entries(dir: &Path) -> io::Result<impl Iterator<Item = io::Result<fs::DirEntry>>> {
    match fs::read_dir(dir) {
        Ok(entries) => Ok(Some(entries).into_iter().flatten()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None.into_iter().flatten()),
        Err(error) => Err(error),
    }
}

fn collect_media(
    connection: &Connection,
    retained: &mut HashSet<String>,
) -> Result<(), StoreError> {
    let has_media: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'owner_proposal_media')",
        [],
        |row| row.get(0),
    )?;
    if has_media {
        let mut statement = connection.prepare("SELECT id FROM owner_proposal_media")?;
        for id in statement.query_map([], |row| row.get::<_, String>(0))? {
            retained.insert(id?);
        }
    }
    Ok(())
}

const DECISION_COLUMNS: &str =
    "d.id, d.project_id, d.date, d.created_at, d.replaces, d.legacy_id, d.withdrawn, d.data,
     (SELECT id FROM owner_decisions child WHERE child.replaces = d.id)";

pub(in crate::store) fn insert_round(
    connection: &Connection,
    proposal: &Value,
) -> Result<(), StoreError> {
    let id = string(proposal, "id")?;
    let round = &proposal["current_round"];
    let number = uint(round, "number")?;
    let inserted = connection.execute(
        "INSERT INTO owner_proposals VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET current_round = excluded.current_round
         WHERE owner_proposals.current_round = excluded.current_round - 1
           AND EXISTS(SELECT 1 FROM owner_proposal_verdicts WHERE proposal_id = ?1
                      AND round = excluded.current_round - 1 AND revision = ?8)
           AND NOT EXISTS(SELECT 1 FROM owner_proposal_verdicts WHERE proposal_id = ?1
                          AND round = excluded.current_round - 1 AND revision > ?8)",
        params![
            id,
            string(proposal, "project_id")?,
            string(proposal, "title")?,
            string(proposal, "area")?,
            proposal["asked_by"].to_string(),
            string(proposal, "created_at")?,
            number,
            proposal["expected_verdict_revision"].as_i64()
        ],
    )?;
    if inserted != 1 {
        return Err(StoreError::InvalidData("proposal round changed"));
    }
    connection.execute(
        "INSERT INTO owner_proposal_rounds VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            id,
            number,
            string(round, "submitted_at")?,
            string(round, "description")?,
            round["options"].to_string(),
            round["links"].to_string()
        ],
    )?;
    for (position, item) in round["media"].as_array().into_iter().flatten().enumerate() {
        connection.execute(
            "INSERT INTO owner_proposal_media VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                string(item, "id")?,
                id,
                number,
                position as i64,
                item.to_string()
            ],
        )?;
    }
    Ok(())
}

pub(in crate::store) fn insert_verdict(
    connection: &Connection,
    id: &str,
    round: u32,
    verdict: &Value,
    mail: Option<&NewMail>,
) -> Result<(), StoreError> {
    let count = connection.execute(
        "INSERT INTO owner_proposal_verdicts
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7
         WHERE EXISTS (SELECT 1 FROM owner_proposals WHERE id = ?1 AND current_round = ?2)
           AND ?3 = (SELECT coalesce(max(revision),0) + 1
                     FROM owner_proposal_verdicts WHERE proposal_id = ?1 AND round = ?2)",
        params![
            id,
            round,
            uint(verdict, "revision")?,
            string(verdict, "option_id")?,
            string(verdict, "words")?,
            string(verdict, "at")?,
            verdict["by"].to_string()
        ],
    )?;
    if count != 1 {
        return Err(StoreError::InvalidData("proposal verdict changed"));
    }
    if let Some(mail) = mail {
        super::tasks::insert_mail(connection, mail)?;
        let payload = json!({"proposal_id":id,"round":round,"revision":verdict["revision"],
                            "option_id":verdict["option_id"]});
        connection.execute(
            "INSERT INTO owner_proposal_verdict_mail (message_id, payload) VALUES (?1, ?2)",
            params![mail.id, payload.to_string()],
        )?;
    }
    Ok(())
}

pub(in crate::store) fn insert_decision(
    connection: &Connection,
    decision: &Value,
) -> Result<(), StoreError> {
    let data = json!({
        "topics": decision["topics"], "title": decision["title"], "words": decision["words"],
        "links": decision["links"], "recorded_by": decision["recorded_by"],
        "source_reference": decision["source_reference"],
    });
    connection.execute(
        "INSERT INTO owner_decisions VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            string(decision, "id")?,
            string(decision, "project_id")?,
            string(decision, "date")?,
            string(decision, "created_at")?,
            decision["replaces"].as_str(),
            decision["legacy_id"].as_str(),
            decision["withdrawn"].as_bool().unwrap_or(false),
            data.to_string()
        ],
    )?;
    Ok(())
}

pub(in crate::store) fn mark_import(
    connection: &Connection,
    project: &str,
    source: &str,
    at: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO owner_pages_imports VALUES (?1, ?2, ?3)",
        params![project, source, at],
    )?;
    Ok(())
}

fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, StoreError> {
    value[key]
        .as_str()
        .ok_or(StoreError::InvalidData("missing owner page text"))
}

fn uint(value: &Value, key: &str) -> Result<i64, StoreError> {
    value[key]
        .as_i64()
        .ok_or(StoreError::InvalidData("missing owner page integer"))
}

fn nested(row: &Row<'_>, position: usize) -> rusqlite::Result<Value> {
    let value: String = row.get(position)?;
    serde_json::from_str(&value).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(position, Type::Text, Box::new(err))
    })
}

fn decision_row(row: &Row<'_>) -> rusqlite::Result<Value> {
    let mut data = nested(row, 7)?;
    let withdrawn: bool = row.get(6)?;
    let next: Option<String> = row.get(8)?;
    data["id"] = json!(row.get::<_, String>(0)?);
    data["project_id"] = json!(row.get::<_, String>(1)?);
    data["date"] = json!(row.get::<_, String>(2)?);
    data["created_at"] = json!(row.get::<_, String>(3)?);
    data["replaces"] = json!(row.get::<_, Option<String>>(4)?);
    data["legacy_id"] = json!(row.get::<_, Option<String>>(5)?);
    data["withdrawn"] = json!(withdrawn);
    data["current"] = json!(next.is_none() && !withdrawn);
    data["replaced_by"] = json!(next);
    Ok(data)
}

impl Store {
    pub(crate) fn owner_proposal(
        &self,
        project: &str,
        id: &str,
    ) -> Result<Option<Value>, StoreError> {
        let proposal = self
            .connection
            .query_row(
                "SELECT title, area, asked_by, created_at, current_round FROM owner_proposals
             WHERE project_id = ?1 AND id = ?2",
                params![project, id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        nested(row, 2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, u32>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((title, area, asked_by, created_at, number)) = proposal else {
            return Ok(None);
        };
        let round = self
            .owner_round(id, number)?
            .ok_or(StoreError::InvalidData("missing current round"))?;
        let state = if round["verdict"].is_null() {
            "open"
        } else {
            "answered"
        };
        Ok(Some(
            json!({"id":id,"project_id":project,"title":title,"area":area,
                       "asked_by":asked_by,"created_at":created_at,"state":state,"current_round":round}),
        ))
    }

    pub(crate) fn owner_proposal_ids(
        &self,
        project: &str,
        filter: Option<&str>,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.connection.prepare(
            "WITH records AS (
               SELECT p.id, round.submitted_at, EXISTS(SELECT 1 FROM owner_proposal_verdicts v
                 WHERE v.proposal_id=p.id AND v.round=p.current_round) AS answered
               FROM owner_proposals p JOIN owner_proposal_rounds round
                 ON round.proposal_id=p.id AND round.number=p.current_round WHERE p.project_id=?1
             )
             SELECT r.id FROM records r LEFT JOIN records a ON a.id=?3
             WHERE (?2 IS NULL OR r.answered=?2)
               AND (?3 IS NULL OR r.answered > a.answered
                 OR (r.answered=a.answered AND (r.submitted_at,r.id)<(a.submitted_at,a.id)))
             ORDER BY r.answered, r.submitted_at DESC, r.id DESC LIMIT ?4",
        )?;
        Ok(stmt
            .query_map(
                params![
                    project,
                    filter.map(|f| f == "answered"),
                    after,
                    limit as i64
                ],
                |row| row.get(0),
            )?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// The letter that carries this answer to the agent that asked.
    pub(crate) fn owner_verdict_mail(
        &self,
        id: &str,
        round: u64,
        revision: u64,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT message_id FROM owner_proposal_verdict_mail
                 WHERE json_extract(payload, '$.proposal_id') = ?1
                   AND json_extract(payload, '$.round') = ?2
                   AND json_extract(payload, '$.revision') = ?3",
                params![id, round as i64, revision as i64],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn owner_round(&self, id: &str, number: u32) -> Result<Option<Value>, StoreError> {
        let round = self
            .connection
            .query_row(
                "SELECT submitted_at, description, options, links FROM owner_proposal_rounds
             WHERE proposal_id=?1 AND number=?2",
                params![id, number],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        nested(row, 2)?,
                        nested(row, 3)?,
                    ))
                },
            )
            .optional()?;
        let Some((at, description, options, links)) = round else {
            return Ok(None);
        };
        let mut stmt = self.connection.prepare(
            "SELECT metadata FROM owner_proposal_media WHERE proposal_id=?1 AND round=?2 ORDER BY position",
        )?;
        let media = stmt
            .query_map(params![id, number], |row| nested(row, 0))?
            .collect::<Result<Vec<_>, _>>()?;
        let verdict = self.owner_verdicts(id, number, None, 1)?.pop();
        Ok(Some(
            json!({"number":number,"submitted_at":at,"description":description,"options":options,
                       "links":links,"media":media,"verdict":verdict}),
        ))
    }

    pub(crate) fn owner_verdicts(
        &self,
        id: &str,
        round: u32,
        before: Option<u32>,
        limit: u32,
    ) -> Result<Vec<Value>, StoreError> {
        let mut stmt = self.connection.prepare(
            "SELECT revision, option_id, words, at, actor FROM owner_proposal_verdicts
             WHERE proposal_id=?1 AND round=?2 AND (?3 IS NULL OR revision<?3)
             ORDER BY revision DESC LIMIT ?4",
        )?;
        Ok(stmt.query_map(params![id,round,before,limit], |row| {
            Ok(json!({"revision":row.get::<_,u32>(0)?,"option_id":row.get::<_,String>(1)?,
                      "words":row.get::<_,String>(2)?,"at":row.get::<_,String>(3)?,"by":nested(row,4)?}))
        })?.collect::<Result<Vec<_>,_>>()?)
    }

    pub(crate) fn owner_decision(
        &self,
        project: &str,
        id: Option<&str>,
        legacy: Option<&str>,
    ) -> Result<Option<Value>, StoreError> {
        let sql = format!(
            "SELECT {DECISION_COLUMNS} FROM owner_decisions d WHERE project_id=?1
                           AND (id=?2 OR legacy_id=?3)"
        );
        Ok(self
            .connection
            .query_row(&sql, params![project, id, legacy], decision_row)
            .optional()?)
    }

    pub(crate) fn owner_decisions(
        &self,
        project: &str,
        topic: Option<&str>,
        withdrawn: bool,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Value>, StoreError> {
        let sql = format!(
            "SELECT {DECISION_COLUMNS} FROM owner_decisions d
          WHERE d.project_id=?1 AND d.withdrawn=?3
            AND NOT EXISTS(SELECT 1 FROM owner_decisions child WHERE child.replaces=d.id)
            AND (?2 IS NULL OR ?2 IN (SELECT value FROM json_each(d.data, '$.topics')))
            AND (?4 IS NULL OR (d.date,d.id) <
                (SELECT date,id FROM owner_decisions WHERE project_id=?1 AND id=?4))
          ORDER BY d.date DESC,d.id DESC LIMIT ?5"
        );
        let mut stmt = self.connection.prepare(&sql)?;
        Ok(stmt
            .query_map(
                params![project, topic, withdrawn, after, limit as i64],
                decision_row,
            )?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn owner_chain(
        &self,
        project: &str,
        id: &str,
        start: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Value>, StoreError> {
        let sql = format!(
            "WITH RECURSIVE
             forward(id) AS (SELECT ?2 UNION ALL
                SELECT d.id FROM owner_decisions d JOIN forward f ON d.replaces=f.id WHERE d.project_id=?1),
             chain(id,depth) AS (
                SELECT id, 0 FROM forward
                WHERE NOT EXISTS (SELECT 1 FROM owner_decisions WHERE replaces=forward.id)
                UNION ALL
                SELECT d.replaces, chain.depth + 1 FROM chain
                  JOIN owner_decisions d ON d.id=chain.id WHERE d.replaces IS NOT NULL
             )
             SELECT {DECISION_COLUMNS} FROM chain JOIN owner_decisions d ON d.id=chain.id
             WHERE ?3 IS NULL OR chain.depth < (SELECT depth FROM chain WHERE id=?3)
             ORDER BY chain.depth DESC LIMIT ?4");
        let mut stmt = self.connection.prepare(&sql)?;
        Ok(stmt
            .query_map(params![project, id, start, limit as i64], decision_row)?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn owner_imported(&self, project: &str, source: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM owner_pages_imports WHERE project_id=?1 AND source_kind=?2)",
            params![project,source], |row| row.get(0),
        )?)
    }
}
