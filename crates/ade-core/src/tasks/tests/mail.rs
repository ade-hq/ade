//! Role mail and `event.wait` (tasks.md 3 and 4) over the real store and
//! grants, with a test clock for what moves with time.

use std::time::Instant;

use ade_platform::{TraceEvent, TraceSink};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

use super::*;
use crate::{
    events::ConnectionId,
    store::{EndReason, GenerationRecord, GenerationState, Millis, UnitKind},
    tasks::{TaskFault, caller_holder, mail, wait},
    wire::{
        common::{AuthScheme, Principal, PrincipalKind},
        control::ControlSet,
        tasks::{EventWaitArgs, EventWaitResult, EventWaitResultState},
        terminals::Survivors,
    },
};

mod raised;
mod warnings;

const SECOND: Duration = Duration::from_secs(1);
const LEASE: Millis = 600_000;

pub(super) fn principal(core: &Core, caller: &Caller) -> Principal {
    let mut principal = Principal {
        kind: PrincipalKind::Owner,
        via: AuthScheme::OwnerCredential,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: None,
        set: None,
        session: None,
    };
    match caller {
        Caller::Owner => {}
        Caller::Role {
            role_id,
            generation,
            seat,
            ..
        } => {
            let store = core.service.store_handle().unwrap();
            principal.kind = PrincipalKind::Role;
            principal.via = AuthScheme::RoleCapability;
            principal.project_id = store.lock().unwrap().task_role_project(role_id).unwrap();
            principal.role_id = Some(role_id.clone());
            principal.generation = Some(*generation);
            principal.set = Some(*seat);
        }
        Caller::Cli {
            project_id,
            seat,
            session,
        } => {
            principal.kind = PrincipalKind::Cli;
            principal.via = AuthScheme::CliApproval;
            principal.project_id.clone_from(project_id);
            principal.set = *seat;
            principal.session.clone_from(session);
        }
    }
    principal
}

/// One request of `caller` through its grants. The owner's grants are those of
/// the window, which this does not repeat.
fn call(core: &Core, caller: &Caller, op: &str, args: Value) -> Result<Value, TaskFault> {
    let principal = principal(core, caller);
    let mut message = json!({"t":"req","id":1,"op":op,"args":args});
    if matches!(
        op,
        "mail.send" | "task.create" | "task.dispatch" | "task.return"
    ) {
        message["op_id"] = json!(Uuid::now_v7());
    }
    let answer = if matches!(caller, Caller::Owner) {
        core.service.dispatch_task_as(caller, &principal, message)
    } else {
        core.service
            .dispatch_granted_as(caller, &principal, message)
    };
    answer.map(Value::Object)
}

fn to(caller: &Caller) -> Value {
    match caller {
        Caller::Owner => json!({"kind":"owner"}),
        _ => serde_json::to_value(caller_holder(caller).unwrap()).unwrap(),
    }
}

fn send(
    core: &Core,
    from: &Caller,
    project: &str,
    target: Value,
    text: &str,
) -> Result<Value, TaskFault> {
    call(
        core,
        from,
        "mail.send",
        json!({"project_id":project,"to":target,"text":text}),
    )
    .map(|result| result["message"].clone())
}

fn inbox(core: &Core, caller: &Caller) -> Vec<Value> {
    call(core, caller, "mail.inbox", json!({})).unwrap()["messages"]
        .as_array()
        .unwrap()
        .clone()
}

fn role_id(caller: &Caller) -> &str {
    let Caller::Role { role_id, .. } = caller else {
        unreachable!("a role")
    };
    role_id
}

fn at_generation(caller: &Caller, next: u64) -> Caller {
    let mut caller = caller.clone();
    if let Caller::Role { generation, .. } = &mut caller {
        *generation = next;
    }
    caller
}

fn session(db: &Connection, project: &str, name: &str) -> Caller {
    db.execute(
        "INSERT INTO control_sessions (name, project_id, seat, proof_sha256, created_at, expires_at)
         VALUES (?1, ?2, 'lead', zeroblob(32), 1, ?3)",
        params![name, project, now() + 600_000],
    )
    .unwrap();
    Caller::Cli {
        project_id: Some(project.into()),
        seat: Some(ControlSet::Lead),
        session: Some(name.into()),
    }
}

fn stored(core: &Core, id: &str) -> Value {
    let store = core.service.store_handle().unwrap();
    let message = store.lock().unwrap().mail(id).unwrap().unwrap();
    serde_json::to_value(message).unwrap()
}

#[track_caller]
fn assert_delivery(core: &Core, id: &str, state: &str, deliveries: u64) {
    let message = stored(core, id);
    assert_eq!(message["delivery"]["state"], state, "{message}");
    assert_eq!(message["delivery"]["deliveries"], deliveries, "{message}");
}

fn tick(core: &Core, at: Millis) {
    let store = core.service.store_handle().unwrap();
    mail::tick(&core.service, &mut store.lock().unwrap(), at);
}

fn end_generation(core: &Core, role: &Caller, n: u64) {
    let Caller::Role { terminal_id, .. } = role else {
        unreachable!("a role")
    };
    let path = core.root.path().canonicalize().unwrap().join("shop");
    let record = GenerationRecord {
        terminal_id: terminal_id.clone(),
        n,
        op_id: None,
        state: GenerationState::Ended,
        boot: ade_platform::BootId::Known("boot-1".into()),
        process: None,
        tree: None,
        unit_kind: UnitKind::Unknown,
        cwd_canonical: core.service.platform.paths.canonicalize(&path).unwrap(),
        core_instance: "fixture".into(),
        started_at: now(),
        ended_at: Some(now()),
        end_reason: Some(EndReason::Closed),
        exit_status: None,
        forced: None,
        final_seq: None,
        survivors: Survivors::None,
    };
    let store = core.service.store_handle().unwrap();
    store
        .lock()
        .unwrap()
        .apply(&[Change::PutGeneration(&record)])
        .unwrap();
}

#[test]
fn owner_mail_keeps_the_source_of_the_admitted_message() {
    use crate::handover::RoleMessages;

    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let worker = running_role(&db, &project, "builder", "worker");
        let role_id = role_id(&worker);
        let args = json!({"project_id":project,"to":to(&worker),"text":"Check the plan"});
        let computer_id = Uuid::now_v7();
        let computer = result(
            &owner
                .request("mail.send", args.clone(), Some(computer_id))
                .await,
        )["message"]
            .clone();
        assert_eq!(computer["owner_source"], "computer");

        owner.listen_on_lan().await;
        let pairing_code = owner.request("lan.pairing_code", json!({}), None).await;
        let mut pairing = core
            .connect(
                Authentication::Lan,
                Some(json!({"scheme":"phone-pairing"})),
                &FEATURES,
            )
            .await;
        let paired = pairing
            .request(
                "device.pair",
                json!({"code":result(&pairing_code)["code"],"name":"Test phone"}),
                None,
            )
            .await;
        let mut phone = core
            .connect(
                Authentication::Lan,
                Some(json!({"scheme":"phone-session","proof":result(&paired)["token"]})),
                &FEATURES,
            )
            .await;
        let phone_principal: Principal =
            serde_json::from_value(phone.welcome["principal"].clone()).unwrap();
        let replay = phone
            .request("mail.send", args.clone(), Some(computer_id))
            .await;
        assert_eq!(result(&replay)["message"], computer);
        let from_phone = result(
            &phone
                .request("mail.send", args.clone(), Some(Uuid::now_v7()))
                .await,
        )["message"]
            .clone();
        assert_eq!(from_phone["owner_source"], "phone");
        assert_eq!(from_phone["from"], json!({"kind":"owner"}));

        let dispatch = |principal: &Principal, id: Uuid| {
            core.service.dispatch_granted_as(
                &Caller::Owner,
                principal,
                json!({"t":"req","id":1,"op":"mail.send","op_id":id,"args":args}),
            )
        };
        // Exercise the relay admission's principal at the same dispatcher.
        let remote = Principal {
            via: AuthScheme::RemoteSession,
            ..phone_principal.clone()
        };
        let relay = dispatch(&remote, Uuid::now_v7()).unwrap();
        assert_eq!(relay["message"]["owner_source"], "phone");

        let mut spoofed = args.clone();
        spoofed["owner_source"] = json!("phone");
        let refused = owner
            .request("mail.send", spoofed, Some(Uuid::now_v7()))
            .await;
        assert_eq!(refused["error"]["code"], "invalid_argument");

        let device = phone_principal.device_id.as_deref().unwrap();
        result(
            &owner
                .request("device.revoke", json!({"device_id":device}), None)
                .await,
        );
        // A request can outlive its connection in the dispatcher queue.
        let refused = dispatch(&phone_principal, Uuid::now_v7()).unwrap_err();
        assert_eq!(refused.code, ErrorCode::CapabilityRevoked);

        let old_id = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO messages (id, project_id, origin_installation_id, from_actor, to_role_id, kind, text, sent_at, state)
             VALUES (?1, ?2, (SELECT id FROM installation WHERE singleton = 1), '{\"kind\":\"owner\"}',
                 ?3, 'note', 'An earlier note', ?4, 'queued')",
            params![old_id, project, role_id, now()],
        ).unwrap();
        assert!(stored(&core, &old_id).get("owner_source").is_none());

        let phone_id = from_phone["id"].as_str().unwrap();
        let excerpts = core.service.open_for(role_id).unwrap();
        assert_eq!(excerpts.len(), 4);
        let phone_excerpt = excerpts
            .iter()
            .find(|excerpt| excerpt.contains(phone_id))
            .unwrap();
        assert!(phone_excerpt.ends_with("\nCheck the plan"));
        assert!(!phone_excerpt.contains("phone") && !phone_excerpt.contains(mail::PHONE_GUIDANCE));
        assert_delivery(&core, phone_id, "queued", 0);
        let first = inbox(&core, &worker);
        assert_eq!(first.len(), 4);
        assert!(
            first
                .iter()
                .any(|message| message["id"] == phone_id && message["owner_source"] == "phone")
        );

        end_generation(&core, &worker, 1);
        db.execute(
            "UPDATE terminals SET generation = 2 WHERE role_id = ?1",
            [role_id],
        )
        .unwrap();
        let stale = call(&core, &worker, "mail.inbox", json!({})).unwrap_err();
        assert_eq!(stale.code, ErrorCode::CapabilityRevoked);
        let next = inbox(&core, &at_generation(&worker, 2));
        assert_eq!(next.len(), 4);
        for message in next {
            let prior = first
                .iter()
                .find(|prior| prior["id"] == message["id"])
                .unwrap();
            assert_eq!(prior.get("owner_source"), message.get("owner_source"));
        }
    });
}

