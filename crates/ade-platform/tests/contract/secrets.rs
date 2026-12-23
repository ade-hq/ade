//! Secret store, sandbox and trace rows of 9.3 (contract 1.7, 6, 7).

use std::time::Duration;

use ade_platform::{
    Interaction, PlatformError, SandboxCapability, SecretKey, SecretStoreState, SecretValue,
};

use super::harness::{Env, WAIT};

fn key(env: &Env, what: &str) -> SecretKey {
    SecretKey {
        account: format!("test:{}:{what}:{}", env.name, std::process::id()),
    }
}

fn value(bytes: &[u8]) -> SecretValue {
    SecretValue::new(bytes.to_vec()).expect("value")
}

fn available(env: &Env) -> bool {
    !matches!(
        env.platform.secrets.status(),
        SecretStoreState::Unavailable { .. }
    )
}

pub fn secrets_status_silent(env: &Env) {
    let before = env.fake_handle().map(|h| h.prompts_shown());
    let _ = env.platform.secrets.status();
    if let Some(before) = before {
        assert_eq!(
            env.fake_handle().map(|h| h.prompts_shown()),
            Some(before),
            "no prompt"
        );
    }
    if env.lock_secrets(true) {
        assert!(matches!(
            env.platform.secrets.status(),
            SecretStoreState::Locked
        ));
        env.lock_secrets(false);
    }
}

pub fn secrets_round_trip(env: &Env) {
    if !available(env) {
        return;
    }
    let secrets = &env.platform.secrets;
    let k = key(env, "round");
    secrets
        .set(&k, "ADE test", &value(b"one"), Interaction::NotAllowed)
        .expect("set");
    let got = secrets
        .get(&k, Interaction::NotAllowed)
        .expect("get")
        .expect("present");
    assert_eq!(got.expose(), b"one");
    secrets
        .set(&k, "ADE test", &value(b"two"), Interaction::NotAllowed)
        .expect("replace");
    let got = secrets
        .get(&k, Interaction::NotAllowed)
        .expect("get")
        .expect("present");
    assert_eq!(got.expose(), b"two");
    assert!(secrets.delete(&k, Interaction::NotAllowed).expect("delete"));
    assert!(
        !secrets
            .delete(&k, Interaction::NotAllowed)
            .expect("delete again")
    );
    assert!(
        secrets
            .get(&k, Interaction::NotAllowed)
            .expect("get")
            .is_none()
    );
}

pub fn secrets_locked_not_allowed(env: &Env) {
    if !env.lock_secrets(true) {
        return;
    }
    let err = env
        .platform
        .secrets
        .get(&key(env, "locked"), Interaction::NotAllowed)
        .expect_err("locked");
    assert!(matches!(
        err,
        PlatformError::SecretStore {
            state: SecretStoreState::Locked
        }
    ));
    env.lock_secrets(false);
}

pub fn secrets_prompt_dismissed(env: &Env) {
    let Some(handle) = env.fake_handle() else {
        return; // A test prompter needs the throwaway keyring of LX (L2).
    };
    handle.set_faults(|f| f.secrets.prompt = ade_platform::fake::PromptAnswer::Dismiss);
    handle.lock_secrets(true);
    let err = env
        .platform
        .secrets
        .get(&key(env, "dismissed"), Interaction::Allowed)
        .expect_err("dismissed");
    assert_eq!(err.code(), "user_denied");
    assert!(handle.prompts_shown() >= 1);
    handle.set_faults(|f| f.secrets.prompt = ade_platform::fake::PromptAnswer::Accept);
    assert!(
        env.platform
            .secrets
            .get(&key(env, "dismissed"), Interaction::Allowed)
            .is_ok()
    );
}

pub fn secrets_size_cap(env: &Env) {
    assert!(SecretValue::new(vec![1; SecretValue::MAX_LEN]).is_ok());
    assert_eq!(
        SecretValue::new(vec![1; SecretValue::MAX_LEN + 1])
            .err()
            .map(|e| e.code()),
        Some("invalid_input")
    );
    if !available(env) {
        return;
    }
    let k = key(env, "cap");
    env.platform
        .secrets
        .set(
            &k,
            "ADE test",
            &value(&[7; SecretValue::MAX_LEN]),
            Interaction::NotAllowed,
        )
        .expect("the cap fits every OS");
    let got = env
        .platform
        .secrets
        .get(&k, Interaction::NotAllowed)
        .expect("get")
        .expect("present");
    assert_eq!(got.len(), SecretValue::MAX_LEN);
    env.platform
        .secrets
        .delete(&k, Interaction::NotAllowed)
        .expect("delete");
}

pub fn secrets_list_partial(env: &Env) {
    if !available(env) {
        return;
    }
    let k = key(env, "listed");
    env.platform
        .secrets
        .set(&k, "ADE test", &value(b"x"), Interaction::NotAllowed)
        .expect("set");
    let list = env
        .platform
        .secrets
        .list(Interaction::NotAllowed)
        .expect("list");
    assert!(list.keys.contains(&k));
    assert!(!list.partial);
    if env.lock_secrets(true) {
        let list = env
            .platform
            .secrets
            .list(Interaction::NotAllowed)
            .expect("list");
        assert!(list.partial, "locked entries were skipped");
        env.lock_secrets(false);
    }
    env.platform
        .secrets
        .delete(&k, Interaction::NotAllowed)
        .expect("delete");
}

