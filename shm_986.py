"""RED=lock holds SQLite's write lock through the search; old_read reads the locked file whole as
before; leak_shm writes the value behind the lock bytes. Each of the last two holds the lock too."""
p='crates/ade-core/src/ipc/control/tests/account_plan/payer_files.rs'
s=open(p,encoding='utf-8',newline='').read()
def edit(old,new):
    global s
    assert s.count(old)==1,(old,s.count(old)); s=s.replace(old,new)
edit("""    let (mut folders, mut stored) = (vec![root], false);
""","""    let red = std::env::var("RED").unwrap_or_default();
    let lock = core.db();
    if ["lock", "old_read", "leak_shm"].contains(&red.as_str()) {
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        println!("THE LOCK IS HELD");
    }
    if red == "leak_shm" {
        use std::io::Write as _;
        let shm = core.service().platform.paths.dirs().state.join("ade.sqlite3-shm");
        let mut shm = fs::OpenOptions::new().append(true).open(shm).unwrap();
        assert!(shm.metadata().unwrap().len() >= 128);
        shm.write_all(value.as_bytes()).unwrap();
    }
    let (mut folders, mut stored) = (vec![root], false);
""")
edit("""    if !path.to_string_lossy().ends_with("-shm") {
""","""    if !path.to_string_lossy().ends_with("-shm") || std::env::var("RED").is_ok_and(|red| red == "old_read") {
""")
open(p,'w',encoding='utf-8',newline='').write(s)
