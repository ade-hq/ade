//! The pinned OpenCode 2 adapter. The registry says on which systems it starts.

pub(crate) mod choice;
mod files;
pub(crate) mod local;
pub(crate) mod monitor;
pub(crate) mod question;
pub(crate) mod quota;
pub(crate) mod server;

use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

use ade_platform::{Environment, LaunchSpec, Platform};
use serde_json::{Value, json};

use crate::{
    clients::{ClientAdapter, LaunchMode, OPENCODE_ROOTS},
    supervisor::timestamp,
    wire::agents::{
        AccountClient, AdapterBinding, AdapterSession, AdapterSessionMode, AdapterState,
        AdapterVerification,
    },
};

use super::claude::{Generation, LaunchAccount, LaunchPlan, LaunchRequest, LaunchedGeneration};
use choice::{Model, Switches};
use server::Refusal;

pub(crate) const SETTINGS: &str = "opencode-settings.json";
pub(crate) const TOOL_PLUGIN_DIR: &str = "opencode-tool-environment";
const TOOL_PLUGIN: &str = "opencode-tool-environment/index.ts";
const LANGUAGE_RULE: &str = "opencode-language.md";
const INTRODUCTION: &str = "opencode-introduction.md";
const TEMP: [&str; 3] = ["TMPDIR", "TMP", "TEMP"];
const PASSWORD: &str = "OPENCODE_PASSWORD";
/// Its password, its address and the key of a person's server.
const SERVER_ONLY: [&str; 4] = [
    local::KEY_ENV,
    PASSWORD,
    "OPENCODE_SERVER_PASSWORD",
    "OPENCODE_SERVER_URL",
];
const CONFIG: &str = "OPENCODE_CONFIG";
/// Settings in the environment. OpenCode puts them above every file of the person.
const CONTENT: &str = "OPENCODE_CONFIG_CONTENT";
const NO_FREE_MODELS: &str = "OPENCODE_DISABLE_FREE_MODELS";

pub(crate) fn pinned(version: &str) -> bool {
    matches!(version.trim(), "2.4.1" | "2.5.1")
}

/// The version in the client's answer to `--version`: the official builds say `opencode v2.4.1`.
pub(crate) fn version_in(answer: &str) -> &str {
    let answer = answer.trim();
    answer.strip_prefix("opencode v").unwrap_or(answer)
}

