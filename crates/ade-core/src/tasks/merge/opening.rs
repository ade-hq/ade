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
        repo.commit("opening.txt", "work", "Opening check");
        let (task, head) = repo.task(None);
        repo.no_ci();
        repo.review(&task, &head, "approve", "Read opening.txt");
        assert_eq!(repo.check(&[&task])["ready"], true);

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