#[test]
fn a_delivery_waits_for_its_confirmation_by_generation_and_lease() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let worker = running_role(&db, &project, "builder", "worker");
        let sent = send(&core, &pm, &project, to(&worker), "Read the plan").unwrap();
        let id = sent["id"].as_str().unwrap();
        assert_delivery(&core, id, "queued", 0);
        assert_eq!(inbox(&core, &worker).len(), 1);
        assert_delivery(&core, id, "delivered", 1);

        // The generation ends before it confirmed.
        end_generation(&core, &worker, 1);
        assert_delivery(&core, id, "queued", 1);
        db.execute(
            "UPDATE terminals SET generation = 2 WHERE role_id = ?1",
            [role_id(&worker)],
        )
        .unwrap();
        let stale = call(&core, &worker, "mail.inbox", json!({})).unwrap_err();
        assert_eq!(stale.code, ErrorCode::CapabilityRevoked);
        let next = at_generation(&worker, 2);
        inbox(&core, &next);
        assert_delivery(&core, id, "delivered", 2);

        // Ten minutes without a confirmation.
        tick(&core, now() + LEASE - 1_000);
        assert_delivery(&core, id, "delivered", 2);
        tick(&core, now() + LEASE);
        assert_delivery(&core, id, "queued", 2);
        inbox(&core, &next);
        assert_delivery(&core, id, "delivered", 3);
        tick(&core, now() + LEASE);
        let failed = stored(&core, id);
        assert_eq!(failed["delivery"]["state"], "failed", "{failed}");
        assert_eq!(failed["delivery"]["failed"], "not_acknowledged");

        // The sender hears of it once, and the notice needs no confirmation.
        let told = inbox(&core, &pm);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0]["kind"], "notice");
        assert_eq!(told[0]["notice"]["event"], "mail_failed");
        assert_eq!(told[0]["delivery"]["state"], "acked");
        assert!(told[0]["text"].as_str().unwrap().contains(id));
        tick(&core, now() + 2 * LEASE);
        assert!(inbox(&core, &pm).is_empty());
    });
}

#[test]
fn a_confirmation_or_a_reply_ends_the_delivery_and_twice_is_no_error() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let lead = running_role(&db, &project, "developer", "lead");
        let first = send(&core, &pm, &project, to(&lead), "First").unwrap();
        let second = send(&core, &pm, &project, to(&lead), "Second").unwrap();
        let read = inbox(&core, &lead);
        assert_eq!(read[0]["text"], "First", "oldest first");
        assert_eq!(read[1]["text"], "Second");
        // Reading again returns the same ones until they are confirmed.
        assert_eq!(inbox(&core, &lead).len(), 2);
        let limited = call(&core, &lead, "mail.inbox", json!({"limit":1})).unwrap();
        assert_eq!(limited["more"], 1);
        let ack = json!({"message_ids":[first["id"]]});
        call(&core, &lead, "mail.ack", ack.clone()).unwrap();
        call(&core, &lead, "mail.ack", ack.clone()).unwrap();
        let other = call(&core, &pm, "mail.ack", ack).unwrap_err();
        assert_eq!(other.details["reason"], "outside_scope");
        call(
            &core,
            &lead,
            "mail.send",
            json!({"project_id":project,"to":to(&pm),"text":"Done","reply_to":second["id"]}),
        )
        .unwrap();
        assert_delivery(&core, first["id"].as_str().unwrap(), "acked", 1);
        assert_delivery(&core, second["id"].as_str().unwrap(), "acked", 1);
        assert!(inbox(&core, &lead).is_empty());
    });
}

#[test]
fn a_removed_role_fails_its_mail_and_a_failed_notice_causes_none() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let worker = running_role(&db, &project, "builder", "worker");
        let sent = send(&core, &pm, &project, to(&worker), "Never read").unwrap();
        let remove = |role: &Caller| {
            let store = core.service.store_handle().unwrap();
            store
                .lock()
                .unwrap()
                .apply(&[Change::RemoveRole {
                    role: role_id(role),
                    by: None,
                    at: now(),
                }])
                .unwrap();
        };
        remove(&worker);
        let failed = stored(&core, sent["id"].as_str().unwrap());
        assert_eq!(failed["delivery"]["state"], "failed", "{failed}");
        assert_eq!(failed["delivery"]["failed"], "role_removed");
        let notices = || -> Vec<(String, String)> {
            db.prepare("SELECT state, to_role_id FROM messages WHERE kind = 'notice'")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(notices(), [("queued".into(), role_id(&pm).to_owned())]);
        // The notice fails with its role, and nobody hears of that.
        remove(&pm);
        assert_eq!(notices(), [("failed".into(), role_id(&pm).to_owned())]);
    });
}

#[test]
fn every_pair_of_the_address_table_is_allowed_or_refused() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let other_project = core.seed_project("other");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let lead = running_role(&db, &project, "developer", "lead");
        let duty = running_role(&db, &project, "keeper", "duty");
        let worker = running_role(&db, &project, "builder", "worker");
        let peer = running_role(&db, &project, "painter", "worker");
        let reviewer = running_role(&db, &project, "reader", "reviewer");
        let foreign = running_role(&db, &other_project, "builder", "worker");
        let external = session(&db, &project, "external-lead");
        let by_owner = Caller::Owner;

        let allowed = |from: &Caller, target: &Caller| {
            send(&core, from, &project, to(target), "Allowed")
                .unwrap_or_else(|error| panic!("{from:?} to {target:?}: {error:?}"));
        };
        let refused = |from: &Caller, target: &Caller, reason: &str| {
            let error = send(&core, from, &project, to(target), "Refused").unwrap_err();
            assert_eq!(
                error.code,
                ErrorCode::PermissionDenied,
                "{from:?} to {target:?}"
            );
            assert_eq!(error.details["reason"], reason, "{from:?} to {target:?}");
        };
        // A worker or reviewer writes to whoever leads it.
        for from in [&worker, &reviewer] {
            allowed(from, &pm);
            allowed(from, &lead);
            refused(from, &peer, "outside_scope");
            refused(from, &duty, "outside_scope");
            refused(from, &external, "outside_scope");
            refused(from, &by_owner, "outside_scope");
        }
        refused(&worker, &reviewer, "outside_scope");
        refused(&worker, &worker, "self");
        for from in [&lead, &duty, &pm, &external, &by_owner] {
            for target in [&pm, &lead, &duty, &worker, &reviewer, &external] {
                if caller_holder(from).is_some() && to(from) == to(target) {
                    refused(from, target, "self");
                } else {
                    allowed(from, target);
                }
            }
        }
        for from in [&lead, &duty, &external] {
            refused(from, &by_owner, "outside_scope");
        }
        allowed(&pm, &by_owner);
        // Messages stay inside a project, and by key is the same as by id.
        for from in [&worker, &lead, &pm] {
            refused(from, &foreign, "outside_scope");
        }
        assert!(send(&core, &by_owner, &project, to(&foreign), "Refused").is_err());
        send(
            &core,
            &lead,
            &project,
            json!({"kind":"role_key","key":"builder"}),
            "By key",
        )
        .unwrap();

        // The roles in the chain of a task it holds, once they are in it: this
        // worker was started by the lead, so the PM does not lead it.
        let carver = running_role(&db, &project, "carver", "worker");
        db.execute(
            "UPDATE roles SET started_by = ?2 WHERE id = ?1",
            params![
                role_id(&carver),
                json!({"kind":"role","role_id":role_id(&lead)}).to_string()
            ],
        )
        .unwrap();
        allowed(&carver, &lead);
        refused(&carver, &pm, "outside_scope");
        let task = call(
            &core,
            &pm,
            "task.create",
            json!({"project_id":project,"title":"Work","kind":"routine"}),
        )
        .unwrap()["task"]["id"]
            .clone();
        for (from, target, purpose) in [(&pm, &lead, "lead"), (&lead, &carver, "work")] {
            call(
                &core,
                from,
                "task.dispatch",
                json!({"task_id":task,"to":to(target),"purpose":purpose}),
            )
            .unwrap();
        }
        allowed(&carver, &pm);
        refused(&carver, &peer, "outside_scope");
        call(
            &core,
            &carver,
            "mail.send",
            json!({"project_id":project,"task_id":task,"to":to(&pm),"text":"Ready"}),
        )
        .unwrap();
    });
}

