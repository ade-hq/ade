use std::io::ErrorKind;

use serde_json::json;

use super::{error, internal};
use crate::{
    claude::Generation,
    homes::{codex_hooks, codex_process, fs::StdFs},
    supervisor::Service,
    wire::{
        agents::{
            AccountClient, AdapterNote, AdapterVerification, CodexDialogueSetup,
            CodexHookSetupState, ConfigureCodexArgs, ConfigureCodexChange,
        },
        common::{Error, ErrorCode},
    },
};

impl Service {
    pub(super) fn codex_setup(&self, generation: &Generation, managed: bool) -> CodexDialogueSetup {
        let paths = &self.platform.paths;
        let fs = StdFs::new(paths.clone());
        let launch_shape = generation.binding.notes.contains(&AdapterNote::LaunchShape);
        let file_setup = || {
            codex_hooks::dialogue_setup(
                &fs,
                &generation.home,
                &paths.dirs().data,
                !managed,
                launch_shape,
            )
        };
        let mut setup = if generation.codex_scoped_hooks {
            let mut scoped =
                codex_hooks::scoped_dialogue_setup(&fs, &generation.home, launch_shape);
            // Codex also loads the kept file. Its still-approved definitions
            // can report while the owner has not reviewed the new source.
            if scoped.state == CodexHookSetupState::ApprovalNeeded
                && file_setup().state == CodexHookSetupState::ApprovalRecorded
            {
                scoped.state = CodexHookSetupState::ApprovalRecorded;
            }
            scoped
        } else {
            file_setup()
        };
        if setup.launch_shape {
            setup.launcher_selected = self.preferred_codex_launcher().is_some();
            if !setup.launcher_selected
                && let Ok(env) = self.platform.shells.base_environment(false)
            {
                setup.launcher = codex_process::alternative_launcher(&self.platform, &env.env)
                    .and_then(|path| path.into_os_string().into_string().ok());
            }
        }
        setup
    }

    pub(super) fn configure_codex(
        &self,
        args: &ConfigureCodexArgs,
    ) -> Result<CodexDialogueSetup, Error<ErrorCode>> {
        let (generation, managed) = self.dialogue_generation(&args.terminal_id, true)?;
        if generation.binding.client != AccountClient::Codex
            || generation.binding.session.verification != AdapterVerification::Pending
        {
            return Err(setup_changed());
        }
        let setup = self.codex_setup(&generation, managed);
        match &args.change {
            ConfigureCodexChange::AddHooks { revision } => {
                if setup.hook_revision.as_ref() != Some(revision) {
                    return Err(setup_changed());
                }
                let core = std::env::current_exe().map_err(|_| internal())?;
                codex_hooks::install_kept(
                    self.platform.paths.clone(),
                    &generation.home,
                    &core,
                    revision,
                )
                .map_err(|failure| match failure.kind() {
                    ErrorKind::AlreadyExists => setup_changed(),
                    _ => internal(),
                })?;
            }
            ConfigureCodexChange::UseLauncher { path } => {
                if setup.launcher.as_ref() != Some(path) {
                    return Err(setup_changed());
                }
                self.ui_preference("codex_launcher", None, Some(json!(path)))?;
            }
        }
        Ok(self.codex_setup(&generation, managed))
    }
}

fn setup_changed() -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "Codex setup changed. Check it again.",
        false,
        json!({"state": "codex_setup_changed"}),
    )
}
