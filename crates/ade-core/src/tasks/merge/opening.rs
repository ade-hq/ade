use std::sync::mpsc::{self, Receiver, Sender};

use ade_platform::fake::Event;
use tokio::sync::Notify;

use super::*;

#[derive(Default)]
pub(super) struct GitPause {
    entered: Notify,
    release: Mutex<Option<Receiver<()>>>,
}

impl GitPause {
    fn arm(&self) -> Sender<()> {
        let (send, receive) = mpsc::channel();
        assert!(self.release.lock().unwrap().replace(receive).is_none());
        send
    }

    pub(super) fn wait(&self) {
        let release = self.release.lock().unwrap().take();
        if let Some(release) = release {
            self.entered.notify_one();
            let _ = release.recv_timeout(BOUND);
        }
    }

    async fn entered(&self) {
        timeout(BOUND, self.entered.notified()).await.unwrap();
    }
}

#[test]
fn opening_reads_and_attach_pass_a_merge_check_that_keeps_changing() {
    run(async {
        let pause = Arc::new(GitPause::default());
        let repo = Repo::with_git_pause(Some(pause.clone())).await;
        repo.no_ci();
        repo.commit("opening.txt", "work", "Opening check");
        let (task, head) = repo.task(None);
        repo.review(&task, &head, "approve", "Read opening.txt");
        let setup = repo.check(&[&task]);
        println!("opening merge setup: {setup}");
        assert_eq!(setup["ready"], true, "{setup}");

        let program = repo.path.with_file_name("opening-shell");
        std::fs::write(&program, "").unwrap();
        repo.core.machine.register_program(
            &program,
            Arc::new(|ctx: ProcCtx, _| {
                while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                    ctx.next_event(true, BOUND)
                {}
            }),
        );
        let mut window = repo
            .core
            .endpoint_owner(&["agents", "tasks", "accounts", "terminals"])
            .await;
        let opened = window
            .request(
                "terminal.create",
                json!({"cwd":{"kind":"project","project_id":repo.project},
                       "shell":{"program":program}}),
                Some(Uuid::now_v7()),
            )
            .await;
        let terminal = result(&opened)["terminal"]["id"].clone();
        let epoch = window.welcome["core"]["instance_id"].clone();
        let first = pause.arm();
        window.send(json!({"t":"req","id":100,"op":"merge.check",
            "args":{"project_id":repo.project,"task_ids":[task]}}));
        pause.entered().await;

        let start = std::time::Instant::now();
        timeout(Duration::from_secs(3), async {
            for (op, args) in [
                ("account.list", json!({})),
                ("account.project.get", json!({"project_id":repo.project})),
                (
                    "terminal.attach",
                    json!({"terminal_id":terminal,"resume":{"epoch":epoch,"seq":0}}),
                ),
            ] {
                let sent = start.elapsed();
                let answer = window.request(op, args, None).await;
                result(&answer);
                println!(
                    "{op}: sent at {sent:?}, answered at {:?}, Git held",
                    start.elapsed()
                );
            }
        })
        .await
        .expect("the window waited for Git before answering an account read or attach");

        let mut second = pause.arm();
        window.send(json!({"t":"req","id":101,"op":"merge.check",
            "args":{"project_id":repo.project,"task_ids":[task]}}));
        pause.entered().await;

        // The first check still holds its first snapshot. Only the second can
        // reach a new Git call as its snapshots are invalidated.
        for attempt in 1..=3 {
            let changed = repo
                .call(
                    &Caller::Owner,
                    "task.update",
                    json!({"task_id":task,"title":format!("Opening check edit {attempt}")}),
                )
                .unwrap();
            assert_eq!(
                changed["task"]["title"],
                format!("Opening check edit {attempt}")
            );
            if attempt == 3 {
                second.send(()).unwrap();
                break;
            }
            let next = pause.arm();
            second.send(()).unwrap();
            second = next;
            pause.entered().await;
        }
        let checked = window.read().await;
        assert_eq!(checked["id"], 101);
        assert_eq!(checked["error"]["code"], "conflict", "{checked}");
        assert_eq!(checked["error"]["details"]["reason"], "changed");
        println!("second merge.check: conflict changed after all three snapshots changed");

        let retry = pause.arm();
        first.send(()).unwrap();
        pause.entered().await;
        retry.send(()).unwrap();
        let checked = window.read().await;
        assert_eq!(checked["id"], 100);
        assert_eq!(result(&checked)["check"]["ready"], true);
        println!("first merge.check: answered after rereading the edited task");
    });
}