#[test]
fn a_taskless_worker_can_answer_the_pm_that_wrote_to_it() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let other_project = core.seed_project("other");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let lead = running_role(&db, &project, "developer", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        db.execute(
            "UPDATE roles SET started_by = ?2 WHERE id = ?1",
            params![
                role_id(&worker),
                json!({"kind":"role","role_id":role_id(&lead)}).to_string()
            ],
        )
        .unwrap();

        let question = call(
            &core,
            &pm,
            "mail.send",
            json!({"project_id":project,"to":to(&worker),"kind":"question","text":"Can you read this?"}),
        )
        .unwrap()["message"]
            .clone();
        assert!(question["task_id"].is_null());
        assert_eq!(inbox(&core, &worker)[0]["id"], question["id"]);

        let reply = |target: Value, id: &Value, kind: &str| {
            call(
                &core,
                &worker,
                "mail.send",
                json!({"project_id":project,"to":target,"kind":kind,"reply_to":id,"text":"Yes."}),
            )
        };
        let by_key = json!({"kind":"role_key","key":"planner"});
        let answer = reply(by_key.clone(), &question["id"], "answer").unwrap();
        assert_eq!(answer["message"]["kind"], "answer");
        assert_eq!(answer["message"]["to"], to(&pm));
        assert_eq!(answer["message"]["reply_to"], question["id"]);
        assert_eq!(inbox(&core, &pm)[0]["id"], answer["message"]["id"]);
        let question_id = question["id"].as_str().unwrap();
        assert_delivery(&core, question_id, "acked", 1);
        assert!(
            !core
                .service
                .store_handle()
                .unwrap()
                .lock()
                .unwrap()
                .question_is_open(question_id)
                .unwrap()
        );

        let letter_to_lead = send(&core, &pm, &project, to(&lead), "For the lead").unwrap();
        let other_lead = running_role(&db, &project, "other-lead", "lead");
        let foreign_lead = running_role(&db, &other_project, "developer", "lead");
        let foreign = send(
            &core,
            &Caller::Owner,
            &other_project,
            to(&foreign_lead),
            "Elsewhere",
        )
        .unwrap();
        let owner_letter = send(
            &core,
            &Caller::Owner,
            &project,
            to(&worker),
            "From the owner",
        )
        .unwrap();
        let missing = json!(Uuid::now_v7());
        for (target, id) in [
            (to(&pm), &letter_to_lead["id"]),
            (to(&pm), &foreign["id"]),
            (to(&pm), &missing),
            (to(&other_lead), &question["id"]),
            (to(&Caller::Owner), &owner_letter["id"]),
        ] {
            let error = reply(target, id, "note").unwrap_err();
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.details["reason"], "outside_scope");
        }
        let error = send(&core, &worker, &project, to(&pm), "New mail").unwrap_err();
        assert_eq!(error.details["reason"], "outside_scope");

        db.execute(
            "UPDATE roles SET removed_at = ?2 WHERE id = ?1",
            params![role_id(&pm), now()],
        )
        .unwrap();
        let replacement = running_role(&db, &project, "planner", "pm");
        for target in [by_key, to(&pm), to(&replacement)] {
            let error = reply(target, &question["id"], "note").unwrap_err();
            assert_eq!(error.details["reason"], "outside_scope");
        }
        assert!(inbox(&core, &replacement).is_empty());
    });
}

#[test]
fn naming_a_letter_preserves_the_workers_existing_mail_scope() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let starter = running_role(&db, &project, "starter", "lead");
        let task_lead = running_role(&db, &project, "developer", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        db.execute(
            "UPDATE roles SET started_by = ?2 WHERE id = ?1",
            params![
                role_id(&worker),
                json!({"kind":"role","role_id":role_id(&starter)}).to_string()
            ],
        )
        .unwrap();
        let pm_letter = send(&core, &pm, &project, to(&worker), "For the worker").unwrap();
        let owner_question = call(
            &core,
            &Caller::Owner,
            "mail.send",
            json!({"project_id":project,"to":to(&worker),"kind":"question","text":"Can you read this?"}),
        )
        .unwrap()["message"]
            .clone();
        let task = call(
            &core,
            &pm,
            "task.create",
            json!({"project_id":project,"title":"Work","kind":"routine"}),
        )
        .unwrap()["task"]["id"]
            .clone();
        for (from, to_role, purpose) in [(&pm, &task_lead, "lead"), (&task_lead, &worker, "work")] {
            call(
                &core,
                from,
                "task.dispatch",
                json!({"task_id":task,"to":to(to_role),"purpose":purpose}),
            )
            .unwrap();
        }
        let notice = inbox(&core, &worker)
            .into_iter()
            .find(|message| message["notice"]["event"] == "dispatched")
            .expect("the worker received the dispatch notice");
        assert_eq!(notice["from"]["kind"], "core");

        let mut refused = Vec::new();
        for (case, target, original, kind) in [
            (
                "to the starting lead about the PM's letter",
                &starter,
                &pm_letter,
                "note",
            ),
            (
                "to the task's lead without a task ID",
                &task_lead,
                &pm_letter,
                "note",
            ),
            (
                "to the starting lead about the owner's question",
                &starter,
                &owner_question,
                "answer",
            ),
            (
                "to the starting lead about a core notice",
                &starter,
                &notice,
                "note",
            ),
        ] {
            let to_role = to(target);
            match call(
                &core,
                &worker,
                "mail.send",
                json!({"project_id":project,"to":to_role,"kind":kind,"reply_to":original["id"],"text":"Received."}),
            ) {
                Ok(sent) => {
                    let message = &sent["message"];
                    assert_eq!(message["to"], to_role, "{case}");
                    assert_eq!(message["kind"], kind, "{case}");
                    assert_eq!(message["reply_to"], original["id"], "{case}");
                    assert!(message["task_id"].is_null(), "{case}");
                }
                Err(error) => refused.push((case, error)),
            }
        }
        assert!(refused.is_empty(), "{refused:?}");
    });
}

#[test]
fn a_reviewer_can_reply_to_a_letter_from_a_live_session() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let reviewer = running_role(&db, &project, "reader", "reviewer");
        let sender = session(&db, &project, "external-lead");
        let letter = send(&core, &sender, &project, to(&reviewer), "For review").unwrap();
        assert_eq!(inbox(&core, &reviewer)[0]["id"], letter["id"]);
        let reply = || {
            call(
                &core,
                &reviewer,
                "mail.send",
                json!({"project_id":project,"to":to(&sender),"reply_to":letter["id"],"text":"Received"}),
            )
        };
        let note = reply().unwrap();
        assert_eq!(note["message"]["kind"], "note");
        assert_eq!(note["message"]["reply_to"], letter["id"]);
        assert_eq!(inbox(&core, &sender)[0]["id"], note["message"]["id"]);
        assert_delivery(&core, letter["id"].as_str().unwrap(), "acked", 1);

        db.execute(
            "UPDATE control_sessions SET expires_at = 1 WHERE name = 'external-lead'",
            [],
        )
        .unwrap();
        let error = reply().unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert_eq!(error.details["reason"], "outside_scope");
    });
}

#[test]
fn dispatcher_is_whoever_gave_the_caller_its_assignment() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        // Dispatch a new task of `giver` to a new worker, who then writes back.
        let answered_by = |giver: &Caller, key: &str| {
            let worker = running_role(&db, &project, key, "worker");
            let task = call(
                &core,
                giver,
                "task.create",
                json!({"project_id":project,"title":key,"kind":"routine"}),
            )
            .unwrap()["task"]["id"]
                .clone();
            call(
                &core,
                giver,
                "task.dispatch",
                json!({"task_id":task,"to":to(&worker),"purpose":"work"}),
            )
            .unwrap();
            send(
                &core,
                &worker,
                &project,
                json!({"kind":"dispatcher"}),
                "Done",
            )
        };
        // First, while no lead runs: a task the owner creates goes to a live one.
        let error = answered_by(&Caller::Owner, "fixer").unwrap_err();
        assert_eq!(error.code, ErrorCode::Conflict);
        assert_eq!(error.details["reason"], "no_mailbox");
        let lead = running_role(&db, &project, "developer", "lead");
        let external = session(&db, &project, "external-lead");
        for (giver, key) in [(&lead, "builder"), (&external, "painter")] {
            assert_eq!(answered_by(giver, key).unwrap()["to"], to(giver));
        }
    });
}

