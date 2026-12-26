# Ten real minutes of one waiting agent, by the client's own count. Applies to main, to 911's old head and to the mend.
B = "crates/ade-core/src/ipc/control/tests"
p = B + ".rs"
s = open(p).read()
old = '''                    let status = json!({"authMethod": "claude.ai", "configDirectory": home});
'''
if old in s:
    # main: its client neither counts nor keeps silent.
    assert s.count(old) == 1
    s = s.replace(old, '''                    let folder: PathBuf = home.clone().unwrap();
                    let method = fs::read_to_string(folder.join("auth-method")).ok();
                    if method.is_some() {
                        let mut asked = fs::read(folder.join("asked")).unwrap_or_default();
                        asked.push(b'.');
                        fs::write(folder.join("asked"), asked).unwrap();
                    }
                    let method = method.unwrap_or_else(|| "claude.ai".into());
                    if method == "silent" {
                        return;
                    }
                    let status = json!({"authMethod": method, "configDirectory": home});
''')
    open(p, "w").write(s)
else:
    assert 'join("asked")' in s
p = B + "/account_plan/standing/goes_on.rs"
s = open(p).read()
s += '''
/// The number for the PM: how often one waiting agent makes adehq ask who is signed in. Real
/// intervals, the client's own count.
async fn ten_minutes(what: &str, method: &str, full: bool) {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(&core, &pair.project, &[(&pair.first, None), (&pair.second, None)], &[], false);
    let on = (pair.project.as_str(), &pair.first);
    let role = idle_role(&core, &mut owner, on, "one", &["reboot"]).await;
    if full {
        pair.first.reading(&core, 100, now() + 120 * MINUTE);
    }
    let home = pair.first.home.clone();
    fs::write(home.join("auth-method"), method).unwrap();
    let _owner = restarts_after(&mut core, |_| fs::write(home.join("asked"), "").unwrap()).await;
    let begun = std::time::Instant::now();
    let (mut asked, mut started) = (0, 0);
    while begun.elapsed() < Duration::from_secs(600) {
        started += core.launches.try_iter().count();
        let all = fs::read(home.join("asked")).unwrap().len();
        if all != asked {
            asked = all;
            println!("ran: {what}: question {asked} after {} s", begun.elapsed().as_secs());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let waits = recovery::<String>(&core, &role, "wait_reason");
    println!("ran: {what}: ten minutes, {asked} questions, {started} started, waits for {waits:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ten_minutes_of_a_silent_client() {
    ten_minutes("a client that does not answer", "silent", false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ten_minutes_at_the_limit() {
    ten_minutes("an agent at its limit, the client names the plan", "claude.ai", true).await;
}
'''
open(p, "w").write(s)
