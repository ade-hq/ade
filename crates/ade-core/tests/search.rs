//! `search.query` (docs/contracts/search.md) through the owner's local endpoint, over rows seeded
//! into the store before the core starts.

#[allow(dead_code)]
mod service_helpers;

use std::{
    io::Write,
    time::{Duration, Instant},
};

use ade_core::store::Store;
use ade_platform::{
    IpcStream,
    fake::{self, FakeConfig},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use tempfile::TempDir;

struct Seeded {
    core: Core,
    _temp: TempDir,
}

/// A core over a store that `seed` filled with projects, roles, tasks and mail.
fn seeded(seed: impl FnOnce(&Connection)) -> Seeded {
    let temp = tempfile::tempdir().unwrap();
    let (platform, machine) = fake::platform(FakeConfig::new(temp.path())).unwrap();
    let database = {
        let paths = platform.paths.as_ref();
        paths.ensure_private_dir(&paths.dirs().state).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        drop(Store::open(paths, &guard).unwrap());
        paths.dirs().state.join("ade.sqlite3")
    };
    let db = Connection::open(database).unwrap();
    seed(&db);
    drop(db);
    Seeded {
        core: Core::start(platform, machine.another_instance()),
        _temp: temp,
    }
}

impl Seeded {
    /// A connection that negotiated `features`.
    fn connect(&self, features: &[&str]) -> Box<dyn IpcStream> {
        let mut stream = self.core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(features);
        self.core.write(&mut *stream, &greeting);
        let welcome = self.core.read(&mut *stream);
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        self.core.wait_initialized(&mut *stream);
        stream
    }

    fn search(&self, stream: &mut dyn IpcStream, args: Value) -> Value {
        self.core.request(stream, 7, "search.query", args)
    }
}

fn project(db: &Connection, id: &str, name: &str, mode: &str) {
    db.execute(
        "INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir,
             common_dir_file_id, default_branch, state, added_at, updated_at, agent_mode)
         VALUES (?1, ?1, ?2, '/p/' || ?1, '/p/' || ?1, ?1 || ':1', '/p/' || ?1 || '/.git',
             ?1 || ':2', 'main', 'ok', 1, 2, ?3)",
        params![id, name, mode],
    )
    .unwrap();
}

fn role(db: &Connection, id: &str, project: &str, key: &str, title: &str) {
    db.execute(
        "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'codex', 'never_started', 1, 2)",
        params![id, project, key, title],
    )
    .unwrap();
}

fn task(db: &Connection, id: &str, project: &str, key: &str, title: &str, body: &str, at: i64) {
    db.execute(
        "INSERT INTO tasks (id, project_id, key, title, kind, body, words, state, last_step,
             created_by, created_at, opened_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'implementation', ?5, '[]', 'open', 'worker',
             '{\"kind\":\"core\"}', ?6, ?6, ?6)",
        params![id, project, key, title, body, at],
    )
    .unwrap();
}

fn mail(db: &Connection, id: &str, project: &str, from: Option<&str>, text: &str, at: i64) {
    db.execute(
        "INSERT INTO messages (id, project_id, origin_installation_id, from_actor, from_role_id,
             kind, text, sent_at, state)
         VALUES (?1, ?2, (SELECT id FROM installation WHERE singleton = 1), '{\"kind\":\"core\"}',
             ?3, 'note', ?4, ?5, 'acked')",
        params![id, project, from, text, at],
    )
    .unwrap();
}

fn ok(response: &Value) -> &Value {
    assert_eq!(response["ok"], true, "{response}");
    &response["result"]
}