#[test]
fn a_role_that_never_started_shows_its_unread_mail() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let idle = seed_seated_role(&db, &project, "sleeper", "worker");
        let read = json!({"project_id":project});
        let role_of = |response: &Value| {
            response["result"]["roles"]
                .as_array()
                .unwrap()
                .iter()
                .find(|role| role["id"] == idle)
                .unwrap()
                .clone()
        };
        let marked = |response: &Value| role_of(response)["unread_mail"] == true;
        assert!(!marked(
            &owner.request("role.list", read.clone(), None).await
        ));
        send(
            &core,
            &pm,
            &project,
            json!({"kind":"role","role_id":idle}),
            "Before the first start",
        )
        .unwrap();
        assert!(marked(
            &owner.request("role.list", read.clone(), None).await
        ));
        send(
            &core,
            &pm,
            &project,
            json!({"kind":"role","role_id":idle}),
            "The second one",
        )
        .unwrap();
        let counted = role_of(&owner.request("role.list", read, None).await);
        assert_eq!(counted["unread_mail_count"], 2);
    });
}

/// A wait of `caller` that is open and not yet answered.
fn begin(
    core: &Core,
    caller: &Caller,
    targets: Value,
    wait_ms: u64,
) -> Result<(wait::EventWait, ConnectionId), TaskFault> {
    let args: EventWaitArgs =
        serde_json::from_value(json!({"for":targets,"wait_ms":wait_ms})).unwrap();
    let wait = wait::prepare(&core.service, caller, &args)?;
    Ok((wait, core.service.hub.attach().0))
}

async fn answer(core: &Core, caller: &Caller, targets: Value, wait_ms: u64) -> EventWaitResult {
    let (wait, connection) = begin(core, caller, targets, wait_ms).unwrap();
    let (result, delivery) = timeout(BOUND, wait.finish(connection))
        .await
        .unwrap()
        .unwrap();
    // As if the answer had been written to its connection.
    if let Some(delivery) = delivery {
        delivery.after_write(&core.service)();
    }
    result
}

#[test]
fn reach_says_which_way_in_is_open() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let codex = running_role(&db, &project, "builder", "worker");
        let claude = running_role(&db, &project, "painter", "worker");
        db.execute(
            "UPDATE roles SET client = 'claude_code' WHERE id = ?1",
            [role_id(&claude)],
        )
        .unwrap();
        let idle = seed_seated_role(&db, &project, "sleeper", "worker");
        let external = session(&db, &project, "external-lead");
        let reach = |target: Value| {
            send(&core, &pm, &project, target, "Where to").unwrap()["delivery"]["reach"].clone()
        };
        assert_eq!(reach(json!({"kind":"owner"})), "owner");
        assert_eq!(reach(json!({"kind":"role","role_id":idle})), "stopped");
        assert_eq!(reach(to(&claude)), "on_read");
        assert_eq!(reach(to(&codex)), "on_read");
        assert_eq!(reach(to(&external)), "on_read");
        inbox(&core, &codex).iter().for_each(|message| {
            call(
                &core,
                &codex,
                "mail.ack",
                json!({"message_ids":[message["id"]]}),
            )
            .unwrap();
        });
        let (wait, connection) = begin(&core, &codex, json!([{"kind":"mail"}]), 60_000).unwrap();
        let message = send(&core, &pm, &project, to(&codex), "Through the wait").unwrap();
        assert_eq!(message["delivery"]["reach"], "waiting");
        let (result, delivery) = wait.finish(connection).await.unwrap();
        assert_eq!(result.state, EventWaitResultState::Met);
        let id = message["id"].as_str().unwrap();
        assert_eq!(result.messages[0].id, id);
        delivery.unwrap().after_write(&core.service)();
        assert_delivery(&core, id, "delivered", 1);
        call(&core, &codex, "mail.ack", json!({"message_ids":[id]})).unwrap();
        assert_delivery(&core, id, "acked", 1);
        assert!(inbox(&core, &codex).is_empty());
    });
}

/// The core again over the same files, as after an update.
fn restart(core: Core) -> Core {
    restart_with(core, Vec::new())
}

fn restart_with(core: Core, sinks: Vec<Arc<dyn TraceSink>>) -> Core {
    let Core {
        service,
        running,
        root,
        ..
    } = core;
    drop(service);
    drop(running);
    let canonical = root.path().canonicalize().unwrap();
    let mut config = FakeConfig::new(&canonical);
    config.trace_sinks = sinks;
    let (platform, machine) = fake::platform(config).unwrap();
    let lifetime = machine.another_instance().lifetime;
    let (send, receive) = sync_channel(1);
    let thread = thread::spawn(move || {
        run_service(
            platform,
            Options::default(),
            ipc::default_limits(),
            Some(vec![Ipv4Addr::LOCALHOST]),
            |service| send.send(service.clone()).unwrap(),
        )
    });
    let service = receive.recv_timeout(BOUND).unwrap();
    Core {
        service,
        running: Running::new(lifetime, thread),
        machine,
        root,
    }
}

#[test]
fn what_already_holds_answers_at_once_also_after_a_restart() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let external = session(&db, &project, "external-lead");
        let by_owner = Caller::Owner;
        // The only lead gets the owner's new task, with a notice.
        let created = call(
            &core,
            &by_owner,
            "task.create",
            json!({"project_id":project,"title":"Work","kind":"routine"}),
        )
        .unwrap();
        assert_eq!(created["task"]["holder"]["holder"], to(&external));
        let task = created["task"]["id"].clone();
        let note = send(
            &core,
            &by_owner,
            &project,
            to(&external),
            "Not about a task",
        )
        .unwrap();
        drop(db);
        let core = restart(core);
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;

        // The task condition carries that task's unread notice and nothing else.
        let started = Instant::now();
        let result = answer(
            &core,
            &external,
            json!([{"kind":"task","task_id":task},{"kind":"task","task_id":task}]),
            60_000,
        )
        .await;
        assert!(started.elapsed() < SECOND);
        assert_eq!(result.state, EventWaitResultState::Met);
        assert_eq!(result.met.len(), 2, "{:?}", result.met);
        assert_eq!(result.messages.len(), 1, "{:?}", result.messages);
        assert_eq!(result.messages[0].task_id.as_deref(), task.as_str());

        let started = Instant::now();
        let result = answer(&core, &external, json!([{"kind":"mail"}]), 60_000).await;
        assert!(started.elapsed() < SECOND);
        assert_eq!(result.state, EventWaitResultState::Met);
        assert_eq!(result.messages.len(), 1, "{:?}", result.messages);
        assert_eq!(result.messages[0].id, note["id"].as_str().unwrap());

        // Delivered to it now, so no longer unread and no longer queued.
        let started = Instant::now();
        let result = answer(
            &core,
            &by_owner,
            json!([{"kind":"delivered","message_id":note["id"]}]),
            60_000,
        )
        .await;
        assert!(started.elapsed() < SECOND);
        assert_eq!(result.met[0].message.as_ref().unwrap().id, result_id(&note));
        let result = answer(&core, &external, json!([{"kind":"mail"}]), 0).await;
        assert_eq!(result.state, EventWaitResultState::Timeout);
    });
}

fn result_id(message: &Value) -> String {
    message["id"].as_str().unwrap().into()
}

#[test]
fn a_condition_that_comes_true_answers_within_a_second() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let lead = running_role(&db, &project, "developer", "lead");
        let pm = running_role(&db, &project, "planner", "pm");
        let by_owner = Caller::Owner;

        let (wait, connection) = begin(&core, &lead, json!([{"kind":"mail"}]), 60_000).unwrap();
        let (result, sent) = tokio::join!(wait.finish(connection), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let sent = Instant::now();
            send(&core, &pm, &project, to(&lead), "Now").unwrap();
            sent
        });
        assert!(sent.elapsed() < SECOND);
        assert_eq!(result.unwrap().0.messages[0].text, "Now");

        let note = send(&core, &pm, &project, to(&lead), "Did it arrive").unwrap();
        let (wait, connection) = begin(
            &core,
            &pm,
            json!([{"kind":"delivered","message_id":note["id"]}]),
            60_000,
        )
        .unwrap();
        let (result, read) = tokio::join!(wait.finish(connection), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let read = Instant::now();
            inbox(&core, &lead);
            read
        });
        assert!(read.elapsed() < SECOND);
        assert_eq!(result.unwrap().0.state, EventWaitResultState::Met);

        let task = call(
            &core,
            &by_owner,
            "task.create",
            json!({"project_id":project,"title":"Work","kind":"routine"}),
        )
        .unwrap()["task"]["id"]
            .clone();
        let (wait, connection) = begin(
            &core,
            &lead,
            json!([{"kind":"task","task_id":task}]),
            60_000,
        )
        .unwrap();
        let (result, dispatched) = tokio::join!(wait.finish(connection), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let dispatched = Instant::now();
            call(
                &core,
                &by_owner,
                "task.dispatch",
                json!({"task_id":task,"to":to(&lead),"purpose":"lead"}),
            )
            .unwrap();
            dispatched
        });
        assert!(dispatched.elapsed() < SECOND);
        assert_eq!(result.unwrap().0.state, EventWaitResultState::Met);
    });
}

