#[allow(dead_code)]
mod service_helpers;

use std::{fs, path::Path};

use ade_core::{
    store::{Change, ProjectRecord, Store},
    wire::{
        RequestDecoder,
        owner_pages::OPS,
        projects::{ProjectOrigin, ProjectState},
    },
};
use ade_platform::fake::{FakeConfig, platform};
use base64::{Engine, engine::general_purpose::STANDARD};
use boon::{Compiler, Schemas, SchemeUrlLoader};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use uuid::Uuid;

#[test]
fn owner_pages_examples_match_schema_and_request_decoder() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/core-ipc");
    let mut compiler = Compiler::new();
    compiler.use_loader(Box::new(SchemeUrlLoader::new()));
    for file in fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().ends_with(".schema.json"))
        .chain([root.join("planned/owner-pages.schema.json")])
    {
        let schema: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        let id = schema["$id"].as_str().unwrap().to_owned();
        compiler.add_resource(&id, schema).unwrap();
    }
    let mut schemas = Schemas::new();
    let cases: Value = serde_json::from_str(include_str!(
        "../../../contracts/core-ipc/planned/owner-pages.examples.json"
    ))
    .unwrap();
    let decoder = RequestDecoder::new().unwrap();
    let mut requests = std::collections::HashSet::new();
    for case in cases["cases"].as_array().unwrap() {
        let url = format!(
            "https://ade.invalid/core-ipc/v1/{}",
            case["ref"].as_str().unwrap()
        );
        let schema = compiler.compile(&url, &mut schemas).unwrap();
        let expected = case["valid"].as_bool().unwrap();
        let message = &case["message"];
        assert_eq!(
            schemas.validate(message, schema).is_ok(),
            expected,
            "{}",
            case["name"]
        );
        if let Some(op) = message["op"].as_str().filter(|op| OPS.contains(op)) {
            assert_eq!(
                decoder.decode(message.clone()).is_ok(),
                expected,
                "{}",
                case["name"]
            );
            if expected {
                requests.insert(op);
            }
        }
    }
    assert_eq!(requests.len(), OPS.len());
}

