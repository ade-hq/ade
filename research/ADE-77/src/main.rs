use std::{
    error::Error,
    fs,
    hint::black_box,
    io::Write,
    ops::Bound,
    path::{Path, PathBuf},
    time::Instant,
};

use heed::types::Bytes;
use redb::{ReadableDatabase, ReadableTable, TableDefinition};
use rusqlite::{Connection, params};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const TABLE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("records");
const KEYS: u32 = 512;
const WIDTH: u32 = 12;
const ENGINES: [&str; 9] = [
    "sqlite-full",
    "sqlite-full-prepared",
    "sqlite-full-tuned",
    "sqlite-normal-tuned",
    "redb",
    "fjall",
    "sled",
    "heed",
    "files",
];

enum Store<'env> {
    Sqlite(Connection, bool),
    Redb(redb::Database),
    Fjall(fjall::Database, fjall::Keyspace),
    Sled(sled::Db),
    Heed(&'env heed::Env, heed::Database<'env, Bytes, Bytes>),
    Files(PathBuf, fs::File),
}

impl<'env> Store<'env> {
    fn open(engine: &str, path: &Path, env: Option<&'env heed::Env>) -> Result<Self> {
        Ok(match engine {
            name if name.starts_with("sqlite-") => {
                let db = Connection::open(path.join("store.sqlite3"))?;
                db.busy_timeout(std::time::Duration::ZERO)?;
                db.pragma_update(None, "journal_mode", "WAL")?;
                db.pragma_update(None, "foreign_keys", true)?;
                let sync = if name == "sqlite-normal-tuned" {
                    "NORMAL"
                } else {
                    "FULL"
                };
                db.pragma_update(None, "synchronous", sync)?;
                if name.ends_with("-tuned") {
                    db.pragma_update(None, "cache_size", -8192)?;
                    db.pragma_update(None, "mmap_size", 64 * 1024 * 1024)?;
                }
                db.execute_batch(
                    "CREATE TABLE records (id INTEGER PRIMARY KEY, value BLOB NOT NULL)",
                )?;
                Self::Sqlite(db, name != "sqlite-full")
            }
            "redb" => Self::Redb(redb::Database::create(path.join("store.redb"))?),
            "fjall" => {
                let db = fjall::Database::builder(path).open()?;
                let table = db.keyspace("records", fjall::KeyspaceCreateOptions::default)?;
                Self::Fjall(db, table)
            }
            "sled" => Self::Sled(sled::Config::new().path(path).flush_every_ms(None).open()?),
            "heed" => {
                let env = env.ok_or("missing LMDB environment")?;
                let txn = env.write_txn()?;
                let table = env.create_databases_and_commit(txn, |builder, txn| {
                    builder
                        .create_database(txn, None)
                        .map(heed::CommitOrAbort::<_, ()>::Commit)
                })?;
                Self::Heed(env, table.unwrap_commit())
            }
            "files" => Self::Files(path.to_owned(), fs::File::open(path)?),
            _ => return Err(format!("unknown engine {engine}").into()),
        })
    }

    fn write(&mut self, start: u32, count: u32, bytes: &[u8]) -> Result<()> {
        let keys = start..start + count;
        match self {
            Self::Sqlite(db, cache) => {
                let txn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                const SQL: &str = "INSERT OR REPLACE INTO records VALUES (?1, ?2)";
                if *cache {
                    let mut stmt = txn.prepare_cached(SQL)?;
                    for key in keys {
                        stmt.execute(params![key, bytes])?;
                    }
                } else {
                    for key in keys {
                        txn.execute(SQL, params![key, bytes])?;
                    }
                }
                txn.commit()?;
            }
            Self::Redb(db) => {
                let txn = db.begin_write()?;
                {
                    let mut table = txn.open_table(TABLE)?;
                    for key in keys {
                        table.insert(key.to_be_bytes().as_slice(), bytes)?;
                    }
                }
                txn.commit()?;
            }
            Self::Fjall(db, table) => {
                let mut batch = db.batch().durability(Some(fjall::PersistMode::SyncAll));
                for key in keys {
                    batch.insert(table, key.to_be_bytes(), bytes);
                }
                batch.commit()?;
            }
            Self::Sled(db) => {
                let mut batch = sled::Batch::default();
                for key in keys {
                    batch.insert(&key.to_be_bytes(), bytes);
                }
                db.apply_batch(batch)?;
                db.flush()?;
            }
            Self::Heed(env, table) => {
                let mut txn = env.write_txn()?;
                for key in keys {
                    table.put(&mut txn, &key.to_be_bytes(), bytes)?;
                }
                txn.commit()?;
            }
            Self::Files(path, dir) => {
                for key in keys {
                    let tmp = path.join("replace");
                    let mut file = fs::File::create(&tmp)?;
                    file.write_all(bytes)?;
                    file.sync_all()?;
                    fs::rename(tmp, path.join(format!("{key:08}")))?;
                }
                dir.sync_all()?;
            }
        }
        Ok(())
    }