#[test]
fn one_main_wait_and_eight_beside_it_and_a_deadline() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let lead = running_role(&db, &project, "developer", "lead");
        let pm = running_role(&db, &project, "planner", "pm");
        let note = send(&core, &lead, &project, to(&pm), "Unread").unwrap();
        let delivered = json!([{"kind":"delivered","message_id":note["id"]}]);

        let started = Instant::now();
        let result = answer(&core, &lead, json!([{"kind":"mail"}]), 300).await;
        assert_eq!(result.state, EventWaitResultState::Timeout);
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert!(result.met.is_empty() && result.messages.is_empty());

        let (first, first_connection) =
            begin(&core, &lead, json!([{"kind":"mail"}]), 60_000).unwrap();
        // A side wait replaces nothing and takes no mail.
        let sides: Vec<_> = (0..8)
            .map(|_| begin(&core, &lead, delivered.clone(), 60_000).unwrap())
            .collect();
        let Err(ninth) = begin(&core, &lead, delivered.clone(), 60_000) else {
            panic!("a ninth side wait was taken")
        };
        assert_eq!(ninth.code, ErrorCode::TooManyRequests);
        let (second, second_connection) =
            begin(&core, &lead, json!([{"kind":"mail"}]), 300).unwrap();
        let (replaced, _) = timeout(BOUND, first.finish(first_connection))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(replaced.state, EventWaitResultState::Replaced);
        let (ended, _) = second.finish(second_connection).await.unwrap();
        assert_eq!(ended.state, EventWaitResultState::Timeout);
        drop(sides);
        answer(&core, &lead, delivered, 0).await;
    });
}

#[test]
fn the_two_hundred_and_fifty_seventh_wait_is_refused() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let note = send(&core, &pm, &project, json!({"kind":"owner"}), "Unread").unwrap();
        let delivered = json!([{"kind":"delivered","message_id":note["id"]}]);
        let open: Vec<_> = (0..256)
            .map(|_| begin(&core, &Caller::Owner, delivered.clone(), 60_000).unwrap())
            .collect();
        let Err(refused) = begin(&core, &Caller::Owner, delivered.clone(), 60_000) else {
            panic!("a 257th wait was taken")
        };
        assert_eq!(refused.code, ErrorCode::TooManyRequests);
        drop(open);
        begin(&core, &Caller::Owner, delivered, 0).unwrap();
    });
}

#[test]
fn an_ordered_stop_answers_a_waiting_call_at_once_and_does_not_wait_for_it() {
    run(async {
        let core = Core::start();
        let mut owner = core.endpoint_owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let note = send(&core, &pm, &project, json!({"kind":"owner"}), "Unread").unwrap();
        owner.send(json!({"t":"req","id":900,"op":"event.wait","args":{
            "for":[{"kind":"delivered","message_id":note["id"]}],"wait_ms":60_000
        }}));
        // A later request is answered while that one waits.
        owner.request("core.status", json!({}), None).await;
        // The stop drains requests, and an open wait is none of them.
        timeout(SECOND, async {
            while core.service.active_requests.try_write().is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("an open wait holds a request guard");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let lifetime = core.running.lifetime.clone();
        drop(core.service);
        let started = Instant::now();
        let stop = tokio::task::spawn_blocking(move || lifetime.stop(BOUND));
        let waited = loop {
            let message = owner.read().await;
            if message["id"] == 900 {
                break message;
            }
        };
        // Sooner than the core's drain of requests would give up on it.
        assert!(started.elapsed() < SECOND);
        assert_eq!(waited["error"]["code"], "shutting_down", "{waited}");
        assert_eq!(stop.await.unwrap().unwrap(), Stopped::Graceful);
    });
}

#[test]
fn a_time_that_has_not_come_is_refused_from_a_role_and_not_from_the_owner() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let lead = running_role(&db, &project, "developer", "lead");
        let later = chrono::Local::now() + chrono::Duration::hours(2);
        let text = format!("merged at {}", later.format("%H:%M"));
        let error = send(&core, &pm, &project, to(&lead), &text).unwrap_err();
        assert_eq!(error.code, ErrorCode::FutureTime);
        assert!(!error.admitted);
        assert_eq!(error.details["pointer"], "/args/text");
        assert!(error.details.contains_key("time") && error.details.contains_key("stamp"));
        let clock = later.format("%H:%M");
        let text_with_quote = format!("See this.\n«лог» Влил в {clock}");
        let located = send(&core, &pm, &project, to(&lead), &text_with_quote).unwrap_err();
        assert_eq!(located.code, ErrorCode::FutureTime);
        assert_eq!(located.details["pointer"], "/args/text");
        assert_eq!(located.details["line"], 2);
        assert_eq!(located.details["column"], 14);
        assert!(located.message.contains("/args/text, line 2, column 14"));
        assert!(located.message.contains(&format!("Deadline {clock}")));
        assert!(located.message.contains(&format!("Срок {clock}")));
        assert!(inbox(&core, &lead).is_empty());
        send(&core, &Caller::Owner, &project, to(&lead), &text).unwrap();
    });
}

#[test]
fn both_deadline_rewrites_in_the_refusal_can_be_sent() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let lead = running_role(&db, &project, "developer", "lead");
        let later = chrono::Local::now() + chrono::Duration::hours(2);
        let zone = chrono::FixedOffset::east_opt(7 * 3600).unwrap();
        for clock in [
            later.format("%H:%M").to_string(),
            later
                .with_timezone(&zone)
                .format("%Y-%m-%d %H:%M:%S %:z")
                .to_string(),
        ] {
            let refused = send(
                &core,
                &pm,
                &project,
                to(&lead),
                &format!("Finished at {clock}"),
            )
            .unwrap_err();
            assert_eq!(refused.code, ErrorCode::FutureTime);
            let rewrites: Vec<_> = refused.message.split('"').skip(1).step_by(2).collect();
            assert_eq!(
                rewrites,
                [
                    format!("Deadline {clock}"),
                    format!("Срок {clock}").to_string()
                ]
            );
            for rewrite in rewrites {
                let delivered = send(&core, &pm, &project, to(&lead), rewrite).unwrap();
                assert_eq!(delivered["text"], rewrite);
            }
        }
    });
}

#[test]
fn a_generation_with_an_open_wait_has_not_ended_and_its_quiet_time_starts_after_it() {
    use crate::{
        agents::claude::Generation,
        tasks::ended::{Activity, observe},
        wire::agents::{
            AccountClient, AdapterBinding, AdapterSession, AdapterSessionMode, AdapterState,
            AdapterVerification,
        },
    };

    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let lead = running_role(&db, &project, "developer", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        let task = call(
            &core,
            &lead,
            "task.create",
            json!({"project_id":project,"title":"Work","kind":"routine"}),
        )
        .unwrap()["task"]["id"]
            .clone();
        call(
            &core,
            &lead,
            "task.dispatch",
            json!({"task_id":task,"to":to(&worker),"purpose":"work"}),
        )
        .unwrap();
        let Caller::Role {
            role_id,
            terminal_id,
            ..
        } = &worker
        else {
            unreachable!("a role")
        };
        let clock = now() + 100;
        let stamp = crate::supervisor::timestamp(clock);
        let adapter = Generation::new_unbound(
            AdapterBinding {
                role_id: role_id.clone(),
                client: AccountClient::ClaudeCode,
                session_mode: AdapterSessionMode::New,
                model: None,
                effort: None,
                session: AdapterSession {
                    client: AccountClient::ClaudeCode,
                    id: None,
                    bound_by: None,
                    verification: AdapterVerification::Pending,
                    resumable: false,
                    bound_at: None,
                },
                state: AdapterState::WaitingInput,
                state_since: stamp.clone(),
                idle_confirmed_at: Some(stamp),
                limit: None,
                last_error: None,
                usage: None,
                notes: Vec::new(),
                gate_stop: None,
                profile: None,
            },
            1,
            core.root.path().into(),
        );
        let idle = Activity {
            latest: Some(clock),
            confirmed_idle: true,
            turn_report: false,
            waiting: false,
        };
        let shared = core.service.store_handle().unwrap();
        let ended = |at| {
            let mut store = shared.lock().unwrap();
            observe(&core.service, &mut store, terminal_id, &adapter, &idle, at).unwrap();
            store
                .task_assignments(task.as_str().unwrap())
                .unwrap()
                .into_iter()
                .find(|assignment| assignment.holder == caller_holder(&worker).unwrap())
                .unwrap()
                .worker_ended
        };
        let open = begin(&core, &worker, json!([{"kind":"mail"}]), 60_000).unwrap();
        assert!(ended(clock + 300_000).is_none(), "it waits on purpose");
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(open);
        assert!(
            ended(clock + 300_000).is_none(),
            "quiet only since the wait"
        );
        assert!(ended(now() + 300_000).is_some());
    });
}

struct WorkerRelaunch {
    lead: Caller,
    worker: Caller,
    task: String,
    assignment: String,
    terminal: String,
    adapter: crate::agents::claude::Generation,
    predecessor: wait::EventWait,
    started: Millis,
}