pub fn secrets_canary_not_in_errors_or_traces(env: &Env) {
    let canary = format!("canary-{}-{}", std::process::id(), env.name);
    let secret = value(canary.as_bytes());
    assert!(!format!("{secret:?}").contains(&canary));
    assert!(!format!("{secret}").contains(&canary));
    if available(env) {
        let k = key(env, "canary");
        env.platform
            .secrets
            .set(&k, "ADE test", &secret, Interaction::NotAllowed)
            .expect("set");
        let err = env.platform.secrets.get(
            &SecretKey {
                account: String::new(),
            },
            Interaction::NotAllowed,
        );
        if let Err(e) = err {
            assert!(!format!("{e} {e:?}").contains(&canary));
        }
        env.platform
            .secrets
            .delete(&k, Interaction::NotAllowed)
            .expect("delete");
    }
    // The canary as a child's argument and environment value never reaches the trace.
    let mut spec = env.spec(&["--exit", "0", &canary]);
    spec.env.set("ADE_TEST_CANARY", canary.as_str());
    assert!(!format!("{spec:?}").contains(&canary));
    let sink = std::sync::Arc::new(super::harness::Collect::default());
    if let Ok(child) = env
        .platform
        .pty
        .spawn(&spec, super::harness::size(80, 24), sink.clone())
    {
        let _ = child.tree.wait(WAIT);
        let _ = sink.wait_closed(WAIT);
    }
    for line in env.trace.lines() {
        assert!(!line.contains(&canary), "{line}");
    }
}

pub fn sandbox_none_in_s1(env: &Env) {
    let spec = env.spec(&["--exit", "0"]);
    let profile = ade_platform::SandboxProfile {
        mounts: Vec::new(),
        network: ade_platform::NetworkPolicy::None,
        die_with_parent: true,
    };
    // Linux now implements the hook. The S1 fake and unsupported platforms
    // still have to reject the same request.
    #[cfg(target_os = "linux")]
    if env.fake_handle().is_none() {
        let SandboxCapability::Bubblewrap { program, .. } = env.platform.sandbox.capability()
        else {
            panic!("Linux runner requires Bubblewrap");
        };
        let wrapped = env
            .platform
            .sandbox
            .wrap(&spec, &profile)
            .expect("wrap the native spec");
        assert_eq!(wrapped.program, program);
        assert!(wrapped.args.iter().any(|arg| arg == "--unshare-net"));
        assert!(wrapped.args.iter().any(|arg| arg == "--die-with-parent"));
        assert_eq!(wrapped.cwd, spec.cwd);
        assert_eq!(wrapped.tag, spec.tag);
        return;
    }
    assert!(matches!(
        env.platform.sandbox.capability(),
        SandboxCapability::None { .. }
    ));
    assert_eq!(
        env.platform
            .sandbox
            .wrap(&spec, &profile)
            .err()
            .map(|e| e.code()),
        Some("unsupported")
    );
}

pub fn trace_file_lines(env: &Env) {
    let (child, sink) = env.spawn_pty(&["--echo"]);
    assert!(sink.wait_bytes(b"ready", WAIT));
    let mut input = child.input;
    input.write(b"secret-typed-text\n", WAIT).expect("write");
    child
        .control
        .resize(super::harness::size(100, 30))
        .expect("resize");
    child.control.close(Duration::from_secs(1)).expect("close");
    let lines = env.trace.lines();
    assert!(!lines.is_empty());
    for line in &lines {
        assert!(!line.contains('\n'));
        let json: serde_json::Value = serde_json::from_str(line).expect("one JSON object per line");
        assert!(json["stage"].is_string() && json["tag"].is_string() && json["at_us"].is_u64());
        assert!(
            !line.contains("secret-typed-text") && !line.contains("ready"),
            "{line}"
        );
    }
    for stage in ["spawn_begin", "reader_started", "close_begin", "close_end"] {
        assert!(
            lines
                .iter()
                .any(|l| l.contains(&format!("\"stage\":\"{stage}\""))),
            "{stage}"
        );
    }
}

pub fn trace_never_blocks(env: &Env) {
    // PTY output keeps flowing while the trace is written, and `flush` answers within its timeout.
    // The stalled-file half (a writer that never drains: `Dropped`, `complete: false`, then
    // `written + dropped == target`) is the unit test `stalled_writer_drops_and_flush_reports_it` in
    // src/trace.rs: ADE_PLATFORM_TRACE is process-wide and cannot be set safely from parallel tests.
    let (child, sink) = env.spawn_pty(&["--flood", "262144", "--no-read"]);
    assert!(sink.wait(WAIT, |s| s.bytes.len() >= 262_144));
    let timeout = Duration::from_millis(500);
    let started = std::time::Instant::now();
    let mark = env.platform.trace.flush(timeout);
    assert!(started.elapsed() <= timeout + super::harness::SLACK);
    assert_eq!(mark.complete, mark.written + mark.dropped == mark.target);
    let _ = child.control.close(Duration::from_secs(1));
}
