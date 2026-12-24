use rusqlite::Connection;

pub fn legacy_schema(connection: &Connection, version: usize) {
    let schemas = [
        include_str!("../../src/store/schema.sql"),
        include_str!("../../src/store/schema-v2.sql"),
        include_str!("../../src/store/schema-v3.sql"),
        include_str!("../../src/store/schema-v4.sql"),
        include_str!("../../src/store/schema-v5.sql"),
        include_str!("../../src/store/schema-v6.sql"),
        include_str!("../../src/store/schema-v7.sql"),
        include_str!("../../src/store/schema-v8.sql"),
        include_str!("../../src/store/schema-v9.sql"),
        include_str!("../../src/store/schema-v10.sql"),
        include_str!("../../src/store/schema-v11.sql"),
        include_str!("../../src/store/schema-v12.sql"),
        include_str!("../../src/store/schema-v13.sql"),
        include_str!("../../src/store/schema-v14.sql"),
        include_str!("../../src/store/schema-v15.sql"),
        include_str!("../../src/store/schema-v16.sql"),
    ];
    // One transaction, as the product makes a new store: outside one every statement waits for the
    // disk, and on Windows that is a sixth of a second each time.
    let transaction = connection.unchecked_transaction().unwrap();
    for schema in &schemas[..version] {
        transaction.execute_batch(schema).unwrap();
    }
    transaction
        .execute_batch(
            "PRAGMA application_id = 1094993201;
         INSERT INTO installation VALUES (1, '01a254bc-f780-7000-8000-5eed00000000');",
        )
        .unwrap();
    transaction
        .pragma_update(None, "user_version", version as u32)
        .unwrap();
    transaction.commit().unwrap();
}

/// Probe only: as it was, one committed statement at a time.
#[allow(dead_code)]
pub fn legacy_schema_apart(connection: &Connection, version: usize) {
    let schemas = [
        include_str!("../../src/store/schema.sql"),
        include_str!("../../src/store/schema-v2.sql"),
        include_str!("../../src/store/schema-v3.sql"),
        include_str!("../../src/store/schema-v4.sql"),
        include_str!("../../src/store/schema-v5.sql"),
        include_str!("../../src/store/schema-v6.sql"),
        include_str!("../../src/store/schema-v7.sql"),
        include_str!("../../src/store/schema-v8.sql"),
        include_str!("../../src/store/schema-v9.sql"),
        include_str!("../../src/store/schema-v10.sql"),
        include_str!("../../src/store/schema-v11.sql"),
        include_str!("../../src/store/schema-v12.sql"),
        include_str!("../../src/store/schema-v13.sql"),
        include_str!("../../src/store/schema-v14.sql"),
        include_str!("../../src/store/schema-v15.sql"),
        include_str!("../../src/store/schema-v16.sql"),
    ];
    for schema in &schemas[..version] {
        connection.execute_batch(schema).unwrap();
    }
    connection
        .execute_batch(
            "PRAGMA application_id = 1094993201;
         INSERT INTO installation VALUES (1, '01a254bc-f780-7000-8000-5eed00000000');",
        )
        .unwrap();
    connection
        .pragma_update(None, "user_version", version as u32)
        .unwrap();
}
