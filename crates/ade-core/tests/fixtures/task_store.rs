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
