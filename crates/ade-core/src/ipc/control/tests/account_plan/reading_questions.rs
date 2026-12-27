use super::*;
use crate::wire::accounts::parse_limit_timestamp;

pub(super) fn check_saved_question(core: &Core, account: &Account, before: i64, cut: i64) {
    let (asked, sample, saved, source): (Option<i64>, String, i64, String) = core
        .db()
        .query_row(
            "SELECT json_extract(reading, '$.asked_at'), json_extract(reading, '$.read_at'),
                    read_at, json_extract(reading, '$.source')
             FROM account_readings WHERE account_id = ?1",
            [&account.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    println!(
        "ADE996 {source} request_started={before} asked_at={asked:?} cut={cut} read_at={sample} saved={saved}"
    );
    assert!(parse_limit_timestamp(&sample).unwrap() >= cut);
    assert!(saved >= cut);
    assert!(
        asked.is_some_and(|at| (before..cut).contains(&at)),
        "the stored request must predate the stop"
    );
}
