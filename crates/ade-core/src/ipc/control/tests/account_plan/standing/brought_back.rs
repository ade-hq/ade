//! A dialogue that was only brought back with its window: where the settings name another payer than
//! the plan, a letter waits there for a person (docs/contracts/accounts.md 1.7).
use super::*;
use crate::{
    store::tasks::NewMail,
    wire::tasks::{TaskActor, TaskMailKind, TaskMailbox},
};
use payer_files::{Names, assert_value_stays_in, is_only_brought_back, only_brought_back};

mod changed_payer;
mod changed_wait;
mod extra_charges;
mod launch_line;
mod lifted;
mod long_silence;
mod persons_answer;
mod signed_out;
mod signed_out_limits;

fn letter(core: &Core, pair: &Pair, role: &Role) {
    let letter = NewMail {
        id: Uuid::now_v7().to_string(),
        project_id: pair.project.clone(),
        task_id: None,
        from: TaskActor::Owner,
        owner_source: None,
        to: TaskMailbox::Role {
            role_id: role.id.as_str().unwrap().into(),
        },
        kind: TaskMailKind::Note,
        text: "ALPHA-1 is ready".into(),
        reply_to: None,
        sent_at: now(),
    };
    let store = store(core);
    let letter = Change::PutMail(&letter);
    store.lock().unwrap().apply(&[letter]).unwrap();
}

/// What the person's window shows of the tab after the core's look at it in two minutes.
async fn row(core: &Core, role: &Role) -> Value {
    let service = core.service();
    let terminal = role.terminal["id"].as_str().unwrap();
    (service.pty).test_look_for_wait(&service, terminal, now() + 2 * MINUTE);
    let features: Vec<_> = FEATURES.iter().copied().chain(["unread_wait"]).collect();
    let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
    let list = window.req("terminal.list", json!({})).await;
    let tabs = ok(&list)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    tab.unwrap()["waits"].clone()
}

fn said(dialogue: &Dialogue, n: usize) -> Value {
    dialogue.told.lock().unwrap()[n]["message"]["content"].clone()
}

async fn is_told(dialogue: &Dialogue, count: usize) {
    wait("the message", || (dialogue.told() >= count).then_some(())).await;
}

/// Event: the person opens the window again, and a worker's letter comes for the agent in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_begins_no_turn_there_until_the_person_writes() {
    let all = Names::KINDS.map(|names| (true, Some(names)));
    // An agent that a person put to work gets its letters, and so does one on the plan.
    let controls = [(false, Some(Names::Address)), (true, None)];
    for (marked, names) in all.into_iter().chain(controls) {
        let (core, _vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let mut args = json!({
            "project_id": pair.project, "client": "claude_code", "managed": true,
            "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
            "control": {"set": "worker"},
        });
        if names.is_some() {
            // Only by its name does the person start an agent on an account with another payer.
            args["account_id"] = json!(pair.first.id);
        }
        // The other payer was there before the window was opened.
        let file = names.map(|names| names.written(&core, &pair.first));
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let launch = dialogue.launch();
        let terminal = ok(&response)["terminal"].clone();
        let peer = verified_claude(&core, &terminal, &launch, false).await;
        let mut role = Role {
            id: ok(&response)["role"]["id"].clone(),
            terminal,
            launch,
            peer,
        };
        if marked {
            only_brought_back(&core, &role.terminal);
        }
        letter(&core, &pair, &role);
        println!("only brought back {marked}, {names:?}");
        let (Some(names), Some(file), true) = (names, file, marked) else {
            is_told(&dialogue, 1).await;
            continue;
        };
        // The core looks at the dialogue several times a second.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(dialogue.told(), 0, "a letter began a turn on {names:?}");
        let wait_now = row(&core, &role).await;
        assert_eq!(wait_now["reason"], "unread", "{wait_now}");
        assert_value_stays_in(&file, &core, &[&wait_now]);
        names.is_named(&wait_now["paid_elsewhere"], &file);

        // The first thing the person does there ends it: their message goes, and then the letter.
        let message = json!({"kind": "submit", "id": "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e01",
            "text": "Go on"});
        let args = json!({"terminal_id": role.terminal["id"],
            "expect_generation": role.terminal["generation"], "action": message});
        ok(&owner.req("dialogue.turn", args).await);
        is_told(&dialogue, 2).await;
        assert_eq!(said(&dialogue, 0), "Go on");
        role.reports("UserPromptSubmit", json!({"prompt": "Go on"}))
            .await;
        wait("the end of the mark", || {
            (!is_only_brought_back(&core, &role.terminal)).then_some(())
        })
        .await;
    }
}