impl WorkerRelaunch {
    fn with_open_wait(core: &Core) -> Self {
        use crate::wire::agents::{
            AccountClient, AdapterBinding, AdapterSession, AdapterSessionMode, AdapterState,
            AdapterVerification,
        };
        use crate::wire::tasks::TaskEventDataCause;

        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let lead = running_role(&db, &project, "developer", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        let Caller::Role { terminal_id, .. } = &worker else {
            unreachable!("a role");
        };
        let task = call(
            core,
            &lead,
            "task.create",
            json!({"project_id":project,"title":"Work","kind":"routine"}),
        )
        .unwrap()["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let assignment = call(
            core,
            &lead,
            "task.dispatch",
            json!({"task_id":task,"to":to(&worker),"purpose":"work"}),
        )
        .unwrap()["assignment_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let note = send(core, &worker, &project, to(&lead), "Queued until read").unwrap();
        assert_eq!(note["delivery"]["state"], "queued");
        let (predecessor, connection) = begin(
            core,
            &worker,
            json!([{"kind":"delivered","message_id":note["id"]}]),
            60_000,
        )
        .unwrap();

        // Revocation closes the outbox before the event wait polls again.
        core.service.hub.close(connection, Fault::CapabilityRevoked);
        assert!(!core.service.hub.is_open(connection));
        let started = now();
        let shared = core.service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let role = store.role(role_id(&worker)).unwrap().unwrap();
        let mut row = store.terminal(terminal_id).unwrap().unwrap();
        row.generation += 1;
        row.updated_at = started;
        let changes = crate::tasks::ended::generation_changes(
            &store,
            &role,
            &row,
            TaskEventDataCause::Restart,
        )
        .unwrap();
        let [(record, mutation)] = changes.as_slice() else {
            panic!("one assignment follows the successor");
        };
        store
            .apply(&[
                Change::PutTerminal(&row),
                Change::MutateTask(record, mutation),
            ])
            .unwrap();
        let adapter = crate::agents::claude::Generation::new_unbound(
            AdapterBinding {
                role_id: role.id,
                client: AccountClient::ClaudeCode,
                session_mode: AdapterSessionMode::New,
                model: None,
                effort: None,
                session: AdapterSession {
                    client: AccountClient::ClaudeCode,
                    id: None,
                    bound_by: None,
                    verification: AdapterVerification::Pending,
                    resumable: false,
                    bound_at: None,
                },
                state: AdapterState::Running,
                state_since: crate::supervisor::timestamp(started),
                idle_confirmed_at: None,
                limit: None,
                last_error: None,
                usage: None,
                notes: Vec::new(),
                gate_stop: None,
                profile: None,
            },
            row.generation,
            core.root.path().into(),
        );
        Self {
            lead,
            worker: at_generation(&worker, row.generation),
            task,
            assignment,
            terminal: row.id,
            adapter,
            predecessor,
            started,
        }
    }

    fn observe(
        &self,
        core: &Core,
        latest: Millis,
        at: Millis,
    ) -> Option<crate::wire::tasks::TaskWorkerEnded> {
        use crate::wire::tasks::TaskAssignmentState;

        let shared = core.service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        crate::tasks::ended::observe(
            &core.service,
            &mut store,
            &self.terminal,
            &self.adapter,
            &crate::tasks::ended::Activity {
                latest: Some(latest),
                confirmed_idle: false,
                turn_report: false,
                waiting: false,
            },
            at,
        )
        .unwrap();
        let task = store
            .task(&TaskRef::Id {
                task_id: self.task.clone(),
            })
            .unwrap()
            .unwrap();
        assert_eq!(task.summary.holder.unwrap().assignment_id, self.assignment);
        let assignment = store
            .task_assignments(&self.task)
            .unwrap()
            .into_iter()
            .find(|assignment| assignment.id == self.assignment)
            .unwrap();
        assert_eq!(assignment.holder, caller_holder(&self.worker).unwrap());
        assert_eq!(assignment.state, TaskAssignmentState::Open);
        assert!(assignment.end.is_none());
        let [predecessor, successor] = assignment.generations.as_slice() else {
            panic!("the assignment has both generations");
        };
        assert!(predecessor.ended_at.is_some());
        assert_eq!(successor.generation, self.adapter.generation);
        assert!(successor.ended_at.is_none());
        assignment.worker_ended
    }

    /// The warning that stands now.
    fn warned(&self, core: &Core) -> Option<crate::wire::tasks::TaskWorkerWarning> {
        core.service.warnings.standing(&self.assignment)
    }

    fn assert_one_warning(&self, core: &Core) -> String {
        use crate::wire::tasks::{TaskEventKind, TaskNoticeEvent};

        let told = (TaskEventKind::WorkerWarned, TaskNoticeEvent::WorkerWarning);
        self.assert_notice(core, told, "silent").1
    }

    fn assert_worker_notice(&self, core: &Core, result: &str) -> (u64, String) {
        use crate::wire::tasks::{TaskEventKind, TaskNoticeEvent};

        let told = (TaskEventKind::WorkerEnded, TaskNoticeEvent::WorkerStopped);
        self.assert_notice(core, told, result)
    }

    fn assert_notice(
        &self,
        core: &Core,
        (kind, event): (
            crate::wire::tasks::TaskEventKind,
            crate::wire::tasks::TaskNoticeEvent,
        ),
        result: &str,
    ) -> (u64, String) {
        use crate::wire::tasks::{TaskEventKind, TaskEventsArgs, TaskMailbox};

        let shared = core.service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        let page = store
            .task_events(&TaskEventsArgs {
                task_id: self.task.clone(),
                before_n: None,
                limit: None,
            })
            .unwrap();
        assert!(page.next.is_none());
        assert!(
            !page
                .events
                .iter()
                .any(|event| event.kind == TaskEventKind::Returned)
        );
        let mut incidents = page.events.iter().filter(|event| event.kind == kind);
        let incident = incidents.next().expect("one stored incident");
        assert!(incidents.next().is_none());
        assert_eq!(
            incident.data.assignment_id.as_deref(),
            Some(self.assignment.as_str())
        );
        let notices = store.task_notices(&self.task, incident.n).unwrap();
        let [message] = &*notices else {
            panic!("one dispatcher notice");
        };
        assert_eq!(
            message.to,
            TaskMailbox::Role {
                role_id: role_id(&self.lead).to_owned()
            }
        );
        let notice = message.notice.as_ref().unwrap();
        assert_eq!(notice.event, event);
        assert_eq!(
            notice.assignment_id.as_deref(),
            Some(self.assignment.as_str())
        );
        assert_eq!(notice.result.as_deref(), Some(result));
        (incident.n, message.id.clone())
    }
}

#[test]
fn successor_waits_set_the_quiet_boundary_even_with_a_predecessor_wait_open() {
    use crate::wire::{
        control::{ControlCondition, ControlWatch, WaitArgs},
        tasks::{TaskNoticeEvent, TaskWorkerWarningKind},
    };

    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let mut case = WorkerRelaunch::with_open_wait(&core);
        let Caller::Role {
            terminal_id: lead_terminal,
            ..
        } = &case.lead
        else {
            unreachable!("a role");
        };
        let watch = |terminal_id: &str, caller: &Caller| {
            crate::pty::TerminalWait::prepare(
                &core.service,
                &WaitArgs {
                    watch: vec![ControlWatch {
                        terminal_id: terminal_id.into(),
                        generation: None,
                        after: None,
                    }],
                    until: vec![ControlCondition::Ended],
                    wait_ms: 60_000,
                },
                caller,
            )
            .unwrap()
        };
        let current_terminal = watch(lead_terminal, &case.worker);
        let foreign_terminal = watch(&case.terminal, &case.lead);
        let quiet = core.service.worker_ended_quiet_ms;
        let started = case.started;
        assert!(case.observe(&core, started, started + quiet).is_none());
        let (mut current_event, _) =
            begin(&core, &case.worker, json!([{"kind":"mail"}]), 60_000).unwrap();
        drop(current_terminal);
        assert!(case.observe(&core, started, started + quiet).is_none());
        let last_drop = started + quiet + 1;
        current_event.leave(|| last_drop);
        // Nothing proves an end: five minutes are no stop, and thirty give one warning.
        let due = last_drop + crate::tasks::warnings::SILENT;
        for at in [last_drop + quiet, due - 1] {
            assert!(case.observe(&core, started, at).is_none());
            assert_eq!(case.warned(&core), None);
        }
        assert!(case.observe(&core, started, due).is_none());
        let warning = case.warned(&core).expect("the successor is silent");
        assert_eq!(warning.kind, TaskWorkerWarningKind::Silent);
        assert_eq!(warning.since, crate::supervisor::timestamp(last_drop));
        assert_eq!(warning.at, crate::supervisor::timestamp(due));
        assert!(case.observe(&core, started, due).is_none());
        assert_eq!(case.warned(&core), Some(warning.clone()));

        let waits = &core.service.mail.waits;
        assert!(waits.open_for_role(role_id(&case.worker)));
        case.predecessor.leave(|| due + 1);
        assert!(!waits.open_for_role(role_id(&case.worker)));
        assert!(waits.open_for_role(role_id(&case.lead)));
        assert!(case.observe(&core, started, due + 1).is_none());
        assert_eq!(case.warned(&core), Some(warning));
        assert!(case.observe(&core, due + 2, due + 2).is_none());
        assert_eq!(case.warned(&core), None, "it goes on");
        let notice_id = case.assert_one_warning(&core);
        let delivered = answer(
            &core,
            &case.lead,
            json!([{"kind":"task","task_id":case.task}]),
            0,
        )
        .await;
        assert_eq!(delivered.state, EventWaitResultState::Met);
        let notices: Vec<_> = delivered
            .messages
            .iter()
            .filter_map(|message| Some((&message.id, message.notice.as_ref()?.event)))
            .collect();
        assert_eq!(notices, [(&notice_id, TaskNoticeEvent::WorkerWarning)]);
        drop(foreign_terminal);
    });
}

