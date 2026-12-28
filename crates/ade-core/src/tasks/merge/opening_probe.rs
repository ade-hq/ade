use std::{
    sync::mpsc::{self, Receiver},
    time::Instant,
};

use super::*;

#[derive(Default)]
pub(super) struct GitPause {
    entered: tokio::sync::Notify,
    release: Mutex<Option<Receiver<()>>>,
}

impl GitPause {
    pub(super) fn wait(&self) {
        let release = self.release.lock().unwrap().take();
        if let Some(release) = release {
            self.entered.notify_one();
            release
                .recv_timeout(BOUND)
                .expect("test did not release Git");
        }
    }
}

const FEATURES_WITH_ACCOUNTS: [&str; 3] = ["agents", "tasks", "accounts"];
const ACCOUNT_BURST: u32 = 43;
const SAMPLE: Duration = Duration::from_secs(2);

#[test]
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
        let (release, held) = mpsc::channel();
        *pause.release.lock().unwrap() = Some(held);

        let started = Instant::now();
        let ms = || started.elapsed().as_millis();
        window.send(json!({
            "t":"req","id":1,"op":"merge.check",
            "args":{"project_id":repo.project,"task_ids":[task]}
        }));
        println!("t={}ms window sent merge.check id=1", ms());
        timeout(BOUND, pause.entered.notified())
            .await
            .expect("merge.check did not reach target Git");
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