fn tool_environment(env: &Environment) -> Vec<(&'static str, OsString)> {
    OPENCODE_ROOTS
        .iter()
        .map(|root| root.variable)
        .chain(TEMP)
        .map(|name| {
            (
                name,
                env.get(OsStr::new(name)).unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

/// The environment of an MCP server that the private server starts, which extends its own: the
/// owner's folders again, and empty what the private server alone has, as for a tool's shell
/// (`tool-environment.mjs`).
pub(crate) fn original_tool_env(env: &Environment) -> serde_json::Map<String, Value> {
    OPENCODE_ROOTS
        .iter()
        .map(|root| root.variable)
        .chain(TEMP)
        .map(|name| {
            let value = env.get(OsStr::new(&saved_name(name))).unwrap_or_default();
            (name.into(), json!(value.to_string_lossy()))
        })
        .chain(SERVER_ONLY.map(|name| (name.into(), json!(""))))
        .collect()
}

fn saved_name(name: &str) -> String {
    format!("ADE_OPENCODE_TOOL_{name}")
}

pub(crate) fn prepare_home(platform: &Platform, home: &Path) -> io::Result<()> {
    let paths = &platform.paths;
    let canonical = paths.canonicalize(home).map_err(io::Error::other)?;
    for relative in OPENCODE_ROOTS
        .iter()
        .flat_map(|root| {
            let base = PathBuf::from(root.account_child);
            [base.clone(), base.join("opencode")]
        })
        .chain([PathBuf::from("tmp"), PathBuf::from("pty")])
    {
        let child = home.join(&relative);
        // Refuse a redirected vendor tree before running the probe or server.
        paths.ensure_private_dir(&child).map_err(io::Error::other)?;
        let resolved = paths.canonicalize(&child).map_err(io::Error::other)?;
        if resolved.as_path() != canonical.as_path().join(relative) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

pub(crate) fn isolated_environment(mut env: Environment, home: &Path) -> Environment {
    // Save all three temporary settings: an unset owner setting must override
    // the scoped value even when the vendor shell spawner extends its parent.
    let originals = tool_environment(&env);
    let overrides: Vec<_> = env
        .names()
        .filter(|name| {
            name.to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("OPENCODE_")
        })
        .map(OsStr::to_owned)
        .collect();
    for name in overrides {
        env.remove(&name);
    }
    for (name, value) in originals {
        env.set(saved_name(name), value);
    }
    for root in OPENCODE_ROOTS {
        env.set(
            root.variable,
            home.join(root.account_child).into_os_string(),
        );
    }
    for name in TEMP {
        env.set(name, home.join("tmp").into_os_string());
    }
    env.set("OPENCODE_DISABLE_AUTOUPDATE", "1");
    env.set("OPENCODE_PTY_SOCKET_DIR", home.join("pty").into_os_string());
    env
}

/// The environment of a command about the account's sign-in. Such a command starts a server of its
/// own, and OpenCode's scheduler runs what is due in any project on whatever server the account has.
/// So what ADE switches off in a role's server is off in this one too. No text goes to a model
/// here, so settings that ADE cannot read are left out and do not stop the sign-in.
pub(crate) fn sign_in_environment(env: Environment, home: &Path) -> Environment {
    let content = env
        .get(OsStr::new(CONTENT))
        .and_then(OsStr::to_str)
        .and_then(|own| Switches::WITHOUT_MODEL.write(own))
        .or_else(|| Switches::WITHOUT_MODEL.write("{}"));
    let mut env = isolated_environment(env, home);
    if let Some(content) = content {
        env.set(CONTENT, content);
    }
    env
}

pub(crate) fn prepare_account(
    account: &LaunchAccount,
    env: &mut Environment,
    model: Option<&str>,
) -> io::Result<()> {
    let home = account.home.as_deref().ok_or(io::ErrorKind::InvalidInput)?;
    let content = env
        .get(OsStr::new(CONTENT))
        .filter(|text| text.to_str().is_none_or(|text| !text.trim().is_empty()));
    let (content, no_free_models) = if let Some(model) = model {
        let model = Model::picked(Some(model), None)?.ok_or(io::ErrorKind::InvalidInput)?;
        let switches = Switches::for_model(&model);
        let configured = content.map_or(Some("{}"), OsStr::to_str);
        let content = configured
            .and_then(|configured| switches.write(configured))
            .ok_or(io::ErrorKind::InvalidData)?;
        (Some(content.into()), !switches.free)
    } else {
        // The role settles the person's settings when its server starts.
        (content.map(OsStr::to_owned), false)
    };
    *env = isolated_environment(std::mem::take(env), home);
    if let Some(content) = content {
        env.set(CONTENT, content);
    }
    if no_free_models {
        env.set(NO_FREE_MODELS, "1");
    }
    Ok(())
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() <= 200
        && id.strip_prefix("ses_").is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        })
}

pub(crate) fn launch(
    request: LaunchRequest<'_>,
    mut env: Environment,
    at: i64,
) -> io::Result<LaunchPlan> {
    let account = request.account;
    if !account.program.is_absolute() || !account.client_version.as_deref().is_some_and(pinned) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "An exact OpenCode 2 release is required",
        ));
    }
    let home = account
        .home
        .as_deref()
        .filter(|home| home.is_absolute())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "OpenCode 2 requires an isolated account home",
            )
        })?;
    let (mode, id) = match request.resume {
        Some(session) => {
            let id = session
                .id
                .as_deref()
                .filter(|id| valid_id(id))
                .filter(|_| {
                    session.client == AccountClient::OpenCode2
                        && session.verification == AdapterVerification::Verified
                        && session.resumable
                })
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "OpenCode 2 requires a verified session",
                    )
                })?;
            (AdapterSessionMode::Resume, Some(id.to_owned()))
        }
        None => (AdapterSessionMode::New, None),
    };
    Model::picked(request.model, request.effort)?;
    let launch = ClientAdapter::OpenCode2V1.prepare_launch(
        account,
        request.owner_home,
        &mut env,
        LaunchMode::Role,
    )?;
    // So an `ade` without its capability says so instead of calling as one from outside.
    env.set("ADE_ROLE_ID", request.role_id);
    env.set(
        CONFIG,
        request.generation_dir.join(SETTINGS).into_os_string(),
    );
    let recorded = json!({
        "client": AccountClient::OpenCode2,
        "adapter_version": AccountClient::OpenCode2.definition().adapter.version(),
        "program": account.program,
        "args": [],
        "env_names": env.names().map(|name| name.to_string_lossy()).collect::<Vec<_>>(),
        "model": request.model, "effort": request.effort, "session_mode": mode,
        "session_id": id, "account_id": account.account_id, "resolved_by": account.resolved_by,
    });
    let binding = AdapterBinding {
        role_id: request.role_id.into(),
        client: AccountClient::OpenCode2,
        session_mode: mode,
        model: request.model.map(str::to_owned),
        effort: request.effort.map(str::to_owned),
        session: AdapterSession {
            client: AccountClient::OpenCode2,
            id,
            bound_by: None,
            verification: AdapterVerification::Pending,
            resumable: false,
            bound_at: None,
        },
        state: AdapterState::Starting,
        state_since: timestamp(at),
        idle_confirmed_at: None,
        limit: None,
        last_error: None,
        usage: None,
        notes: Vec::new(),
        gate_stop: None,
        profile: None,
    };
    let mut generation = Generation::launched(LaunchedGeneration {
        binding,
        generation: request.generation,
        home: home.to_owned(),
        previous: request.resume.cloned(),
        prompt_passed: request.prompt.is_some(),
        reports_enabled: true,
    });
    generation
        .client_version
        .clone_from(&account.client_version);
    Ok(LaunchPlan {
        // Goes to the session over the server, not to the client as `--prompt`: a client sends
        // what it was started with before it has all models listed, and then to the first one.
        managed_prompt: request.prompt.map(str::to_owned),
        spec: LaunchSpec {
            program: launch.program,
            args: Vec::new(),
            cwd: request.cwd.into(),
            env,
            tag: format!("{}:{}", request.terminal_id, request.generation),
            sandbox: None,
        },
        generation,
        settings: Some(json!({"plugins": [request.generation_dir.join(TOOL_PLUGIN_DIR)]})),
        files: Vec::new(),
        texts: Vec::new(),
        recorded,
    })
}