/// Claude Code's role keeps that one open whether it works or not, and `ade` renews it every
/// minute.
#[test]
fn a_wait_for_mail_alone_neither_holds_a_silence_back_nor_starts_it_over() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let mut case = WorkerRelaunch::with_open_wait(&core);
        Connection::open(core.database())
            .unwrap()
            .execute(
                "UPDATE roles SET client = 'claude_code' WHERE id = ?1",
                [role_id(&case.worker)],
            )
            .unwrap();
        let started = case.started;
        let due = started + crate::tasks::warnings::SILENT;
        let mail = || json!([{"kind":"mail"}]);
        let (mut renewed, _) = begin(&core, &case.worker, mail(), 60_000).unwrap();
        renewed.leave(|| due - 1);
        let _open = begin(&core, &case.worker, mail(), 60_000).unwrap();
        assert!(case.observe(&core, started, due - 1).is_none());
        assert_eq!(case.warned(&core), None);
        assert!(case.observe(&core, started, due).is_none());
        let warning = case.warned(&core).expect("the wait is no sign of work");
        assert_eq!(warning.since, crate::supervisor::timestamp(started));
        case.assert_one_warning(&core);

        // Only the predecessor's wait for a delivery kept the role from being reaped.
        let waits = &core.service.mail.waits;
        assert!(waits.open_for_role(role_id(&case.worker)));
        case.predecessor.leave(|| due);
        assert!(!waits.open_for_role(role_id(&case.worker)));
    });
}

#[test]
fn a_predecessors_last_drop_does_not_start_the_successors_quiet_interval_over() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let mut case = WorkerRelaunch::with_open_wait(&core);
        let started = case.started;
        let due = started + crate::tasks::warnings::SILENT;
        case.predecessor.leave(|| started + 1);
        for at in [started + core.service.worker_ended_quiet_ms, due - 1] {
            assert!(case.observe(&core, started, at).is_none());
            assert_eq!(case.warned(&core), None);
        }
        assert!(case.observe(&core, started, due).is_none());
        assert_eq!(
            case.warned(&core).unwrap().at,
            crate::supervisor::timestamp(due)
        );
        case.assert_one_warning(&core);
    });
}

#[test]
fn a_successor_reports_a_usage_limit_before_the_predecessor_wait_drops() {
    use crate::wire::{
        agents::{AdapterLimit, AdapterLimitKind, AdapterLimitSource, AdapterState},
        tasks::{TaskWorkerEndedEvidence, TaskWorkerEndedReason},
    };

    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let mut case = WorkerRelaunch::with_open_wait(&core);
        let started = case.started;
        // Observe the successor inside the predecessor's 500 ms event-wait poll interval.
        let first_tick = started + 250;
        case.adapter.binding.state = AdapterState::AtLimit;
        case.adapter.binding.state_since = crate::supervisor::timestamp(first_tick);
        case.adapter.binding.limit = Some(AdapterLimit {
            kind: AdapterLimitKind::UsageLimit,
            resets_at: None,
            source: AdapterLimitSource::Forwarder,
        });
        let waits = &core.service.mail.waits;
        assert!(waits.open_for_role(role_id(&case.worker)));
        let marker = case
            .observe(&core, started, first_tick)
            .expect("the successor's first tick reports its usage limit");
        assert_eq!(marker.reason, TaskWorkerEndedReason::AtLimit);
        assert_eq!(marker.evidence, TaskWorkerEndedEvidence::AdapterState);
        assert_eq!(marker.at, crate::supervisor::timestamp(first_tick));
        let incident = case.assert_worker_notice(&core, "at_limit");

        assert_eq!(
            case.observe(&core, started, first_tick + 1),
            Some(marker.clone())
        );
        assert_eq!(case.assert_worker_notice(&core, "at_limit"), incident);
        assert!(waits.open_for_role(role_id(&case.worker)));

        case.predecessor.leave(|| started + 499);
        assert!(!waits.open_for_role(role_id(&case.worker)));
        assert_eq!(case.observe(&core, started, started + 500), Some(marker));
        assert_eq!(case.assert_worker_notice(&core, "at_limit"), incident);

        let delivered = answer(
            &core,
            &case.lead,
            json!([{"kind":"task","task_id":case.task}]),
            0,
        )
        .await;
        assert_eq!(delivered.state, EventWaitResultState::Met);
        let [message] = delivered.messages.as_slice() else {
            panic!("the dispatcher receives one notice");
        };
        assert_eq!(message.id, incident.1);
    });
}

/// A session with `seat` that can open a connection with the returned proof.
pub(super) fn approved_session(
    db: &Connection,
    project: &str,
    name: &str,
    seat: &str,
) -> (Caller, String) {
    // The wire carries a proof as base64.
    let proof = STANDARD.encode(format!("fixture-proof-{name}"));
    db.execute(
        "INSERT INTO control_sessions (name, project_id, seat, proof_sha256, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, 1, ?5)",
        params![
            name,
            project,
            seat,
            Sha256::digest(proof.as_bytes()).to_vec(),
            now() + 600_000
        ],
    )
    .unwrap();
    let seat = serde_json::from_value(json!(seat)).unwrap();
    let caller = Caller::Cli {
        project_id: Some(project.into()),
        seat: Some(seat),
        session: Some(name.into()),
    };
    (caller, proof)
}

/// A real connection of a command line session.
pub(super) async fn cli(core: &Core, proof: &str) -> Client {
    core.connect(
        Authentication::LocalPeer {
            pid: Some(std::process::id()),
            parent: None,
        },
        Some(json!({"scheme":"cli-approval","proof":proof})),
        &FEATURES,
    )
    .await
}

/// The client stops reading before it asks, so the answer cannot be written,
/// however soon it comes, and the core's side of the connection ends.
async fn lose(client: &mut Client, request: Value) {
    client.output.close();
    client.send(request);
    timeout(BOUND, client.input.closed()).await.unwrap();
}

#[test]
fn an_inbox_answer_that_is_not_written_delivers_nothing() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let (lead, proof) = approved_session(&db, &project, "external-lead", "lead");
        let pm = running_role(&db, &project, "planner", "pm");
        let note = send(&core, &pm, &project, to(&lead), "Read me").unwrap();
        let id = note["id"].as_str().unwrap();

        let mut client = cli(&core, &proof).await;
        let inbox = json!({"t":"req","id":1,"op":"mail.inbox","args":{}});
        lose(&mut client, inbox).await;
        assert_delivery(&core, id, "queued", 0);

        // It connects again and gets the message.
        let mut client = cli(&core, &proof).await;
        let response = client.request("mail.inbox", json!({}), None).await;
        let message = &response["result"]["messages"][0];
        assert_eq!(message["id"], id, "{response}");
        assert_eq!(message["delivery"]["state"], "delivered", "{response}");
        assert_eq!(message["delivery"]["deliveries"], 1, "{response}");
        // Recorded before the core reads the next request of that connection.
        client.request("core.status", json!({}), None).await;
        assert_delivery(&core, id, "delivered", 1);
    });
}

#[test]
fn a_notice_whose_wait_answer_is_lost_comes_again() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let (_, proof) = approved_session(&db, &project, "external-lead", "lead");
        let wait = json!({"t":"req","id":100,"op":"event.wait",
            "args":{"for":[{"kind":"mail"}],"wait_ms":60_000}});

        let mut client = cli(&core, &proof).await;
        client.send(wait);
        // Answered while the wait is open.
        client.request("core.status", json!({}), None).await;
        client.output.close();
        // The only lead gets the owner's new task, with a notice.
        call(
            &core,
            &Caller::Owner,
            "task.create",
            json!({"project_id":project,"title":"Work","kind":"routine"}),
        )
        .unwrap();
        timeout(BOUND, client.input.closed()).await.unwrap();
        let id: String = db
            .query_row("SELECT id FROM messages WHERE kind = 'notice'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_delivery(&core, &id, "queued", 0);

        let mut client = cli(&core, &proof).await;
        let response = client
            .request(
                "event.wait",
                json!({"for":[{"kind":"mail"}],"wait_ms":0}),
                None,
            )
            .await;
        assert_eq!(response["result"]["state"], "met", "{response}");
        assert_eq!(response["result"]["messages"][0]["id"], id, "{response}");
        client.request("core.status", json!({}), None).await;
        assert_delivery(&core, &id, "acked", 1);
    });
}

