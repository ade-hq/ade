use std::{fs, path::Path, sync::Arc};

use ade_core::homes::{
    Client, Feature, HomeFs, Owner, Roots, StdFs, TargetId,
    activate::{Activated, Activator, NoSeam},
    detect::{self, DetectInput},
    drift::{self, DriftKind, State},
    hooks::{HookApproval, approved_only, hook_hash},
    journal::JournalStore,
    manifest::{Manifest, ManifestStore},
    project::{Approvals, TranslateRequest, translate},
    projector::steps,
    rows::{HomeClass, HomeSpec},
    rulesync::{self, GenerateRequest, Runtime},
};
use ade_platform::PlatformConfig;
use serde_json::{Value, json};
use uuid::Uuid;

#[test]
fn rulesync_projects_a_rule_skill_server_and_hook_and_detects_a_live_edit() {
    const ACCOUNT: &str = "0193f0e8-1111-7222-8333-444455556666";
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let platform = ade_platform::native(PlatformConfig {
        root_override: Some(root.clone()),
        instance_suffix: Some(Uuid::now_v7().simple().to_string()[20..].to_owned()),
        ..PlatformConfig::default()
    })
    .unwrap();
    let paths = Arc::clone(&platform.paths);
    let fs = StdFs::new(Arc::clone(&paths));
    let checkout = root.join("checkout");
    let input = checkout.join(".rulesync");
    let source_skill = input.join("skills").join("demo");
    let source_rules = input.join("rules");
    let scratch = root.join("scratch");
    let client = Client::ClaudeCode;
    let home = HomeSpec {
        client,
        class: HomeClass::Created,
        root: paths
            .dirs()
            .data
            .join("accounts")
            .join(client.slug())
            .join(ACCOUNT),
        user_home: paths.home().to_owned(),
    };
    for dir in [
        &source_skill,
        &source_rules,
        &scratch,
        &home.root,
        &home.user_home,
    ] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(
        source_rules.join("overview.md"),
        "---\nroot: true\ntargets: [\"*\"]\ndescription: Overview\nglobs: [\"**/*\"]\n---\nNative rule body\n",
    )
    .unwrap();
    fs::write(
        source_skill.join("SKILL.md"),
        "---\nname: demo\ndescription: Demo skill\n---\nNative skill body\n",
    )
    .unwrap();
    fs::write(
        input.join("mcp.jsonc"),
        br#"{"mcpServers":{"demo":{"command":"example-server"}}}"#,
    )
    .unwrap();
    let hook = json!({"type": "command", "command": "echo approved"});
    let approvals = Approvals {
        created_home_consent: true,
        hooks: vec![HookApproval {
            client,
            event: "sessionStart".to_owned(),
            hook: hook_hash(&hook),
        }],
        ..Approvals::default()
    };
    let hook_source = json!({"version": 1, "hooks": {
        "sessionStart": [hook, {"type": "command", "command": "echo unapproved"}]
    }});
    fs::write(
        input.join("hooks.jsonc"),
        approved_only(hook_source.to_string().as_bytes(), client, &approvals.hooks).unwrap(),
    )
    .unwrap();

    let node = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join(format!("node{}", std::env::consts::EXE_SUFFIX)))
        .find(|path| path.is_absolute() && path.is_file())
        .expect("Node on the runner PATH");
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../node_modules/rulesync");
    let runtime = Runtime::new(node, package.canonicalize().unwrap());
    runtime.verify(&fs).expect("verify pinned Rulesync");
    let plan = rulesync::generate(
        &platform,
        &runtime,
        &GenerateRequest {
            client,
            features: &Feature::ALL,
            checkout: &checkout,
            input_roots: &[input],
            scratch: &scratch,
        },
    )
    .expect("generate native scratch paths and read the Rulesync plan");
    let projection = translate(
        &fs,
        &TranslateRequest {
            account_id: ACCOUNT,
            client,
            features: &Feature::ALL,
            revision: "first",
            scratch: &scratch,
            plan: &plan,
            home: &home,
            approvals: &approvals,
            active: None,
        },
    )
    .expect("translate the plan to account targets");
    let roots = Roots {
        home: home.root.clone(),
        user_home: home.user_home.clone(),
    };
    let state = paths.dirs().data.join("projection");
    let journal = JournalStore::new(state.clone(), Arc::clone(&paths));
    let manifests = ManifestStore::new(state, Arc::clone(&paths));
    let activation = Activator {
        fs: &fs,
        paths: &*paths,
        roots: &roots,
        journal: &journal,
        seam: &NoSeam,
    };
    let result = activation
        .activate(ACCOUNT, 1, &steps(&projection, None, None))
        .expect("write the account targets");
    assert_eq!(result, Activated::Done);
    let manifest = Manifest::from_projection(ACCOUNT, 1, rulesync::PINNED_VERSION, &projection);
    manifests.write(&manifest).unwrap();
    journal.delete(ACCOUNT).unwrap();
    let manifest = manifests.active(ACCOUNT).unwrap().unwrap();

    let rule = home.root.join("CLAUDE.md");
    let skill = home.root.join("skills").join("demo");
    let servers = home.root.join(".claude.json");
    let settings = home.root.join("settings.json");
    assert!(
        fs::read_to_string(&rule)
            .unwrap()
            .contains("Native rule body")
    );
    assert!(
        fs::read_to_string(skill.join("SKILL.md"))
            .unwrap()
            .contains("Native skill body")
    );
    let mcp: Value = serde_json::from_slice(&fs::read(&servers).unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["demo"]["command"], "example-server");
    let hooks: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(hooks["hooks"]["SessionStart"][0]["hooks"][0], hook);
    assert_eq!(
        hooks["hooks"]["SessionStart"][0]["hooks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let found = detect::detect(&DetectInput {
        fs: &fs,
        user_home: &home.user_home,
        xdg_config_home: None,
        extra_source_dirs: &[],
        homes: std::slice::from_ref(&home),
        manifests: &[&manifest],
    });
    let report = found.home(&home.root).unwrap();
    let native_id = |path: &Path| {
        fs.canonicalize(path)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    let rule_id = TargetId::file(native_id(&rule));
    for id in [
        rule_id.clone(),
        TargetId::file(native_id(&skill)),
        TargetId::key(native_id(&servers), &["mcpServers", "demo"]),
        TargetId::key(native_id(&settings), &["hooks"]),
    ] {
        assert!(
            report
                .targets
                .iter()
                .any(|target| target.id == id && target.owner == Owner::Ade),
            "no ADE ownership for {id}"
        );
    }
    let before = drift::check(&fs, &roots, &manifest);
    assert_eq!(before.state, State::Ok, "{before:?}");
    fs::write(&rule, "Owner edit\n").unwrap();
    let after = drift::check(&fs, &roots, &manifest);
    assert_eq!(after.state, State::Paused);
    assert_eq!(after.findings.len(), 1);
    assert_eq!(after.findings[0].target, rule_id);
    assert_eq!(after.findings[0].drift, DriftKind::Changed);
}
