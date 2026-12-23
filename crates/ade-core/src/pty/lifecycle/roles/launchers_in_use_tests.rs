//! A second agent starts while the first one runs `ade-memory`, `ade-mcp` and `ade`. On Windows
//! these are copies of the core, and a process that runs one holds its file.

use std::{
    fs, io,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
};

use ade_memory::{
    entry::{MemoryLaunch, SERVER_NAME},
    launcher::{exe_file_name, launcher_file_name},
    project::{ProjectRecord as MemoryRecord, Switch, save_record, save_switch},
};
use ade_platform::{HostOs, TraceEvent, TraceSink, fake, host_os, same_program};

use super::*;
use crate::pty::Manager;

const PROJECT: &str = "019c0000-0000-7000-8000-0000000000d1";
const HOLD: &str = "ADE_TEST_HOLD_LAUNCHER";
const LIMIT: Duration = Duration::from_secs(30);

/// The program the first agent runs: it goes on until its input closes, twice `LIMIT` at most. An
/// ordinary run of the tests returns at once.
#[test]
fn stand_in() {
    if std::env::var_os(HOLD).is_none() {
        return;
    }
    let (closed, input) = mpsc::channel();
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
        let _ = closed.send(());
    });
    let _ = input.recv_timeout(2 * LIMIT);
}

struct Running(Child);

impl Running {
    fn start(launcher: &Path) -> Self {
        let (_, module) = module_path!().split_once("::").unwrap();
        let child = Command::new(launcher)
            .args(["--exact", &format!("{module}::stand_in")])
            .env(HOLD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }

    fn runs(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }

    /// Closes its input and waits for its end. Whether it ended well.
    fn end(mut self) -> bool {
        drop(self.0.stdin.take());
        let deadline = Instant::now() + LIMIT;
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status.success();
            }
            assert!(Instant::now() < deadline, "the stand-in did not end");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The problems the launches traced about memory and MCP.
#[derive(Default)]
struct Problems(Mutex<Vec<&'static str>>);

impl TraceSink for Problems {
    fn event(&self, event: &TraceEvent) {
        if let Stage::Core(stage) = event.stage
            && (stage.starts_with("memory.") || stage.starts_with("mcp."))
        {
            self.0.lock().unwrap().push(stage);
        }
    }
}

/// The steps of a role launch that install the launchers, with `core` as the running core.
fn launch(service: &Service, core: &Path) -> (LaunchPlan, Option<MemoryLaunch>) {
    let home = service.platform.paths.home();
    let row = TerminalRecord {
        id: Uuid::now_v7().to_string(),
        project_id: Some(PROJECT.into()),
        worktree_id: None,
        cwd: home.to_string_lossy().into_owned(),
        cwd_canonical: service.platform.paths.canonicalize(home).unwrap(),
        shell: Shell {
            program: String::new(),
            args: Vec::new(),
        },
        env_names: Vec::new(),
        title_user: None,
        size: Size { cols: 80, rows: 24 },
        state: State::Starting,
        generation: 1,
        position: 0,
        created_at: 0,
        updated_at: 0,
        closed_at: None,
    };
    let account = LaunchAccount {
        account_id: "019c0000-0000-7000-8000-0000000000d2".into(),
        resolved_by: ResolvedBy::Explicit,
        kind: AccountKind::Subscription,
        program: home.join("claude"),
        home: None,
        client_version: Some("2.1.341".into()),
    };
    let mut plan = LaunchPlan::build(
        LaunchRequest {
            terminal_id: &row.id,
            role_id: "019c0000-0000-7000-8000-0000000000d3",
            generation: row.generation,
            cwd: home,
            owner_home: home,
            account: &account,
            resume: None,
            model: None,
            effort: None,
            prompt: None,
            title: "Dev",
            forwarder: core,
            generation_dir: &generation_directory(service, &row),
        },
        Environment::new(),
        0,
    )
    .unwrap();
    let memory = attach_memory(
        service, &mut plan, PROJECT, core, home, home, &account, &row,
    );
    attach_catalogue(
        service,
        &mut plan,
        PROJECT,
        memory.as_ref(),
        core,
        home,
        home,
        &account,
        &row,
    );
    (plan, memory)
}

#[test]
fn a_second_agent_gets_memory_and_mcp_while_the_first_runs_their_launchers() {
    let scratch = tempfile::tempdir().unwrap();
    let problems = Arc::new(Problems::default());
    let mut config = fake::FakeConfig::new(scratch.path());
    config.trace_sinks.push(problems.clone());
    let (platform, _machine) = fake::platform(config).unwrap();
    fs::create_dir_all(platform.paths.home()).unwrap();
    let projects = platform.paths.canonicalize(scratch.path()).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let service = Service::new(
        platform,
        guard,
        projects,
        crate::ipc::default_limits(),
        Manager::new(4096, 10, Duration::from_secs(1)),
    )
    .unwrap();
    let data = service.platform.paths.dirs().data.clone();
    save_record(
        &data,
        PROJECT,
        &MemoryRecord::Owner {
            project: "notes".into(),
        },
    )
    .unwrap();
    save_switch(&data, PROJECT, Switch::On).unwrap();

    // The first agent, on the core that is this test program, runs all three.
    let own = std::env::current_exe().unwrap();
    launch(&service, &own);
    crate::cli::install(&data).unwrap();
    let bin = data.join("bin");
    let memory_program = bin.join(launcher_file_name());
    let mcp_program = bin.join(crate::ade_mcp::launcher_file_name());
    let ade_program = bin.join(exe_file_name(crate::cli::NAME));
    let programs = [&memory_program, &mcp_program, &ade_program];
    let copies = host_os() == HostOs::Windows;
    if copies {
        // `ade.exe` is installed from the running program, so the copy is made an older one.
        fs::File::options()
            .write(true)
            .open(&ade_program)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000))
            .unwrap();
    }
    let mut first = programs.map(|program| Running::start(program));

    // ADE was updated: the second agent's launch has a newer core.
    let newer = scratch.path().join("newer-core");
    fs::write(&newer, b"the newer core").unwrap();
    let (plan, memory) = launch(&service, &newer);
    crate::cli::install(&data).unwrap();
    assert!(memory.is_some());
    let (_, servers) = plan
        .files
        .iter()
        .find(|(name, _)| name == Path::new(crate::agents::memory::CLAUDE_MCP_FILE))
        .unwrap();
    assert_eq!(
        servers["mcpServers"][SERVER_NAME]["command"],
        memory_program.to_str().unwrap()
    );
    assert_eq!(*problems.0.lock().unwrap(), Vec::<&str>::new());
    for running in &mut first {
        assert!(running.runs());
    }
    if copies {
        // The copies in use stayed, and the second agent starts them too.
        assert!(same_program(&memory_program, &own));
        assert!(same_program(&mcp_program, &own));
        assert!(!same_program(&ade_program, &own));
        for program in programs {
            assert!(Running::start(program).end(), "{}", program.display());
        }
    }
    for running in first {
        assert!(running.end());
    }

    // The programs are free, and the next launch brings the current core.
    let deadline = Instant::now() + LIMIT;
    loop {
        launch(&service, &newer);
        crate::cli::install(&data).unwrap();
        if same_program(&memory_program, &newer)
            && same_program(&mcp_program, &newer)
            && same_program(&ade_program, &own)
        {
            break;
        }
        assert!(Instant::now() < deadline, "a free launcher stayed old");
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(*problems.0.lock().unwrap(), Vec::<&str>::new());
}