/// A carrier that hands the answer of request 100 to the client and then
/// waits: that write is not over, so the core has recorded nothing of it.
struct Slow {
    receive: mpsc::UnboundedReceiver<Value>,
    send: mpsc::UnboundedSender<Value>,
    release: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl Carrier for Slow {
    async fn receive(&mut self, _limit: u64) -> Receive {
        self.receive
            .recv()
            .await
            .map_or(Receive::End, |message| Receive::Text(message.to_string()))
    }

    async fn send(&mut self, text: &str) -> std::io::Result<()> {
        let frame: Value = serde_json::from_str(text).unwrap();
        let held = frame["id"] == 100;
        self.send
            .send(frame)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        if held && let Some(release) = self.release.take() {
            let _ = release.await;
        }
        Ok(())
    }

    async fn send_binary(&mut self, _data: &[u8]) -> std::io::Result<()> {
        panic!("task operations do not use binary frames")
    }

    async fn close(&mut self, _fault: Fault) {}
}

/// `cli` over a `Slow` carrier, with what ends the held write.
async fn slow_cli(core: &Core, proof: &str) -> (Client, tokio::sync::oneshot::Sender<()>) {
    let (input, receive) = mpsc::unbounded_channel();
    let (send, output) = mpsc::unbounded_channel();
    let (release, held) = tokio::sync::oneshot::channel();
    let mut client = Client {
        input,
        output,
        welcome: Value::Null,
        id: 0,
    };
    client.send(json!({"t":"hello","protocol":{"versions":[1]},
        "client":{"name":"tasks-test","version":"1"},"features":FEATURES,
        "auth":{"scheme":"cli-approval","proof":proof}}));
    let carrier = Slow {
        receive,
        send,
        release: Some(held),
    };
    let auth = Authentication::LocalPeer {
        pid: Some(std::process::id()),
        parent: None,
    };
    core.spawn(ipc::connection(core.service.clone(), carrier, auth, BOUND));
    client.welcome = client.read().await;
    assert_eq!(client.welcome["t"], "welcome");
    (client, release)
}

#[test]
fn a_notice_in_an_answer_being_written_is_not_read_a_second_time() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let (_, proof) = approved_session(&db, &project, "external-lead", "lead");

        // The lead's standing wait takes the notice of the owner's new task.
        let (mut waiting, release) = slow_cli(&core, &proof).await;
        waiting.send(json!({"t":"req","id":100,"op":"event.wait",
            "args":{"for":[{"kind":"mail"}],"wait_ms":60_000}}));
        call(
            &core,
            &Caller::Owner,
            "task.create",
            json!({"project_id":project,"title":"Work","kind":"routine"}),
        )
        .unwrap();
        let first = waiting.read().await;
        let id = first["result"]["messages"][0]["id"]
            .as_str()
            .expect("the wait carries the notice");

        // While that answer is being written, the mailbox is read again.
        let mut other = cli(&core, &proof).await;
        let inbox = other.request("mail.inbox", json!({}), None).await;
        assert_eq!(inbox["result"], json!({"messages":[],"more":0}), "{inbox}");
        let wait = other
            .request(
                "event.wait",
                json!({"for":[{"kind":"mail"}],"wait_ms":0}),
                None,
            )
            .await;
        assert_eq!(wait["result"]["state"], "timeout", "{wait}");
        assert_delivery(&core, id, "queued", 0);

        release.send(()).unwrap();
        waiting.request("core.status", json!({}), None).await;
        assert_delivery(&core, id, "acked", 1);
        let inbox = other.request("mail.inbox", json!({}), None).await;
        assert_eq!(inbox["result"]["messages"], json!([]), "{inbox}");
    });
}

/// ADE-655: the client is ahead of the record of what its wait brought.
#[test]
fn a_note_in_an_answer_being_written_is_in_the_inbox_and_in_no_other_wait() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let (lead, proof) = approved_session(&db, &project, "external-lead", "lead");
        let pm = running_role(&db, &project, "planner", "pm");
        let notes = ["Read me", "And me"].map(|text| {
            let note = send(&core, &pm, &project, to(&lead), text).unwrap();
            note["id"].as_str().unwrap().to_owned()
        });
        let ids = |answer: &Value| -> Vec<Value> {
            let messages = answer["result"]["messages"].as_array().unwrap();
            messages.iter().map(|one| one["id"].clone()).collect()
        };

        let (mut waiting, release) = slow_cli(&core, &proof).await;
        waiting.send(json!({"t":"req","id":100,"op":"event.wait",
            "args":{"for":[{"kind":"mail"}],"wait_ms":60_000}}));
        let first = waiting.read().await;
        assert_eq!(ids(&first), notes, "{first}");
        for note in &notes {
            assert_delivery(&core, note, "queued", 0);
        }

        // That answer is still being written.
        let mut other = cli(&core, &proof).await;
        let wait = json!({"for":[{"kind":"mail"}],"wait_ms":0});
        let second = other.request("event.wait", wait, None).await;
        assert_eq!(second["result"]["state"], "timeout", "{second}");
        let inbox = other.request("mail.inbox", json!({}), None).await;
        assert_eq!(ids(&inbox), notes, "{inbox}");
        assert_eq!(inbox["result"]["more"], 0, "{inbox}");
        let ack = json!({"message_ids":[notes[0]]});
        let acked = other.request("mail.ack", ack, None).await;
        assert_eq!(acked["ok"], true, "{acked}");

        // The record of the wait changes nothing and counts nothing twice.
        release.send(()).unwrap();
        waiting.request("core.status", json!({}), None).await;
        assert_delivery(&core, &notes[0], "acked", 1);
        assert_delivery(&core, &notes[1], "delivered", 1);
    });
}

#[test]
fn an_inbox_beside_a_pending_wait_takes_nothing_from_it() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let lead = running_role(&db, &project, "developer", "lead");
        let pm = running_role(&db, &project, "planner", "pm");
        let note = send(&core, &pm, &project, to(&lead), "Read me").unwrap();
        let id = note["id"].as_str().unwrap();
        let targets = json!([{"kind":"mail"}]);

        let (wait, connection) = begin(&core, &lead, targets.clone(), 0).unwrap();
        let (brought, pending) = wait.finish(connection).await.unwrap();
        assert_eq!(brought.messages[0].id, id);
        // An inbox answer that is thrown away.
        let args = serde_json::from_value(json!({})).unwrap();
        let shared = core.service.store_handle().unwrap();
        let (shown, unwritten) =
            mail::inbox(&core.service, &shared.lock().unwrap(), &lead, &args).unwrap();
        assert_eq!(shown.messages.len(), 1, "{shown:?}");
        assert_eq!(shown.messages[0].id, id);
        drop(unwritten);

        // Its end leaves the note with the wait.
        let other = answer(&core, &lead, targets.clone(), 0).await;
        assert!(other.messages.is_empty(), "{other:?}");
        assert_delivery(&core, id, "queued", 0);
        // The wait's answer is lost as well: the next one brings the note.
        drop(pending);
        let next = answer(&core, &lead, targets, 0).await;
        assert_eq!(next.messages[0].id, id);
        assert_delivery(&core, id, "delivered", 1);
    });
}

#[derive(Default)]
struct Traced(std::sync::Mutex<Vec<String>>);

impl TraceSink for Traced {
    fn event(&self, event: &TraceEvent) {
        self.0.lock().unwrap().push(format!("{event:?}"));
    }
}

#[test]
fn a_pm_sessions_question_reaches_the_owners_notification_under_its_name() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        drop(owner);
        let traced = Arc::new(Traced::default());
        let core = restart_with(core, vec![traced.clone()]);
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let db = Connection::open(core.database()).unwrap();
        let (pm, _) = approved_session(&db, &project, "external-pm", "pm");
        let question = call(
            &core,
            &pm,
            "mail.send",
            json!({"project_id":project,"to":{"kind":"owner"},"kind":"question","text":"Which one?"}),
        )
        .unwrap();
        let events = traced.0.lock().unwrap().join("\n");
        assert!(events.contains("notifications.owner_question"), "{events}");
        assert!(!events.contains("notifications.question_unreadable"));
        // Named by the session, with no tab to link to.
        let shared = core.service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        let from = store
            .mail(question["message"]["id"].as_str().unwrap())
            .unwrap()
            .unwrap()
            .from;
        assert_eq!(
            mail::asker(&store, &from),
            Some(("external-pm".to_owned(), None))
        );
    });
}

#[test]
fn the_notice_for_a_question_names_the_role_as_it_is_displayed() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        drop(owner);
        let traced = Arc::new(Traced::default());
        let core = restart_with(core, vec![traced.clone()]);
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;

        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        db.execute(
            "UPDATE roles SET title = ?1, legacy_title = ?2 WHERE id = ?3",
            ("ПМ", "PM", role_id(&pm)),
        )
        .unwrap();
        let posted = call(
            &core,
            &pm,
            "mail.send",
            json!({"project_id":project,"to":{"kind":"owner"},"kind":"question","text":"Which option?"}),
        )
        .unwrap();
        let events = traced.0.lock().unwrap().join("\n");
        assert!(events.contains("notifications.owner_question"), "{events}");
        assert!(!events.contains("notifications.question_unreadable"));
        let from = serde_json::from_value(posted["message"]["from"].clone()).unwrap();
        let store = core.service.store_handle().unwrap();
        let name = mail::asker(&store.lock().unwrap(), &from).map(|(name, _)| name);
        assert_eq!(name.as_deref(), Some("PM"));
    });
}