const FEATURES_WITH_ACCOUNTS: [&str; 3] = ["agents", "tasks", "accounts"];
const ACCOUNT_BURST: u32 = 43;
const SAMPLE: Duration = Duration::from_secs(2);

#[test]
#[ignore = "Measures a thousand worktrees on demand"]
fn opening_account_reads_can_finish_while_merge_git_is_held() {
    run(async {
        let pause = Arc::new(GitPause::default());
        let repo = Repo::with_git_pause(Some(pause.clone())).await;
        repo.no_ci();
        let siblings = repo.path.with_file_name("linked");
        std::fs::create_dir(&siblings).unwrap();
        for serial in 0..1000 {
            let path = siblings.join(format!("tree-{serial:04}"));
            repo.git(&[
                "worktree",
                "add",
                "--detach",
                "--no-checkout",
                path.to_str().unwrap(),
            ]);
        }
        let worktrees = repo
            .git(&["worktree", "list", "--porcelain"])
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count();
        assert_eq!(worktrees, 1001);
        println!("linked worktrees=1000, primary=1");
        repo.commit("opening.txt", "change", "Opening measurement");
        let (task, _) = repo.task(None);
        let mut window = repo.core.endpoint_owner(&FEATURES_WITH_ACCOUNTS).await;
        let mut witness = repo.core.endpoint_owner(&FEATURES_WITH_ACCOUNTS).await;
        let store = repo.core.service.store_handle().unwrap();
        let release = pause.arm();

        let started = std::time::Instant::now();
        let ms = || started.elapsed().as_millis();
        window.send(json!({
            "t":"req","id":1,"op":"merge.check",
            "args":{"project_id":repo.project,"task_ids":[task]}
        }));
        println!("t={}ms window sent merge.check id=1", ms());
        pause.entered().await;
        println!(
            "t={}ms merge.check holds Git gate; store available={}",
            ms(),
            store.try_lock().is_ok()
        );
        let mut sent_reads = Vec::new();
        for id in 2..=ACCOUNT_BURST + 1 {
            let (op, args) = if id <= 20 {
                ("account.list", json!({}))
            } else {
                ("account.project.get", json!({"project_id":repo.project}))
            };
            sent_reads.push(ms());
            window.send(json!({"t":"req","id":id,"op":op,"args":args}));
        }
        println!(
            "t={}ms window sent account.list ids=2..20 and account.project.get ids=21..44",
            sent_reads[0]
        );

        let mut answers = Vec::new();
        let same = timeout(SAMPLE, async {
            while answers.len() < ACCOUNT_BURST as usize {
                let answer = window.read().await;
                answers.push((ms(), answer));
            }
        });
        let other = timeout(SAMPLE, async {
            for (op, args) in [
                ("account.list", json!({})),
                ("account.project.get", json!({"project_id":repo.project})),
            ] {
                let sent = ms();
                let answer = witness.request(op, args, None).await;
                println!(
                    "t={}ms witness answered {op} in {}ms; ok={}",
                    ms(),
                    ms() - sent,
                    answer["ok"]
                );
                assert_eq!(answer["ok"], true);
            }
        });
        let (_, other) = tokio::join!(same, other);
        let before_release = answers.len();
        println!(
            "t={}ms releasing Git; window replies while held={before_release}; witness finished={}",
            ms(),
            other.is_ok()
        );
        release.send(()).unwrap();
        while answers.len() <= ACCOUNT_BURST as usize {
            let answer = window.read().await;
            answers.push((ms(), answer));
        }
        for (answered, answer) in &answers {
            let id = answer["id"].as_u64().unwrap();
            let op = match id {
                1 => "merge.check",
                2..=20 => "account.list",
                _ => "account.project.get",
            };
            let sent = if id == 1 {
                0
            } else {
                sent_reads[id as usize - 2]
            };
            println!(
                "t={answered}ms window answered {op} id={id} in {}ms; ok={}",
                answered - sent,
                answer["ok"]
            );
            assert_eq!(answer["ok"], true);
        }
        println!(
            "t={}ms drained; store available={}",
            ms(),
            store.try_lock().is_ok()
        );
        assert!(
            other.is_ok(),
            "the second connection could not read during Git"
        );
        assert!(
            before_release == ACCOUNT_BURST as usize,
            "account reads on the same connection waited for merge.check to give up Git"
        );
    });
}
