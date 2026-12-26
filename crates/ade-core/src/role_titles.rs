use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use rusqlite::{Connection, params};

static TITLES: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../ui/src/team/role-titles.json"))
        .expect("built-in role titles")
});

pub(crate) fn alias(title: &str) -> Option<&'static str> {
    TITLES.get(title).map(String::as_str)
}

/// Give each existing default a stable English label in the v40 transaction.
pub(crate) fn assign_legacy_titles(connection: &Connection) -> rusqlite::Result<()> {
    let mut list = connection.prepare(
        "SELECT id, project_id, title, removed_at IS NOT NULL AS removed
         FROM roles ORDER BY removed, project_id, created_at, id",
    )?;
    let roles = list
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // A removed role can take a historical label after the live titles are fixed.
    let (live, removed) = roles.split_at(roles.partition_point(|row| !row.3));
    let mut used = HashMap::<&str, HashSet<String>>::new();
    let mut update = connection.prepare("UPDATE roles SET legacy_title = ?2 WHERE id = ?1")?;
    for group in [live, removed] {
        for (_, project, title, _) in group {
            used.entry(project)
                .or_default()
                .insert(title.trim().to_ascii_lowercase());
        }
        for (id, project, title, _) in group {
            if let Some(default) = alias(title) {
                let label = reserve(
                    used.get_mut(project.as_str()).expect("project titles"),
                    default,
                );
                update.execute(params![id, label])?;
            }
        }
    }
    Ok(())
}

fn reserve(used: &mut HashSet<String>, default: &str) -> String {
    if used.insert(default.to_ascii_lowercase()) {
        return default.to_owned();
    }
    let (base, next) = default
        .rsplit_once(' ')
        .and_then(|(base, number)| number.parse::<u64>().ok().map(|number| (base, number + 1)))
        .unwrap_or((default, 2));
    for number in next.. {
        let label = format!("{base} {number}");
        if used.insert(label.to_ascii_lowercase()) {
            return label;
        }
    }
    unreachable!("available role title")
}
