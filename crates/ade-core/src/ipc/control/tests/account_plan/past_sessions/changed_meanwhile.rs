//! A conversation goes on under another account, and copying it takes its time
//! (docs/contracts/past-sessions.md). The rest of adehq goes on meanwhile, and a conversation that
//! somebody continues in that time is not started from half of it.
use std::io::Write as _;

use super::*;

struct Scene {
    core: Core,
    owner: Client,
    pair: Pair,
    source: Value,
    file: PathBuf,
    target: PathBuf,
}

impl Scene {
    async fn new() -> Self {
        let core = Core::start(FakeContainment::Cgroup);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (source, file) = past(&core, &pair.first.home, Some(&pair.first.id));
        let target = file.strip_prefix(&pair.first.home).unwrap();
        let target = pair.second.home.join(target);
        Self {
            core,
            owner,
            pair,
            source,
            file,
            target,
        }
    }

    /// The person starts the conversation on the second account, as an agent or in a terminal.
    fn start(&self, agent: bool) -> (&'static str, Value) {
        let (project, account) = (&self.pair.project, &self.pair.second.id);
        if agent {
            let role = json!({"key": "worker", "title": "Worker"});
            let args = json!({"project_id": project, "role": role, "client": "claude_code",
                "account_id": account, "resume_past": self.source});
            ("agent.start", args)
        } else {
            let cwd = json!({"kind": "project", "project_id": project});
            let args = json!({"cwd": cwd, "resume_past": self.source,
                "target_account_id": account});
            ("terminal.create", args)
        }
    }

    /// Starts it and lets `meanwhile` happen once the conversation is copied. Another window is
    /// answered in that time.
    async fn starts(&mut self, agent: bool, meanwhile: impl FnOnce(&Self)) -> Value {
        let id = self.source["session_id"].as_str().unwrap();
        let gate = self.core.service().pty.park_copy_of(id);
        let (op, args) = self.start(agent);
        let mut person = self.core.owner().await;
        let pressed = tokio::spawn(async move { person.mutation(op, args, Uuid::now_v7()).await });
        let parked = gate.parks_within(BOUND);
        let roles = json!({"project_id": self.pair.project});
        let other = self.owner.req("role.list", roles);
        let other = tokio::time::timeout(Duration::from_secs(5), other).await;
        meanwhile(self);
        gate.open();
        let answer = pressed.await.unwrap();
        assert!(parked, "nothing was copied: {answer}");
        ok(&other.expect("another window waits for the copy"));
        answer
    }

    /// No copy, and nothing of one, is left in the second account's folder.
    fn leftovers(&self) -> Vec<PathBuf> {
        let folder = fs::read_dir(self.target.parent().unwrap());
        let files = folder.into_iter().flatten();
        files.map(|file| file.unwrap().path()).collect()
    }
}

fn goes_on(file: &std::path::Path) {
    let mut file = fs::OpenOptions::new().append(true).open(file).unwrap();
    writeln!(file, r#"{{"type":"user","message":"one more line"}}"#).unwrap();
}

/// Event: Claude Code goes on with the conversation outside adehq while it is copied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_that_goes_on_while_it_is_copied_starts_nothing_and_is_taken_whole_next_time()
 {
    for agent in [true, false] {
        let mut scene = Scene::new().await;
        let refused = scene.starts(agent, |scene| goes_on(&scene.file)).await;
        assert_eq!(refused["error"]["code"], "not_resumable", "{refused}");
        assert_eq!(
            refused["error"]["details"]["reason"], "changed",
            "{refused}"
        );
        assert_no_launch(&scene.core);
        assert_eq!(scene.leftovers(), [] as [PathBuf; 0], "agent {agent}");

        let started = scene.starts(agent, |_| ()).await;
        ok(&started);
        let launch = last_launch(&scene.core);
        assert_home(&launch, &scene.pair.second);
        assert_eq!(scene.source["session_id"], launch.session);
        assert_eq!(scene.leftovers(), std::slice::from_ref(&scene.target));
        let whole = fs::read(&scene.file).unwrap();
        assert_eq!(fs::read(&scene.target).unwrap(), whole);
        assert_eq!(whole.iter().filter(|byte| **byte == b'\n').count(), 2);
    }
}

/// Event: the second account has an earlier copy, and somebody goes on with that one meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_that_somebody_continues_meanwhile_is_not_replaced() {
    for agent in [true, false] {
        let mut scene = Scene::new().await;
        fs::create_dir_all(scene.target.parent().unwrap()).unwrap();
        fs::copy(&scene.file, &scene.target).unwrap();
        // The list goes by the newer of the two files, which stays the first account's.
        let earlier = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let copy = fs::OpenOptions::new().write(true).open(&scene.target);
        copy.unwrap().set_modified(earlier).unwrap();
        goes_on(&scene.file);
        let refused = scene.starts(agent, |scene| goes_on(&scene.target)).await;
        assert_eq!(
            refused["error"]["details"]["reason"], "changed",
            "{refused}"
        );
        assert_no_launch(&scene.core);
        assert_eq!(
            scene.leftovers(),
            std::slice::from_ref(&scene.target),
            "agent {agent}"
        );
        let kept = fs::read_to_string(&scene.target).unwrap();
        assert_eq!(kept.matches("one more line").count(), 1);
    }
}
