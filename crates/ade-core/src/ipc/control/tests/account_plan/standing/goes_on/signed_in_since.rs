//! The answer that serves every agent of an account does so only while the sign-in in its folder is
//! the one that it was given for (docs/contracts/accounts.md 1.5, rules 8 and 9).
use super::*;

/// What happens to the account, outside adehq, within the minute after the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Since {
    Nothing,
    /// The client writes a new sign-in of the same plan.
    Renewed,
    /// The person signs in with a key.
    Key,
}

/// Events: two agents of one account crash, one after the other, and the client is asked for the
/// first. A key that the person signs in with in between starts nobody, and the row of the second
/// says why. Where nothing has changed nobody asks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_serves_the_next_agent_only_while_the_same_sign_in_is_there() {
    if !has_a_probe() {
        return;
    }
    let macos = ade_platform::host_os() == ade_platform::HostOs::Macos;
    for since in [Since::Nothing, Since::Key, Since::Renewed] {
        if macos && since != Since::Nothing {
            // The sign-in is in the keychain there, where adehq does not look.
            continue;
        }
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        let reset = now() + 60 * MINUTE;
        let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
        let on = (pair.project.as_str(), &pair.first);
        let first = idle_role(&core, &mut owner, on, "first", &["crash"]).await;
        let second = idle_role(&core, &mut owner, on, "second", &["crash"]).await;
        under_lock(&core, || old_figures(&core.db(), &pair.first, reset));
        let crashes = |role: &Role| {
            let terminal = role.terminal["id"].as_str().unwrap();
            core.service().pty.test_type(terminal, b"exit\r");
        };
        let asked =
            || [&client.asked, &client.status].map(|questions| questions.load(Ordering::SeqCst));
        crashes(&first);
        let _back = comes_back(&core, &[first]).await;
        client.leaves(&core);
        assert_eq!(asked(), [1, 0], "{since:?}: the first one");

        let home = &pair.first.home;
        match since {
            Since::Nothing => {}
            Since::Renewed => fs::write(home.join(".credentials.json"), "{}").unwrap(),
            Since::Key => {
                let file = home.join(".claude.json");
                let text = fs::read_to_string(&file).unwrap_or_else(|_| "{}".into());
                let mut state: Value = serde_json::from_str(&text).unwrap();
                state["primaryApiKey"] = json!("fixture");
                fs::write(file, state.to_string()).unwrap();
                *client.method.lock().unwrap() = "api_key";
            }
        }
        crashes(&second);
        if since == Since::Key {
            let failed =
                "SELECT reason FROM recovery_episodes WHERE role_id = ?1 AND state = 'failed'";
            let reason = wait("the end of the recovery", || {
                let id = second.id.as_str();
                (core.db())
                    .query_row(failed, [id], |row| row.get::<_, String>(0))
                    .ok()
            })
            .await;
            assert_eq!(reason, "billing_route");
            assert_no_launch(&core);
        } else {
            let _back = comes_back(&core, &[second]).await;
        }
        let [_, who] = asked();
        println!("{since:?}: asked {who} times who is signed in");
        assert_eq!(who, usize::from(since != Since::Nothing), "{since:?}");
        client.leaves(&core);
    }
}
