use super::*;

/// A connection that names `more` beside what a client needs that creates projects.
fn connect(core: &Core, more: &[&str]) -> Client {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let stream = runtime
        .block_on(core.platform.ipc.connect(BOUND))
        .unwrap()
        .stream;
    let mut client = Client { stream, runtime };
    let features = [&["agents", "accounts", "create_project"][..], more].concat();
    let welcome = client
        .exchange(&json!({
            "t":"hello", "protocol":{"versions":[1]},
            "client":{"name":"create-test","version":"1"}, "features":features
        }))
        .unwrap();
    assert_eq!(welcome["features"], json!(features), "{welcome}");
    client
}

fn repository(core: &Core, key: &str) -> PathBuf {
    let folder = core.projects.join(key);
    fs::create_dir_all(&folder).unwrap();
    git(&folder, &["init", "-b", "main"]);
    let commit = [
        "-c",
        "user.name=Owner",
        "-c",
        "user.email=owner@example.com",
        "commit",
        "--allow-empty",
        "-m",
        "first",
    ];
    git(&folder, &commit);
    folder
}

fn register(client: &mut Client, folder: &Path) -> Value {
    let added = client.mutate("project.register", json!({"path":folder}));
    assert_eq!(added["ok"], true, "{added}");
    added["result"].clone()
}

fn create(client: &mut Client, core: &Core, key: &str) -> Value {
    let args = json!({
        "name":key, "key":key, "code":{"kind":"folder","path":repository(core, key)},
        "agent_mode":"single", "roles":[role("agent", "later", None)]
    });
    let planned = client.call("project.plan", json!({"args":args}), None);
    let hash = &planned["result"]["plan_hash"];
    let created = client.mutate("project.create", json!({"args":args,"plan_hash":hash}));
    assert_eq!(created["ok"], true, "{created}");
    created["result"]["project"]["id"].clone()
}

/// The places of the project that hold a step.
fn steps(client: &mut Client, project: &Value) -> Value {
    let held = client.call("strictness.get", json!({"project_id":project}), None);
    assert_eq!(held["ok"], true, "{held}");
    let places = held["result"]["places"].as_array().unwrap().iter();
    places
        .map(|place| json!([place["branch"], place["strictness"]["step"]]))
        .collect()
}

#[test]
fn a_new_project_starts_with_usual_where_the_client_knows_the_steps() {
    let Some(core) = Core::start() else {
        return;
    };
    let mut older = connect(&core, &["tasks"]);
    let mut knows = connect(&core, &["tasks", "strictness"]);
    let (usual, none) = (json!([[null, "usual"]]), json!([]));

    let created = create(&mut older, &core, "older-created");
    assert_eq!(steps(&mut knows, &created), none);
    let created = create(&mut knows, &core, "created");
    assert_eq!(steps(&mut knows, &created), usual);

    let old = repository(&core, "older-added");
    let older_added = register(&mut older, &old)["project"]["id"].clone();
    assert_eq!(steps(&mut knows, &older_added), none);
    let folder = repository(&core, "added");
    let added = register(&mut knows, &folder)["project"]["id"].clone();
    assert_eq!(steps(&mut knows, &added), usual);

    // A project that adehq knew before keeps what it had.
    let removed = knows.mutate("project.remove", json!({"project_id":older_added}));
    assert_eq!(removed["ok"], true, "{removed}");
    let again = register(&mut knows, &old);
    assert_eq!(again["outcome"], "restored");
    assert_eq!(steps(&mut knows, &again["project"]["id"]), none);
}

/// Event: the person opens a new project, and its page says that they chose a step they never saw.
#[test]
fn the_first_step_is_the_cores_until_the_person_chooses() {
    let Some(core) = Core::start() else {
        return;
    };
    let mut knows = connect(&core, &["tasks", "strictness"]);
    let held = |client: &mut Client, project: &Value| {
        let held = client.call("strictness.get", json!({"project_id":project}), None);
        let step = &held["result"]["places"][0]["strictness"];
        json!([step["step"], step["by"]])
    };
    let first = json!(["usual", {"kind":"core"}]);

    let created = create(&mut knows, &core, "created");
    assert_eq!(held(&mut knows, &created), first);
    let folder = repository(&core, "added");
    let added = register(&mut knows, &folder)["project"]["id"].clone();
    assert_eq!(held(&mut knows, &added), first);

    // The same step, now chosen.
    let args = json!({"project_id":added,"step":"usual"});
    let chosen = knows.mutate("strictness.set", args);
    assert_eq!(chosen["ok"], true, "{chosen}");
    assert_eq!(held(&mut knows, &added), json!(["usual", {"kind":"owner"}]));
}

/// Event: the project is in adehq from before the steps, and its folder is added once more.
#[test]
fn a_live_project_that_is_added_again_keeps_what_it_had() {
    let Some(core) = Core::start() else {
        return;
    };
    let mut older = connect(&core, &["tasks"]);
    let mut knows = connect(&core, &["tasks", "strictness"]);
    let folder = repository(&core, "live");
    let project = register(&mut older, &folder)["project"]["id"].clone();

    let again = knows.mutate("project.register", json!({"path":folder}));
    assert_eq!(again["ok"], false, "{again}");
    assert_eq!(again["error"]["code"], "already_exists", "{again}");
    let known = json!({"kind":"project","id":project});
    assert_eq!(again["error"]["details"], known, "{again}");
    assert_eq!(steps(&mut knows, &project), json!([]));
}
