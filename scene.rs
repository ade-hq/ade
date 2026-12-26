fn the_last_try_told_its_session(core: &Core, terminal: &Value) {
    let terminal = terminal["id"].as_str().unwrap();
    let said = "SELECT
                  (SELECT launch ->> '$.adapter.confirmation.Confirmed.transcript_path'
                   FROM generations WHERE terminal_id = ?1 ORDER BY n LIMIT 1),
                  (SELECT launch ->> '$.adapter.home'
                   FROM generations WHERE terminal_id = ?1 ORDER BY n DESC LIMIT 1)";
    let (told, home): (String, String) = core
        .db()
        .query_row(said, [terminal], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    // The move carried the talk into the folder of the account that it went to, under the same
    // name. A report from there names that file, and no file outside that folder counts.
    let name = PathBuf::from(told).file_name().unwrap().to_owned();
    let here = PathBuf::from(home)
        .join("projects")
        .join("team-fixture")
        .join(name);
    assert!(here.is_file(), "{here:?}");
    let taken = "UPDATE generations SET launch = json_set(generations.launch,
                   '$.adapter.binding.session', told.launch -> '$.adapter.binding.session',
                   '$.adapter.confirmation', told.launch -> '$.adapter.confirmation',
                   '$.adapter.confirmation.Confirmed.transcript_path', ?2)
                 FROM (SELECT launch FROM generations WHERE terminal_id = ?1
                       ORDER BY n LIMIT 1) AS told
                 WHERE generations.terminal_id = ?1
                   AND generations.n =
                     (SELECT max(n) FROM generations WHERE terminal_id = ?1)";
    let here = here.to_str().unwrap();
    let changed = under_lock(core, || core.db().execute(taken, [terminal, here]));
    // Judged without the lock: a panic under it takes the whole run of cases with it.
    assert_eq!(changed.unwrap(), 1);
}
