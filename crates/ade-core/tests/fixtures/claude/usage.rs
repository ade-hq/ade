use std::{fs, io::Write};

use ade_platform::{
    Environment,
    fake::{self, FakeConfig},
};
use serde_json::json;

use ade_core::store::Store;
use ade_core::{
    claude::{LaunchAccount, LaunchPlan, LaunchRequest},
    wire::agents::{AdapterReportSource, ReportArgs},
};
use rusqlite::{Connection, params};

const ROLE: &str = "01a254bc-f780-7002-8002-5eed00000002";
const TERMINAL: &str = "01a254bc-f780-7001-8001-5eed00000001";

#[test]
fn usage_drains_old_generations_and_deduplicates_responses_across_resumes() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(&root)).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
    let db = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    let root_text = root.to_str().unwrap();
    db.execute("INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at)
        VALUES ('p','demo','Demo',?1,?1,'1:2',?1,'1:3','ok',1,1)", [root_text]).unwrap();
    db.execute(
        "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
        VALUES (?1,'p','agent','Agent','claude_code','never_started',1,1)",
        [ROLE],
    )
    .unwrap();
    db.execute("INSERT INTO terminals (id,project_id,cwd,cwd_canonical,shell_program,shell_args,env_names,cols,rows,state,generation,position,created_at,updated_at,role_id)
        VALUES (?1,'p',?2,?2,'claude','[]','[]',80,24,'running',1,0,1,1,?3)", params![TERMINAL,root_text,ROLE]).unwrap();
    let transcripts = root.join(".claude/projects/custom-project-name");
    fs::create_dir_all(&transcripts).unwrap();
    let account = LaunchAccount {
        account_id: None,
        resolved_by: "client_default",
        program: root.join("claude"),
        home: None,
        client_version: Some("2.1.341".into()),
    };
    let mut previous = None;
    for generation in 1..=4 {
        db.execute(
            "UPDATE terminals SET generation = ?2 WHERE id = ?1",
            params![TERMINAL, generation],
        )
        .unwrap();
        db.execute("INSERT INTO generations (terminal_id,n,state,boot,unit_kind,cwd_canonical,core_instance,started_at)
            VALUES (?1,?2,'running','known','unknown',?3,'instance',1)", params![TERMINAL,generation,root_text]).unwrap();
        let resume = generation % 2 == 0;
        let mut plan = LaunchPlan::build(
            LaunchRequest {
                terminal_id: TERMINAL,
                role_id: ROLE,
                generation: generation as u64,
                cwd: &root,
                owner_home: &root,
                account: &account,
                resume: if resume { previous.as_ref() } else { None },
                model: None,
                effort: None,
                prompt: None,
                title: "Agent",
                forwarder: &root.join("ade-core"),
                generation_dir: &root.join("gen"),
            },
            Environment::new(),
            10,
        )
        .unwrap();
        store.put_claude_plan(TERMINAL, &plan).unwrap();
        let id = plan.generation.binding.session.id.clone().unwrap();
        let transcript = transcripts.join(format!("{id}.jsonl"));
        let payload = json!({"session_id":id,"transcript_path":transcript,"source":if resume {"resume"} else {"startup"}});
        assert!(plan.generation.report(
            &ReportArgs {
                terminal_id: TERMINAL.into(),
                generation: generation as u64,
                source: AdapterReportSource::ClaudeHook,
                event: Some("SessionStart".into()),
                payload: payload.as_object().unwrap().clone(),
                truncated: false,
                payload_bytes: payload.to_string().len() as u64,
            },
            12
        ));
        let mut file = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&transcript)
            .unwrap();
        let row = |id, tokens| {
            let mut record: serde_json::Value =
                serde_json::from_str(include_str!("recorded-response.json")).unwrap();
            record["message"]["id"] = json!(id);
            record["message"]["usage"]["input_tokens"] = json!(tokens);
            record
        };
        // Claude repeats a response id across content blocks and can replay it on resume.
        writeln!(file, "{}", row("older-response", 10)).unwrap();
        writeln!(
            file,
            "{}",
            row(
                if resume {
                    "resume-response"
                } else {
                    "older-response"
                },
                if resume { 20 } else { 10 }
            )
        )
        .unwrap();
        file.flush().unwrap();
        if resume {
            store
                .sync_claude_usage(TERMINAL, &mut plan.generation, true)
                .unwrap();
        } else {
            // Establish the reader without advancing it, then simulate an interrupted drain.
            db.execute(
                "INSERT INTO adapter_cursors (terminal_id,generation,path,boundary,read_bytes) VALUES (?1,?2,?3,0,0)",
                params![TERMINAL, generation, transcript.to_str()],
            )
            .unwrap();
        }
        previous = Some(plan.generation.binding.session.clone());
        plan.generation.end(20);
        db.execute("UPDATE generations SET launch=json_set(launch,'$.adapter',json(?3)) WHERE terminal_id=?1 AND n=?2", params![TERMINAL,generation,serde_json::to_string(&plan.generation).unwrap()]).unwrap();
        db.execute("UPDATE generations SET state='ended',ended_at=20,end_reason='exited' WHERE terminal_id=?1 AND n=?2", params![TERMINAL,generation]).unwrap();
    }
    let mut statement = db.prepare("SELECT generation,input_tokens,cache_read_tokens,cache_write_tokens,output_tokens FROM usage_buckets ORDER BY generation").unwrap();
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<(i64, i64, i64, i64, i64)>>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            (1, 10, 4, 3, 5),
            (2, 20, 4, 3, 5),
            (3, 10, 4, 3, 5),
            (4, 20, 4, 3, 5)
        ]
    );
}