/// (kind, id, matched) of each hit, in order.
fn hits(result: &Value) -> Vec<(String, String, String)> {
    result["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| {
            (
                hit["kind"].as_str().unwrap().to_owned(),
                hit["id"].as_str().unwrap().to_owned(),
                hit["matched"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn ids(result: &Value, kind: &str) -> Vec<String> {
    hits(result)
        .into_iter()
        .filter(|(found, _, _)| found == kind)
        .map(|(_, id, _)| id)
        .collect()
}

fn lotos(db: &Connection) {
    project(db, "lotos", "Лотос", "team");
    project(db, "granit", "Гранит", "single");
    role(db, "lead", "lotos", "lead", "Лид");
    role(db, "solo", "granit", "solo", "Ёжик");
    task(db, "t41", "lotos", "ЛОТ-41", "Перенести настройки", "", 10);
    task(db, "t7", "lotos", "LOT-7", "Ёлка на сцене", "", 20);
    task(
        db,
        "t8",
        "granit",
        "GRA-8",
        "Палитра команд",
        "Пункт про лотос",
        30,
    );
    mail(
        db,
        "m1",
        "lotos",
        Some("lead"),
        "Готово к ревью\nсм. ЛОТ-41",
        40,
    );
    db.execute("UPDATE messages SET task_id = 't41' WHERE id = 'm1'", [])
        .unwrap();
    mail(db, "m2", "granit", None, "Лотос в одиночном проекте", 50);
}

#[test]
fn folds_case_yo_and_compatibility_forms_in_every_kind() {
    let core = seeded(lotos);
    let mut stream = core.connect(&["agents", "tasks"]);

    let found = core.search(&mut *stream, json!({"text": "ЛОТОС"}));
    let result = ok(&found);
    assert_eq!(ids(result, "project"), ["lotos"]);
    // The body of a task in a single-agent project is searched; its mail is not (mail.list).
    assert_eq!(ids(result, "task"), ["t8"]);
    assert!(ids(result, "mail").is_empty(), "{result}");
    assert_eq!(result["skipped"], json!([]));

    let found = core.search(&mut *stream, json!({"text": "елка"}));
    assert_eq!(ids(ok(&found), "task"), ["t7"]);
    let found = core.search(&mut *stream, json!({"text": "ЁЖИК"}));
    assert_eq!(ids(ok(&found), "role"), ["solo"]);
    // Full-width Latin is NFKC-folded to ASCII.
    let found = core.search(&mut *stream, json!({"text": "ｌｏｔ－７"}));
    assert_eq!(
        hits(ok(&found)),
        [("task".into(), "t7".into(), "key".into())]
    );

    let found = core.search(&mut *stream, json!({"text": "лот-41"}));
    let result = ok(&found);
    assert_eq!(
        hits(result),
        [
            ("task".into(), "t41".into(), "key".into()),
            ("mail".into(), "m1".into(), "body".into()),
        ]
    );
    let message = &result["hits"][1];
    assert_eq!(message["title"], "Готово к ревью");
    assert_eq!(message["detail"], "Лид");
    assert_eq!(message["state"], "note");
    assert_eq!(message["role_id"], "lead");
    assert_eq!(message["task_id"], "t41");
    assert_eq!(message["task_key"], "ЛОТ-41");
}

#[test]
fn ranks_key_title_prefix_title_then_body_with_open_tasks_first() {
    let core = seeded(|db| {
        project(db, "lotos", "Лотос", "team");
        task(db, "body", "lotos", "LOT-1", "Сборка", "про настройки", 90);
        task(
            db,
            "inside",
            "lotos",
            "LOT-2",
            "Перенести настройки",
            "",
            80,
        );
        task(db, "closed", "lotos", "LOT-3", "Настройки темы", "", 70);
        task(db, "open", "lotos", "LOT-4", "Настройки палитры", "", 10);
        task(db, "archived", "lotos", "LOT-5", "Настройки шрифта", "", 60);
        db.execute_batch(
            "UPDATE tasks SET state = 'closed', closed_at = 71 WHERE id = 'closed';
             UPDATE tasks SET board = json_set(board, '$.archived_at', '2026-12-17T00:00:00.000Z')
             WHERE id = 'archived';",
        )
        .unwrap();
    });
    let mut stream = core.connect(&["agents", "tasks"]);
    let found = core.search(
        &mut *stream,
        json!({"text": "настройки", "kinds": ["task"]}),
    );
    let result = ok(&found);
    assert_eq!(
        ids(result, "task"),
        ["open", "closed", "archived", "inside", "body"]
    );
    let states: Vec<_> = result["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| hit["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["open", "closed", "archived", "open", "open"]);

    // Tasks are read newest first and the read stops at the limit: the two newest matches,
    // ranked between themselves. A task whose key is the query is found however old it is.
    let found = core.search(
        &mut *stream,
        json!({"text": "настройки", "kinds": ["task"], "limit": 2}),
    );
    let result = ok(&found);
    assert_eq!(ids(result, "task"), ["inside", "body"]);
    assert_eq!(result["truncated"], json!(["task"]));
    let found = core.search(
        &mut *stream,
        json!({"text": "lot-4", "kinds": ["task"], "limit": 1}),
    );
    let result = ok(&found);
    assert_eq!(ids(result, "task"), ["open"]);
    assert_eq!(result["hits"][0]["matched"], "key");
    // The key's task fills the limit, so nothing else is read and more may match.
    assert_eq!(result["truncated"], json!(["task"]));
}

#[test]
fn reports_kinds_the_connection_cannot_read_and_unknown_projects() {
    let core = seeded(lotos);
    let mut stream = core.connect(&[]);
    let found = core.search(&mut *stream, json!({"text": "лотос"}));
    let result = ok(&found);
    assert_eq!(ids(result, "project"), ["lotos"]);
    assert_eq!(hits(result).len(), 1, "{result}");
    assert_eq!(
        result["skipped"],
        json!([
            {"kind": "role", "reason": "feature"},
            {"kind": "task", "reason": "feature"},
            {"kind": "mail", "reason": "feature"}
        ])
    );

    let mut stream = core.connect(&["agents", "tasks"]);
    let found = core.search(
        &mut *stream,
        json!({"text": "лотос", "project_id": "granit"}),
    );
    let result = ok(&found);
    assert_eq!(ids(result, "task"), ["t8"]);
    assert!(ids(result, "project").is_empty(), "{result}");

    let missing = core.search(
        &mut *stream,
        json!({"text": "лотос", "project_id": "nowhere"}),
    );
    assert_eq!(missing["error"]["code"], "not_found", "{missing}");
    let blank = core.search(&mut *stream, json!({"text": "   "}));
    assert_eq!(blank["error"]["code"], "invalid_argument", "{blank}");
}

/// A palette query reads its own snapshot of the store: a message goes out while a search is
/// held open (the loopback build holds this query for three seconds).
#[cfg(feature = "test-loopback")]
#[test]
fn a_message_is_sent_while_a_search_runs() {
    const PROJECT: &str = "0190a000-0000-7000-8000-000000000001";
    const ROLE: &str = "0190a000-0000-7000-8000-000000000002";
    let core = seeded(|db| {
        project(db, PROJECT, "Лотос", "team");
        role(db, ROLE, PROJECT, "lead", "Лид");
    });
    let mut searching = core.connect(&["agents", "tasks"]);
    let mut sending = core.connect(&["agents", "tasks"]);
    let started = Instant::now();
    core.core.write(
        &mut *searching,
        &json!({"t": "req", "id": 9, "op": "search.query",
                "args": {"text": "ade-test:slow-search"}}),
    );
    // Time for the search to take its snapshot. A send that came first would pass anyway, so a
    // slow runner can only weaken this check, never fail it.
    std::thread::sleep(Duration::from_millis(300));
    core.core.write(
        &mut *sending,
        &json!({"t": "req", "id": 10, "op": "mail.send", "op_id": uuid::Uuid::now_v7(),
                "args": {"project_id": PROJECT, "to": {"kind": "role", "role_id": ROLE},
                         "text": "Пока идёт поиск"}}),
    );
    let sent = core
        .core
        .read_with_timeout(&mut *sending, Duration::from_secs(10));
    let sent_after = started.elapsed();
    assert_eq!(sent["ok"], true, "{sent}");
    let found = core
        .core
        .read_with_timeout(&mut *searching, Duration::from_secs(30));
    let found_after = started.elapsed();
    assert_eq!(found["ok"], true, "{found}");
    assert!(
        found_after >= Duration::from_secs(3) && sent_after < Duration::from_secs(2),
        "sent after {sent_after:?}, found after {found_after:?}"
    );
}

/// The contract's large store: 50 projects, 20 000 tasks and 100 000 messages. The times go to
/// the CI log on stderr, past the test harness's capture; the bound only catches a regression
/// by an order of magnitude.
#[test]
fn cost_on_a_large_store() {
    let core = seeded(|db| {
        db.execute_batch("BEGIN").unwrap();
        for project_index in 0..50 {
            let id = format!("p{project_index}");
            project(db, &id, &format!("Проект {project_index}"), "team");
            role(db, &format!("r{project_index}"), &id, "lead", "Лид");
        }
        for index in 0..20_000_i64 {
            let project = format!("p{}", index % 50);
            task(
                db,
                &format!("t{index}"),
                &project,
                &format!("P{}-{index}", index % 50),
                &format!("Задача номер {index}: перенести настройки"),
                &format!("Описание задачи {index}. Проверить сборку, тесты и снимки экрана."),
                index,
            );
        }
        for index in 0..100_000_i64 {
            mail(
                db,
                &format!("m{index}"),
                &format!("p{}", index % 50),
                Some(&format!("r{}", index % 50)),
                &format!(
                    "Сообщение {index}\nГотово к ревью, ветка task-{index}, проверки зелёные."
                ),
                index,
            );
        }
        db.execute_batch("COMMIT").unwrap();
    });
    let mut stream = core.connect(&["agents", "tasks"]);
    let mut report = String::from("search.query on 50 projects, 20000 tasks, 100000 messages:");
    for text in [
        "P7-1407",
        "задача номер 19999",
        "ветка task-99999",
        "а",
        "нет такого",
    ] {
        let started = Instant::now();
        core.core.write(
            &mut *stream,
            &json!({"t": "req", "id": 8, "op": "search.query", "args": {"text": text}}),
        );
        let response = core
            .core
            .read_with_timeout(&mut *stream, Duration::from_secs(120));
        let took = started.elapsed();
        assert_eq!(response["ok"], true, "{response}");
        report.push_str(&format!(" «{text}» {} ms;", took.as_millis()));
        assert!(took < Duration::from_secs(30), "{report}");
    }
    let _ = writeln!(std::io::stderr(), "{report}");
}

#[test]
fn searches_saved_and_shown_role_titles_and_shows_the_mail_sender() {
    let core = seeded(|db| {
        project(db, "lotos", "Лотос", "team");
        role(db, "old-lead", "lotos", "captain", "Лид");
        db.execute(
            "UPDATE roles SET legacy_title = 'Lead 2' WHERE id = 'old-lead'",
            [],
        )
        .unwrap();
        mail(db, "note", "lotos", Some("old-lead"), "Review tomorrow", 1);
    });
    let mut stream = core.connect(&["agents", "tasks"]);
    for query in ["Lead 2", "лид", "captain"] {
        let response = core.search(&mut *stream, json!({"text": query, "kinds": ["role"]}));
        let result = ok(&response);
        assert_eq!(ids(result, "role"), ["old-lead"], "{query}: {result}");
        assert_eq!(result["hits"][0]["title"], "Lead 2", "{query}: {result}");
    }
    let response = core.search(&mut *stream, json!({"text": "tomorrow", "kinds": ["mail"]}));
    let result = ok(&response);
    assert_eq!(ids(result, "mail"), ["note"]);
    assert_eq!(result["hits"][0]["detail"], "Lead 2");
}