    fn read(&self, start: u32, count: u32) -> Result<usize> {
        let end = start + count;
        let from = start.to_be_bytes();
        let to = end.to_be_bytes();
        let mut bytes = 0;
        let mut rows = 0;
        let mut consume = |value: &[u8]| {
            black_box(value.first());
            bytes += value.len();
            rows += 1;
        };
        match self {
            Self::Sqlite(db, cache) => {
                let (sql, args) = if count == 1 {
                    ("SELECT value FROM records WHERE id = ?1", vec![start])
                } else {
                    (
                        "SELECT value FROM records WHERE id >= ?1 AND id < ?2 ORDER BY id",
                        vec![start, end],
                    )
                };
                let mut collect = |statement: &mut rusqlite::Statement<'_>| -> Result<()> {
                    let mut result = statement.query(rusqlite::params_from_iter(args.iter()))?;
                    while let Some(row) = result.next()? {
                        consume(row.get_ref(0)?.as_blob()?);
                    }
                    Ok(())
                };
                if *cache {
                    let mut stmt = db.prepare_cached(sql)?;
                    collect(&mut stmt)?;
                } else {
                    collect(&mut db.prepare(sql)?)?;
                }
            }
            Self::Redb(db) => {
                let txn = db.begin_read()?;
                let table = txn.open_table(TABLE)?;
                if count == 1 {
                    consume(
                        table
                            .get(from.as_slice())?
                            .ok_or("missing redb key")?
                            .value(),
                    );
                } else {
                    for row in table.range(from.as_slice()..to.as_slice())? {
                        consume(row?.1.value());
                    }
                }
            }
            Self::Fjall(_, table) => {
                if count == 1 {
                    consume(&table.get(from)?.ok_or("missing fjall key")?);
                } else {
                    for row in table.range(from..to) {
                        consume(&row.value()?);
                    }
                }
            }
            Self::Sled(db) => {
                if count == 1 {
                    consume(&db.get(from)?.ok_or("missing sled key")?);
                } else {
                    for row in db.range(from..to) {
                        consume(&row?.1);
                    }
                }
            }
            Self::Heed(env, table) => {
                let txn = env.read_txn()?;
                if count == 1 {
                    consume(table.get(&txn, &from)?.ok_or("missing LMDB key")?);
                } else {
                    for row in table.range(
                        &txn,
                        &(
                            Bound::Included(from.as_slice()),
                            Bound::Excluded(to.as_slice()),
                        ),
                    )? {
                        consume(row?.1);
                    }
                }
            }
            Self::Files(path, _) => {
                for key in start..end {
                    consume(&fs::read(path.join(format!("{key:08}")))?);
                }
            }
        }
        if rows != count {
            return Err(format!("got {rows} rows, expected {count}").into());
        }
        Ok(bytes)
    }
}