/// Take out of the client's reach what the person did not choose, as far as OpenCode takes it only
/// at its start. All of it stands in the content of the person's environment: anywhere else a
/// project's file could turn it back on, so a launch with content that ADE cannot read is refused.
fn settle(plan: &mut LaunchPlan, switches: &Switches) -> Result<(), Refusal> {
    let env = &mut plan.spec.env;
    let content = env
        .get(OsStr::new(CONTENT))
        .map_or(Some("{}"), OsStr::to_str)
        .and_then(|own| switches.write(own))
        .ok_or(Refusal::Unreadable)?;
    env.set(CONTENT, content);
    if !switches.free {
        env.set(NO_FREE_MODELS, "1");
    }
    plan.recorded["env_names"] = json!(
        env.names()
            .map(|name| name.to_string_lossy())
            .collect::<Vec<_>>()
    );
    Ok(())
}

pub(crate) fn write_tool_plugin(platform: &Platform, dir: &Path) -> io::Result<()> {
    crate::lan::records::write_private(
        platform.paths.as_ref(),
        &dir.join(TOOL_PLUGIN),
        include_bytes!("opencode/tool-environment.mjs"),
    )
    .map_err(|_| io::Error::other("could not write the OpenCode tool environment plugin"))
}

pub(crate) fn answer_in(plan: &mut LaunchPlan, language: &str) -> bool {
    instruct(
        plan,
        LANGUAGE_RULE,
        format!("Always answer in {language}.\n"),
    )
}

/// The introduction of a project's one agent (adapters.md 4.6).
pub(crate) fn introduce(plan: &mut LaunchPlan, text: &str) -> bool {
    instruct(plan, INTRODUCTION, format!("{text}\n"))
}

/// Name a rule file beside the owner's own instructions: OpenCode joins the lists of all its
/// settings files, so nothing of the owner's is replaced.
///
/// A session keeps each file by its path and text, and tells the model all of a file that moved.
/// So the file is not in the generation's folder but beside it, where every launch of the tab
/// has it at one path.
fn instruct(plan: &mut LaunchPlan, name: &str, text: String) -> bool {
    let Some(rule) = plan
        .spec
        .env
        .get(OsStr::new(CONFIG))
        .and_then(|settings| Path::new(settings).parent()?.parent())
        .map(|tab| tab.join(name))
    else {
        return false;
    };
    let Some(rules) = plan
        .settings
        .as_mut()
        .and_then(Value::as_object_mut)
        .and_then(|settings| {
            let rules = settings.entry("instructions").or_insert_with(|| json!([]));
            rules.as_array_mut()
        })
    else {
        return false;
    };
    rules.push(json!(rule));
    plan.texts.push((rule, text));
    true
}

