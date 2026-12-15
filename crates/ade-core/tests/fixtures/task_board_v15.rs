use rusqlite::{Connection, params};
use serde_json::{Value, json};

pub const PROJECT: &str = "01a254bc-f780-7000-8000-5eed00000001";
pub const WORKER: &str = "01a254bc-f780-7000-8000-5eed00000002";
pub const CLOSED: &str = "01a254bc-f780-7000-8000-5eed00000003";
pub const OPEN: &str = "01a254bc-f780-7000-8000-5eed00000004";
pub const ASSIGNMENT: &str = "01a254bc-f780-7000-8000-5eed00000005";

pub fn policy() -> Value {
    json!({
        "prefix":"SHOP","target":{"branch":"main","remote":null},
        "independence":"role","max_review_rounds":3,
        "handin":{"pushed":false,"ci":{"mode":"none"}},"ci":{"mode":"none"},
        "refuse_attribution":true,"require_files_named":false
    })
}

pub fn close() -> Value {
    json!({
        "outcome":"abandoned","gate":null,"first_gate":null,"reviews":null,"verdict":null,
        "accepted":null,"serious":null,"findings":null,"rollback":null,"commits":null,"size":null,
        "worker_ended_at":null,"superseded_by":null,"note":"Duplicate request",
        "typed":[],"missing":[],"by":{"kind":"owner"},"at":"2026-01-01T00:00:03.000Z"
    })
}

pub fn populate(db: &Connection) {
    const CREATED: i64 = 1_767_225_601_000;
    const DISPATCHED: i64 = CREATED + 1000;
    const FINISHED: i64 = CREATED + 2000;
    let owner = json!({"kind":"owner"}).to_string();
    let planner = json!({"kind":"cli","session":"shop-planner"}).to_string();

    db.pragma_update(None, "foreign_keys", true).unwrap();
    db.execute(
        "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,
                               default_branch,state,added_at,updated_at,agent_mode,task_policy)
         VALUES (?1,'shop','Shop','/shop','/shop','1:1','/shop/.git','1:2','main','ok',?2,?2,'team',?3)",
        params![PROJECT, CREATED, policy().to_string()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
         VALUES (?1,?2,'worker','Worker','codex','never_started',?3,?3)",
        params![WORKER, PROJECT, CREATED],
    )
    .unwrap();
    db.execute(
        "INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,parent_id,created_by,
                            created_at,opened_at,updated_at,closed_at,close)
         VALUES (?1,?3,'SHOP-1','Ongoing','implementation','open','worker',NULL,?4,?6,?6,?7,NULL,NULL),
                (?2,?3,'SHOP-2','Finished','routine','closed','pm',?1,?5,?6,?6,?8,?8,?9)",
        params![OPEN, CLOSED, PROJECT, planner, owner, CREATED, DISPATCHED, FINISHED, close().to_string()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,started_at)
         VALUES (?1,?2,?3,'work',1,?4,?5)",
        params![ASSIGNMENT, OPEN, WORKER, planner, DISPATCHED],
    )
    .unwrap();
    db.execute(
        "INSERT INTO task_events (n,task_id,project_id,kind,by_actor,at,data)
         VALUES (7,?1,?3,'created',?4,?6,'{}'),
                (8,?1,?3,'dispatched',?4,?7,?9),
                (9,?2,?3,'created',?5,?6,'{}'),
                (11,?2,?3,'closed',?5,?8,?10)",
        params![
            OPEN,
            CLOSED,
            PROJECT,
            planner,
            owner,
            CREATED,
            DISPATCHED,
            FINISHED,
            json!({"assignment_id":ASSIGNMENT}).to_string(),
            json!({"note":"Duplicate request"}).to_string()
        ],
    )
    .unwrap();
}
