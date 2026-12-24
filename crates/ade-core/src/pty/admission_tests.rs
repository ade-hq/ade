use std::{fs, path::Path};

use ade_platform::{BaseEnvironment, ShellInfo, Shells, fake};

use crate::{
    store::OperationRequest,
    wire::{
        accounts::RegisterArgs,
        common::{AuthScheme, Principal, PrincipalKind},
    },
};

use super::*;

struct AdmissionShells {
    delegate: Arc<dyn Shells>,
    claude: PathBuf,
    remove_cwd_on_resolve: Mutex<Option<PathBuf>>,
}

impl Shells for AdmissionShells {
    fn default_shell(&self) -> std::result::Result<ShellInfo, PlatformError> {
        self.delegate.default_shell()
    }

    fn available(&self) -> std::result::Result<Vec<ShellInfo>, PlatformError> {
        self.delegate.available()
    }

    fn base_environment(
        &self,
        refresh: bool,
    ) -> std::result::Result<BaseEnvironment, PlatformError> {
        self.delegate.base_environment(refresh)
    }

    fn resolve_program(
        &self,
        name: &OsStr,
        env: &Environment,
    ) -> std::result::Result<PathBuf, PlatformError> {
        if name == "claude" {
            if let Some(path) = self.remove_cwd_on_resolve.lock().unwrap().take() {
                fs::remove_dir(path).unwrap();
            }
            return Ok(self.claude.clone());
        }
        self.delegate.resolve_program(name, env)
    }
}

fn receipt(op: &str, service: &Service) -> Receipt {
    Receipt {
        request: OperationRequest {
            op: op.into(),
            op_id: Uuid::now_v7(),
            args_hash: [0; 32],
            target: None,
            scope: Default::default(),
            principal: Principal {
                kind: PrincipalKind::Owner,
                via: AuthScheme::Peer,
                role_id: None,
                project_id: None,
                generation: None,
                device_id: None,
                set: None,
                session: None,
            },
            core_instance: service.status_data().core.instance_id,
        },
    }
}

#[test]
fn refused_terminal_admission_leaves_no_session() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let (mut platform, machine) = fake::platform(fake::FakeConfig::new(&root)).unwrap();
    let home = platform.paths.home().join("claude-home");
    let cwd = platform.paths.home().join("shell-cwd");
    for path in [&home, &cwd] {
        fs::create_dir_all(path).unwrap();
    }
    let canonical = platform.paths.canonicalize(&home).unwrap();
    let claude = root.join("bin").join("claude");
    machine.register_program(
        claude.clone(),
        Arc::new(move |ctx, args| {
            if args == ["--version"] {
                ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap();
                return;
            }
            if crate::claude_answers::asked(&args) {
                crate::claude_answers::nobody(&ctx);
                return;
            }
            assert_eq!(args, ["auth", "status"]);
            let directory = ctx
                .environment()
                .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                .map(Path::new);
            assert_eq!(directory, Some(canonical.as_path()));
            let status = json!({"configDirectory":directory,"authMethod":"none"});
            ctx.write_out(status.to_string().as_bytes()).unwrap();
            ctx.exit(1);
        }),
    );
    let shells = Arc::new(AdmissionShells {
        delegate: platform.shells.clone(),
        claude,
        remove_cwd_on_resolve: Mutex::new(None),
    });
    platform.shells = shells.clone();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = Arc::new(Mutex::new(
        Store::open(platform.paths.as_ref(), &guard).unwrap(),
    ));
    let projects = platform.paths.canonicalize(&root).unwrap();
    let service = Arc::new(
        Service::new(
            platform,
            guard,
            projects,
            crate::ipc::default_limits(),
            Manager::new(4096, 10, Duration::from_secs(1)),
        )
        .unwrap(),
    );
    *service.store.write().unwrap() = Some(store.clone());
    let registration: RegisterArgs =
        serde_json::from_value(json!({"client":"claude_code","path":home,"kind":"subscription"}))
            .unwrap();
    let account = service
        .register_account(&receipt("account.register", &service), &registration)
        .unwrap();
    let args: CreateArgs = serde_json::from_value(json!({
        "cwd":{"kind":"path","path":cwd},
        "accounts":[{
            "client":"claude_code","account_id":account["account"]["id"],"resolved_by":"explicit"
        }],
    }))
    .unwrap();
    let create = || {
        service
            .pty
            .create(
                &service,
                &store,
                &receipt("terminal.create", &service),
                &args,
                true,
            )
            .unwrap_err()
    };
    let binding_error = create();
    assert_eq!(binding_error.code, ErrorCode::AccountUnusable);
    assert_eq!(binding_error.details["reason"], "signed_out");
    let after_binding_error = service.pty.all().len();

    // Account resolution during refresh follows the first location lookup.
    *shells.remove_cwd_on_resolve.lock().unwrap() = Some(cwd);
    assert_eq!(create().code, ErrorCode::CwdInvalid);
    let after_location_error = service.pty.all().len();
    assert_eq!([after_binding_error, after_location_error], [0, 0]);
}