/// What lies in a generation's folder. The language rule did before ADE-635.
pub(crate) fn generated_files() -> [PathBuf; 3] {
    [SETTINGS, TOOL_PLUGIN, LANGUAGE_RULE].map(PathBuf::from)
}

/// The rules that all launches of a tab share, beside the folders of its generations.
pub(crate) const SHARED_FILES: [&str; 2] = [LANGUAGE_RULE, INTRODUCTION];

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, process::Command};

    use super::*;
    use crate::{
        agents::{
            claude::LaunchAccount,
            introduction::Introduced,
            mcp::{HomeKind, McpAttach, Variables, launch_set},
        },
        homes::mcp_record::McpCatalogue,
        wire::accounts::{AccountKind, ResolvedBy},
    };

    struct NoVariables;

    impl Variables for NoVariables {
        fn get(&self, _: &str) -> Option<String> {
            None
        }
    }

    #[test]
    fn executable_discovery_requires_a_pinned_version_in_the_scoped_environment() {
        use ade_platform::fake::{FakeConfig, platform};
        use std::sync::Arc;

        let root = tempfile::tempdir().unwrap();
        let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
        let home = root.path().join("account");
        let explicit = root.path().join("opencode2");
        let fallback = root.path().join("opencode");
        let mut environment = Environment::new();
        environment.set("PATH", std::env::join_paths([root.path()]).unwrap());
        let scoped = isolated_environment(environment, &home);
        for (program, version) in [(&explicit, "1.19.6"), (&fallback, "2.4.1")] {
            let home = home.clone();
            machine.register_program(
                program,
                Arc::new(move |ctx, args| {
                    assert_eq!(args, ["--version"]);
                    for root in OPENCODE_ROOTS {
                        assert_eq!(
                            ctx.environment().get(OsStr::new(root.variable)),
                            Some(home.join(root.account_child).as_os_str())
                        );
                    }
                    ctx.write_out(format!("{version}\n").as_bytes()).unwrap();
                }),
            );
        }
        assert_eq!(
            LaunchAccount::qualified_opencode(&platform, root.path(), &scoped).unwrap(),
            (fallback.clone(), "2.4.1".into())
        );
        machine.register_program(
            &explicit,
            Arc::new(|ctx, _| {
                ctx.write_out(b"2.5.1\n").unwrap();
            }),
        );
        assert_eq!(
            LaunchAccount::qualified_opencode(&platform, root.path(), &scoped).unwrap(),
            (explicit.clone(), "2.5.1".into())
        );
        // The words of the official builds, of a pinned release and of a newer one.
        for (answer, program, version) in [
            ("opencode v2.5.1\n", &explicit, "2.5.1"),
            ("opencode v2.6.7\n", &fallback, "2.4.1"),
        ] {
            machine.register_program(
                &explicit,
                Arc::new(move |ctx, _| {
                    ctx.write_out(answer.as_bytes()).unwrap();
                }),
            );
            assert_eq!(
                LaunchAccount::qualified_opencode(&platform, root.path(), &scoped).unwrap(),
                (program.clone(), version.into())
            );
        }
    }

    fn planned(root: &Path, model: &str, env: Environment) -> LaunchPlan {
        planned_in(root, root, model, env)
    }

    fn planned_in(root: &Path, dir: &Path, model: &str, env: Environment) -> LaunchPlan {
        let account = LaunchAccount {
            account_id: "account".into(),
            resolved_by: ResolvedBy::Explicit,
            kind: AccountKind::Subscription,
            program: root.join("opencode2"),
            home: Some(root.join("account")),
            client_version: Some("2.4.1".into()),
        };
        let request = LaunchRequest {
            terminal_id: "terminal",
            role_id: "role",
            generation: 1,
            cwd: root,
            owner_home: root,
            account: &account,
            resume: None,
            model: Some(model),
            effort: None,
            prompt: Some("the person's text"),
            title: "Fixture",
            forwarder: root,
            generation_dir: dir,
        };
        launch(request, env, 1000).unwrap()
    }

    /// Event: a role is started again and again. OpenCode tells a session all of a rule once more
    /// when its file has moved, so no launch may move one.
    #[test]
    fn every_launch_of_a_tab_names_its_rules_at_one_path() {
        const TEXT: &str = "The only agent.\n\n- Second line";
        let root = tempfile::tempdir().unwrap();
        let tab = root.path().join("agents/tab");
        let introduction = tab.join("opencode-introduction.md");
        let language = tab.join("opencode-language.md");
        for generation in ["1", "2"] {
            for speaks in [false, true] {
                let env = Environment::new();
                let mut plan =
                    planned_in(root.path(), &tab.join(generation), "standin/chosen", env);
                let before = (plan.spec.args.clone(), plan.recorded.clone());
                let mut files = Vec::new();
                if speaks {
                    assert!(answer_in(&mut plan, "Russian"));
                    files.push((language.clone(), "Always answer in Russian.\n".to_owned()));
                }
                let introduced = plan.introduce(TEXT, root.path()).unwrap();
                assert_eq!(introduced, Introduced::Passed);
                files.push((introduction.clone(), format!("{TEXT}\n")));

                let named: Vec<_> = files.iter().map(|(path, _)| path).collect();
                let settings = plan.settings.as_ref().unwrap();
                assert_eq!(settings["instructions"], json!(named), "{generation}");
                assert_eq!(plan.texts, files, "{generation}");
                // It is no message, and the record of the launch has none of it.
                assert_eq!((plan.spec.args, plan.recorded), before);
                assert_eq!(plan.managed_prompt.as_deref(), Some("the person's text"));
            }
        }
    }

    #[test]
    fn a_launch_keeps_the_persons_own_content_beside_what_is_off() {
        let root = tempfile::tempdir().unwrap();
        let own = r#"{"username": "made-up", "plugins": ["made-up-plugin"]}"#;
        for (model, free) in [("standin/chosen", false), ("opencode/made-up-free", true)] {
            let mut env = Environment::new();
            env.set(CONTENT, own);
            // No other setting of OpenCode's own passes from the person's environment.
            env.set("OPENCODE_CONFIG_DIR", "/made/up");
            env.set(NO_FREE_MODELS, "0");
            let mut plan = planned(root.path(), model, env);
            // A client sends `--prompt` before it knows its models.
            assert!(plan.spec.args.is_empty());
            assert_eq!(plan.managed_prompt.as_deref(), Some("the person's text"));
            assert!(!plan.recorded.to_string().contains("the person's text"));

            let pick = Model::picked(Some(model), None).unwrap();
            let settings = files::read(&plan.spec.env, root.path()).settings();
            settle(&mut plan, &settings.switches(pick.as_ref())).unwrap();
            let set = |name: &str| plan.spec.env.get(OsStr::new(name));
            let content: Value =
                serde_json::from_str(set(CONTENT).unwrap().to_str().unwrap()).unwrap();
            assert_eq!(
                content,
                json!({
                    "username": "made-up",
                    "plugins": [
                        "made-up-plugin", "-opencode.tool.classify", "-opencode.tool.artifact",
                    ],
                    "automations": false,
                    "experimental": {"image_generate": false, "video_generate": false},
                    "model": model,
                })
            );
            assert_eq!(set("OPENCODE_CONFIG_DIR"), None);
            let off = set(NO_FREE_MODELS).and_then(OsStr::to_str);
            assert_eq!(off, (!free).then_some("1"));
            // The model comes from the launch's own server, which is not there yet.
            assert_eq!(
                plan.settings,
                Some(json!({"plugins": [root.path().join(TOOL_PLUGIN_DIR)]}))
            );
            assert_eq!(plan.generation.session_model, None);
        }
    }

    /// The sign-in's own server gets what a role's server gets, and the account's folders.
    #[test]
    fn the_sign_in_runs_with_what_is_off_in_a_role() {
        let root = tempfile::tempdir().unwrap();
        let off = |env: &Environment| {
            let content = env.get(OsStr::new(CONTENT)).unwrap().to_str().unwrap();
            let content: Value = serde_json::from_str(content).unwrap();
            assert_eq!(content["automations"], false, "{content}");
            assert_eq!(content["experimental"]["image_generate"], false);
            assert_eq!(content["experimental"]["video_generate"], false);
            assert!(content.get("model").is_none(), "{content}");
            content
        };
        for own in [None, Some(""), Some("no settings")] {
            let mut env = Environment::new();
            if let Some(own) = own {
                env.set(CONTENT, own);
            }
            env.set("XDG_DATA_HOME", "/the/persons/own");
            let env = sign_in_environment(env, root.path());
            off(&env);
            for name in OPENCODE_ROOTS {
                let folder = root.path().join(name.account_child);
                let set = env.get(OsStr::new(name.variable));
                assert_eq!(set, Some(folder.as_os_str()));
            }
        }
        let mut env = Environment::new();
        env.set(
            CONTENT,
            r#"{"automations": true, "providers": {"own": {}}}"#,
        );
        let content = off(&sign_in_environment(env, root.path()));
        assert_eq!(content["providers"], json!({"own": {}}));
    }

    /// In ADE's own file the project's would turn automations on again.
    #[test]
    fn a_launch_with_content_ade_cannot_read_is_refused_before_any_server_starts() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("opencode.json"),
            r#"{"automations": true}"#,
        )
        .unwrap();
        let settled = |own: &str| {
            let mut env = Environment::new();
            env.set(CONTENT, own);
            let mut plan = planned(root.path(), "standin/chosen", env);
            server::settle(&mut plan, None).map(|()| plan)
        };
        for own in ["{\"open", "[]", "{\"depth\": {env:MADE_UP}}"] {
            assert!(matches!(settled(own), Err(Refusal::Unreadable)), "{own}");
        }
        // An empty variable holds nothing of the person's.
        for own in ["", " \n"] {
            let plan = settled(own).unwrap_or_else(|refusal| panic!("{own:?}: {refusal:?}"));
            let content = plan.spec.env.get(OsStr::new(CONTENT)).unwrap();
            let content: Value = serde_json::from_str(content.to_str().unwrap()).unwrap();
            assert_eq!(content["automations"], false);
        }
    }

    #[test]
    fn local_mcp_child_receives_owner_homes_while_opencode_keeps_the_account_roots() {
        let root = tempfile::tempdir().unwrap();
        let account_root = root.path().join("account");
        let owner_config = root.path().join("owner-config");
        let mut env = Environment::new();
        env.set("XDG_CONFIG_HOME", owner_config.as_os_str());
        env.set("HOME", root.path().as_os_str());
        for name in ["PATH", "SystemRoot"] {
            if let Some(value) = std::env::var_os(name) {
                env.set(name, value);
            }
        }
        let catalogue = json!({"mcpServers":{"local":{
            "command":"node",
            "args":["--eval", "process.stdout.write(JSON.stringify([process.env.XDG_CONFIG_HOME, process.env.XDG_DATA_HOME]))"]
        }}});
        let catalogue = McpCatalogue::parse(Some(catalogue.to_string().as_bytes()), None, None);
        let set = launch_set(
            &catalogue,
            &BTreeMap::new(),
            AccountClient::OpenCode2,
            HomeKind::Kept,
            &[],
            None,
        );
        for version in ["2.4.1", "2.5.1"] {
            let account = LaunchAccount {
                account_id: "account".into(),
                resolved_by: ResolvedBy::Explicit,
                kind: AccountKind::Subscription,
                program: root.path().join("opencode2"),
                home: Some(account_root.clone()),
                client_version: Some(version.into()),
            };
            let mut plan = launch(
                LaunchRequest {
                    terminal_id: "terminal",
                    role_id: "role",
                    generation: 1,
                    cwd: root.path(),
                    owner_home: root.path(),
                    account: &account,
                    resume: None,
                    model: None,
                    effort: None,
                    prompt: None,
                    title: "Fixture",
                    forwarder: root.path(),
                    generation_dir: root.path(),
                },
                env.clone(),
                1000,
            )
            .unwrap();
            assert_eq!(
                plan.attach_catalogue(&set, &NoVariables, root.path(), None),
                McpAttach::Attached {
                    names: vec!["local".into()],
                    missing: vec![]
                }
            );
            let settings = plan.settings.take().unwrap();
            let local = &settings["mcp"]["local"];
            assert_eq!(local["type"], "local");
            let command = local["command"].as_array().unwrap();
            let mut child = Command::new(command[0].as_str().unwrap());
            child.env_clear().current_dir(root.path());
            child.args(command[1..].iter().map(|arg| arg.as_str().unwrap()));
            for name in ["PATH", "SystemRoot", "HOME"] {
                if let Some(value) = plan.spec.env.get(OsStr::new(name)) {
                    child.env(name, value);
                }
            }
            for (name, value) in local["environment"].as_object().unwrap() {
                child.env(name, value.as_str().unwrap());
            }
            let output = child.output().unwrap();
            assert!(output.status.success());
            let inherited: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(inherited, json!([owner_config, ""]));
            assert_eq!(
                plan.spec.env.get(OsStr::new("XDG_CONFIG_HOME")),
                Some(account_root.join("config").as_os_str())
            );
            assert_eq!(
                plan.spec.env.get(OsStr::new("XDG_DATA_HOME")),
                Some(account_root.join("data").as_os_str())
            );
        }
    }
}
