//! The question behind a Codex resume for a role that works as the client (adapters.md 2.1.2):
//! which rights a new session would get from the person's settings. It is asked before anything of
//! the role stops, and a resume without an answer is refused.

use std::{ffi::OsStr, path::Path};

use ade_platform::{Environment, LaunchSpec};

use super::*;
use crate::{
    accounts::codex::read_settings,
    agents::{
        client_prompts::Start,
        codex::{
            account_environment,
            resume_rights::{ResumeRights, resume_rights},
        },
        folder_trust::trust_codex,
    },
    claude::LaunchAccount,
    store::ProjectRecord,
    wire::{
        accounts::ResolveArgs,
        agents::{AccountClient, AdapterRole},
    },
};

const UNREAD: &str = "permission_resume_unread";

/// The Codex that would go on with the session.
pub(super) struct Codex<'a> {
    pub(super) program: &'a Path,
    pub(super) version: Option<&'a str>,
    /// With what names its account.
    pub(super) env: &'a Environment,
    pub(super) home: &'a Path,
    pub(super) cwd: &'a Path,
    /// The project whose folder the launch trusts.
    pub(super) trusted: Option<&'a Path>,
}

/// Full access is named by the launch itself.
pub(super) fn asked_for(role: &AdapterRole) -> bool {
    std::env::var_os("ADE_PROBE_ASKS").is_some()
        && role.client == AccountClient::Codex
        && role.permission().is_default()
}

/// Bounded by the time limit of every question to a client, 15 seconds unless it is configured.
pub(super) fn read(service: &Service, codex: &Codex<'_>) -> Result<ResumeRights> {
    let mut env = codex.env.clone();
    // It is no process of the role's: macOS counts those by these names.
    for name in ["ADE_TERMINAL_ID", "ADE_GENERATION", "ADE_ROLE_ID"] {
        env.remove(OsStr::new(name));
    }
    let mut spec = LaunchSpec {
        program: codex.program.to_owned(),
        args: Vec::new(),
        cwd: codex.cwd.to_owned(),
        env,
        tag: format!("role.codex_rights:{}", Uuid::now_v7()),
        sandbox: None,
    };
    if let Some(project) = codex.trusted.filter(|_| service.skip_folder_trust()) {
        // A launch goes on without the trust too.
        let _ = trust_codex(&mut spec, service.platform.paths.home(), project);
    }
    let settings = read_settings(&service.platform, spec, service.accounts.vendor_timeout)
        .ok_or_else(|| refused(true))?;
    let start = Start {
        home: codex.home,
        cwd: codex.cwd,
        env: codex.env,
        version: &|| codex.version.map(str::to_owned),
        managed: false,
    };
    resume_rights(&settings, &start).ok_or_else(|| refused(false))
}

/// The same for `role` on the account that its session is about to move to. `None`: that launch
/// names its own rights.
pub(super) fn read_on_account(
    service: &Service,
    role: &AdapterRole,
    account_id: &str,
    location: &Location,
    project: &ProjectRecord,
) -> Result<Option<ResumeRights>> {
    if !asked_for(role) {
        return Ok(None);
    }
    let cwd = location.cwd.as_path();
    let mut env = terminal_environment(service)?;
    let resolve = ResolveArgs {
        client: role.client,
        account_id: Some(account_id.to_owned()),
        role_id: None,
        project_id: Some(role.project_id.clone()),
    };
    let account = LaunchAccount::resolve(service, &resolve, cwd, &env, false, false)?;
    service.apply_codex_store(&mut env, &account.account_id)?;
    account_environment(&mut env, &account);
    let home = account.home.clone().unwrap_or_else(|| {
        let home = service.platform.paths.home();
        home.join(role.client.plain_home())
    });
    let codex = Codex {
        program: &account.program,
        version: account.client_version.as_deref(),
        env: &env,
        home: &home,
        cwd,
        trusted: location
            .checkout_root
            .then(|| project.canonical_path.as_path()),
    };
    read(service, &codex).map(Some)
}

/// `passes`: Codex gave no answer, so it may be asked again. An answer that does not say what a new
/// session would get stays the same until the person changes the settings.
fn refused(passes: bool) -> Failure {
    error(
        ErrorCode::Unsupported,
        "adehq could not read the permissions in Codex's settings, so the session was not \
         resumed: it may still have the earlier ones. Try again or start a new session.",
        passes,
        json!({"what": UNREAD, "client": AccountClient::Codex}),
    )
}

/// Codex gave no answer this time. With nobody there the resume is tried again.
pub(super) fn unanswered(failure: &Failure) -> bool {
    failure.retryable
        && failure
            .details
            .get("what")
            .is_some_and(|what| what == UNREAD)
}