// Allocations and synthetic payload generation stay outside the timed operations.
fn run(path: &Path, payload_size: usize, reads: u32, writes: u32) -> Result<()> {
    let initial = vec![14; payload_size];
    let payloads: Vec<_> = (0..32).map(|byte| vec![byte; payload_size]).collect();
    println!("engine\ttrial\tstep\top\tstart\trows\tpayload_bytes\tns");
    for trial in 0..3 {
        for offset in 0..ENGINES.len() {
            let engine = ENGINES[(offset + trial * 3) % ENGINES.len()];
            let directory = path.join(format!("{trial}-{engine}"));
            fs::create_dir(&directory)?;
            let env = if engine == "heed" {
                // This directory is exclusively owned by this process for the whole run.
                Some(unsafe {
                    heed::EnvOpenOptions::new()
                        .map_size(64 << 20)
                        .open(&directory)?
                })
            } else {
                None
            };
            let mut store = Store::open(engine, &directory, env.as_ref())?;
            store.write(0, KEYS, &initial)?;
            for key in (0..KEYS).step_by(WIDTH as usize).take(40) {
                black_box(store.read(key, WIDTH)?);
            }
            let steps = reads + writes;
            for step in 0..steps {
                let key = step.wrapping_mul(2654435761) % (KEYS - WIDTH);
                let write_index = (step + 1) * writes / steps;
                let start = Instant::now();
                let (op, rows, bytes) = if write_index != step * writes / steps {
                    let rows = if write_index.is_multiple_of(4) { 4 } else { 1 };
                    let payload = &payloads[step as usize % payloads.len()];
                    store.write(key, rows, payload)?;
                    ("commit", rows, rows as usize * payload_size)
                } else {
                    let rows = if step % 3 == 0 { WIDTH } else { 1 };
                    let bytes = store.read(key, rows)?;
                    (if rows == 1 { "get" } else { "scan" }, rows, bytes)
                };
                let elapsed = start.elapsed().as_nanos();
                if bytes != rows as usize * payload_size {
                    return Err("unexpected payload size".into());
                }
                println!("{engine}\t{trial}\t{step}\t{op}\t{key}\t{rows}\t{bytes}\t{elapsed}");
            }
        }
    }
    Ok(())
}

fn profile_copy(path: &Path) -> Result<()> {
    use rusqlite::{OpenFlags, types::ValueRef};
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let project: String = db.query_row(
        "SELECT id FROM projects WHERE removed_at IS NULL ORDER BY added_at, id LIMIT 1",
        [],
        |row| row.get(0),
    )?;
    let queries = [
        (
            "project-point",
            "SELECT * FROM projects WHERE id = ?1",
            Some(project.as_str()),
        ),
        (
            "projects-list",
            "SELECT * FROM projects WHERE ?1 OR removed_at IS NULL ORDER BY added_at, id",
            None,
        ),
        (
            "worktrees-list",
            "SELECT * FROM worktrees WHERE project_id = ?1 ORDER BY location <> 'main', path, id",
            Some(project.as_str()),
        ),
        (
            "terminal-list",
            "SELECT * FROM terminals WHERE (?1 IS NULL OR project_id = ?1) AND (?2 OR state <> 'closed') ORDER BY position, id",
            Some(project.as_str()),
        ),
        (
            "generation-list",
            "SELECT * FROM generations WHERE ?1 IS NULL OR terminal_id = ?1 ORDER BY terminal_id, n",
            None,
        ),
    ];
    println!("query\titeration\trows\tlogical_bytes\tns");
    for iteration in 0..50 {
        for (name, sql, key) in queries {
            let started = Instant::now();
            let (count, bytes) = {
                let mut statement = db.prepare(sql)?;
                let columns = statement.column_count();
                let mut rows = match name {
                    "projects-list" => statement.query([false])?,
                    "terminal-list" => statement.query(params![key, false])?,
                    _ => statement.query([key])?,
                };
                let mut count = 0;
                let mut bytes = 0;
                while let Some(row) = rows.next()? {
                    count += 1;
                    for column in 0..columns {
                        bytes += match black_box(row.get_ref(column)?) {
                            ValueRef::Null => 0,
                            ValueRef::Integer(_) | ValueRef::Real(_) => 8,
                            ValueRef::Text(data) | ValueRef::Blob(data) => data.len(),
                        };
                    }
                }
                (count, bytes)
            };
            println!(
                "{name}\t{iteration}\t{count}\t{bytes}\t{}",
                started.elapsed().as_nanos()
            );
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [mode, path] = args.as_slice()
        && mode == "--sqlite-copy"
    {
        return profile_copy(Path::new(path));
    }
    let [path, payload, reads, writes] = args.as_slice() else {
        return Err("usage: ade-77-storage-research NEW_DIR PAYLOAD_BYTES READS WRITES".into());
    };
    let path = Path::new(path);
    fs::create_dir(path)?;
    let (reads, writes): (u32, u32) = (reads.parse()?, writes.parse()?);
    if reads < 3 || writes == 0 || reads + writes > 10_000 {
        return Err("use at least three reads and one write, up to 10000 operations".into());
    }
    run(path, payload.parse()?, reads, writes)
}