#[test]
fn legacy_sources_import_independently_and_keep_bytes_and_chain() {
    let dir = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(dir.path())).unwrap();
    let project = Uuid::now_v7().to_string();
    let other = Uuid::now_v7().to_string();
    let repo = dir.path().join("reverie");
    let folder = repo.join("cards");
    let card = folder.join("review-one");
    fs::create_dir_all(&card).unwrap();
    let image = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mNI3rMcAANMAcfboPG9AAAAAElFTkSuQmCC").unwrap();
    fs::write(card.join("preview.png"), &image).unwrap();
    fs::write(card.join("card.json"), json!({
        "schema":"team-proposal/1","stage":"review","round":3,"title":"Release checklist",
        "by":"Release lead","area":"release","reviewSince":"2026-12-18T10:30:00+01:00",
        "problem":"Two checklists","proposal":"Share the checklist","evidence":"Release records",
        "cost":"One review","risks":"None recorded","links":[],
        "media":[{"file":"preview.png","label":"Phone view","view":"phone","before":true}]
    }).to_string()).unwrap();
    let journal = repo.join("records.ndjson");
    let records = [
        json!({"id":"d-withdraw","replaces":"d-replace","withdrawn":true,
               "title":"Withdraw the label","quote":"Remove the label","date":"2026-12-18","area":"Release"}),
        json!({"id":"d-start","title":"Start the label","quote":"Add a label","at":"2026-12-16T23:3x","area":"Release"}),
        json!({"id":"d-replace","replaces":"d-start","title":"Change the label",
               "quote":"Use a shorter label","at":"2026-12-17T01:30:00+01:00","topics":["Release"]}),
    ].iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
    fs::write(&journal, &records).unwrap();
    {
        let paths = platform.paths.as_ref();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        for (id, path, key) in [
            (&project, repo, "reverie"),
            (&other, dir.path().join("other"), "other"),
        ] {
            let common_dir = path.join(".git");
            fs::create_dir_all(&common_dir).unwrap();
            store
                .apply(&[Change::PutProject(&ProjectRecord {
                    id: id.clone(),
                    key: key.into(),
                    name: key.into(),
                    path: path.to_string_lossy().into_owned(),
                    canonical_path: paths.canonicalize(&path).unwrap(),
                    file_id: paths.file_id(&path).unwrap(),
                    common_dir: paths.canonicalize(&common_dir).unwrap(),
                    common_dir_file_id: paths.file_id(&common_dir).unwrap(),
                    default_branch: Some("main".into()),
                    state: ProjectState::Ok,
                    origin: ProjectOrigin::Local,
                    added_at: 1,
                    updated_at: 1,
                    removed_at: None,
                })])
                .unwrap();
        }
    }
    let mut core = Core::start(platform, machine.another_instance());
    let mut old = core.connect();
    core.greet(&mut *old);
    core.wait_initialized(&mut *old);
    assert_eq!(
        core.request(
            &mut *old,
            2,
            "proposal.list",
            json!({"project_id":project,"state":"open"})
        )["error"]["code"],
        "unsupported"
    );
    drop(old);
    let mut stream = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["owner_pages"]);
    core.write(&mut *stream, &greeting);
    assert_eq!(core.read(&mut *stream)["features"], json!(["owner_pages"]));
    core.wait_initialized(&mut *stream);
    let mut id = 2;
    {
        let mut call = |op, args: Value, operation: Option<Uuid>| {
            id += 1;
            if let Some(operation) = operation {
                core.write(
                    &mut *stream,
                    &json!({"t":"req","id":id,"op":op,"args":args,"op_id":operation}),
                );
                core.read(&mut *stream)
            } else {
                core.request(&mut *stream, id, op, args)
            }
        };
        let result = |reply: Value| {
            assert_eq!(reply["ok"], true, "{reply}");
            reply["result"].clone()
        };
        let decisions = json!({"project_id":project,"decision_file":journal});
        let preview = result(call("owner_pages.import_preview", decisions.clone(), None));
        assert_eq!(preview["counts"]["decisions"], 3);
        let old_selection = json!({"project_id":project,"preview_id":preview["preview_id"]});
        fs::write(&journal, format!("{records}\n")).unwrap();
        assert_eq!(
            call(
                "owner_pages.import_confirm",
                old_selection,
                Some(Uuid::now_v7())
            )["error"]["details"]["reason"],
            "source_changed"
        );
        let preview = result(call("owner_pages.import_preview", decisions.clone(), None));
        let selection = json!({"project_id":project,"preview_id":preview["preview_id"]});
        let receipt = Some(Uuid::now_v7());
        let imported = result(call(
            "owner_pages.import_confirm",
            selection.clone(),
            receipt,
        ));
        assert_eq!(imported["imported_sources"], json!(["decisions"]));
        assert_eq!(
            result(call("owner_pages.import_confirm", selection, receipt)),
            imported
        );
        assert_eq!(
            call("owner_pages.import_preview", decisions, None)["error"]["details"]["source_kind"],
            "decisions"
        );
        let history = result(call(
            "decision.list",
            json!({
                "project_id":project,"history_of":{"legacy_id":"d-replace"}
            }),
            None,
        ));
        let ids = history["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|decision| decision["legacy_id"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["d-start", "d-replace", "d-withdraw"]);
        assert_eq!(history["decisions"][0]["date"], "2026-12-16");
        assert_eq!(history["decisions"][2]["withdrawn"], true);
        assert_eq!(
            result(call(
                "decision.list",
                json!({"project_id":project,"topic":"release"}),
                None
            ))["decisions"],
            json!([])
        );

        let proposals =
            json!({"project_id":project,"proposal_folder":folder,"no_verdict_journal":true});
        let preview = result(call("owner_pages.import_preview", proposals, None));
        assert_eq!(preview["counts"]["media_bytes"], image.len());
        let selection = json!({"project_id":project,"preview_id":preview["preview_id"]});
        let imported = result(call(
            "owner_pages.import_confirm",
            selection,
            Some(Uuid::now_v7()),
        ));
        assert_eq!(imported["imported_sources"], json!(["proposals"]));
        assert_eq!(imported["imported_media"], 1);
        fs::remove_file(card.join("preview.png")).unwrap();

        let listing = result(call(
            "proposal.list",
            json!({"project_id":project,"state":"open"}),
            None,
        ));
        let proposal = &listing["proposals"][0];
        assert_eq!(
            proposal["asked_by"],
            json!({"label":"Release lead","role_id":null})
        );
        let media = &proposal["current_round"]["media"][0];
        assert_eq!(media["before"], true);
        let mut read = json!({
            "project_id":project,"proposal_id":proposal["id"],"round":3,"media_id":media["id"],"offset":8
        });
        let part = result(call("proposal.media.read", read.clone(), None));
        assert_eq!(
            STANDARD.decode(part["data"].as_str().unwrap()).unwrap(),
            image[8..]
        );
        read["project_id"] = json!(other);
        assert_eq!(
            call("proposal.media.read", read, None)["error"]["code"],
            "not_found"
        );

        let mut answer = json!({
            "project_id":project,"proposal_id":proposal["id"],"round":3,
            "expected_verdict_revision":0,"option_id":"yes","words":"Use the checklist"
        });
        let answer_id = Some(Uuid::now_v7());
        let first = result(call("proposal.verdict", answer.clone(), answer_id));
        assert_eq!(first["proposal"]["current_round"]["verdict"]["revision"], 1);
        assert_eq!(
            call("proposal.verdict", answer.clone(), Some(Uuid::now_v7()))["error"]["details"]["reason"],
            "stale_verdict"
        );
        answer["expected_verdict_revision"] = json!(1);
        answer["option_id"] = json!("later");
        let revised = result(call("proposal.verdict", answer, Some(Uuid::now_v7())));
        assert_eq!(
            revised["proposal"]["current_round"]["verdict"]["revision"],
            2
        );
        let detail = result(call(
            "proposal.get",
            json!({"project_id":project,"proposal_id":proposal["id"]}),
            None,
        ));
        assert_eq!(detail["verdict_history"].as_array().unwrap().len(), 2);
    }
    core.stop(&mut *stream);
}
