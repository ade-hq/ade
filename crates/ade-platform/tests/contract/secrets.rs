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

#[cfg(windows)]
pub mod windows {
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        ERROR_NO_SUCH_LOGON_SESSION, ERROR_NOT_FOUND, GetLastError,
    };
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    };
    use zeroize::Zeroize;

    use super::*;
    use crate::suite::harness::native;

    fn wide(name: &str) -> Vec<u16> {
        name.encode_utf16().chain([0]).collect()
    }

    // Read without going through ADE. Keep only the type and persistence,
    // and wipe the Windows buffer even though these entries contain test data.
    fn native_read(target: &[u16]) -> Result<Option<(u32, u32)>, u32> {
        let mut entry = ptr::null_mut();
        unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut entry) == 0 {
                return match GetLastError() {
                    ERROR_NOT_FOUND => Ok(None),
                    error => Err(error),
                };
            }
            let credential = &*entry;
            let metadata = (credential.Type, credential.Persist);
            if credential.CredentialBlobSize != 0 {
                std::slice::from_raw_parts_mut(
                    credential.CredentialBlob,
                    credential.CredentialBlobSize as usize,
                )
                .zeroize();
            }
            CredFree(entry.cast());
            Ok(Some(metadata))
        }
    }

    struct Entry(Vec<u16>);

    impl Entry {
        fn new(name: &str) -> Self {
            let target = wide(name);
            assert_eq!(
                native_read(&target),
                Ok(None),
                "fixture target already exists"
            );
            Self(target)
        }

        fn ade(key: &SecretKey) -> Self {
            Self::new(&format!("ADE/{}", key.account))
        }

        fn write_foreign(&mut self) {
            let mut blob = [3_u8];
            let credential = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: self.0.as_mut_ptr(),
                CredentialBlob: blob.as_mut_ptr(),
                CredentialBlobSize: blob.len() as u32,
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                ..Default::default()
            };
            let saved = unsafe { CredWriteW(&credential, 0) } != 0;
            blob.zeroize();
            assert!(saved, "write foreign fixture");
        }
    }

    impl Drop for Entry {
        fn drop(&mut self) {
            if unsafe { CredDeleteW(self.0.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
                let error = unsafe { GetLastError() };
                if error != ERROR_NOT_FOUND {
                    assert!(std::thread::panicking(), "fixture cleanup failed: {error}");
                    eprintln!("fixture cleanup also failed: {error}");
                }
            }
        }
    }

    fn has_credential_set(env: &Env) -> bool {
        match native_read(&wide("ADE/")) {
            Ok(_) => true,
            Err(ERROR_NO_SUCH_LOGON_SESSION) => {
                assert!(matches!(
                    env.platform
                        .secrets
                        .get(&key(env, "unavailable"), Interaction::NotAllowed),
                    Err(PlatformError::SecretStore {
                        state: SecretStoreState::Unavailable { .. }
                    })
                ));
                println!(
                    "DID NOTHING {}: Windows has no credential set (1312)",
                    env.name
                );
                false
            }
            Err(error) => panic!("unexpected error checking the credential set: {error}"),
        }
    }

    pub fn windows_secret_status(env: &Env) {
        let store = &env.platform.secrets;
        let present = has_credential_set(env);
        if present {
            assert_eq!(store.status(), SecretStoreState::Available);
            secrets_status_silent(env);
            println!("RAN {}: Windows credential set is present", env.name);
        } else {
            assert!(matches!(
                store.status(),
                SecretStoreState::Unavailable { .. }
            ));
            let k = key(env, "unavailable");
            for mode in [Interaction::Allowed, Interaction::NotAllowed] {
                let errors = [
                    store.get(&k, mode).unwrap_err(),
                    store.set(&k, "ADE test", &value(b"x"), mode).unwrap_err(),
                    store.delete(&k, mode).unwrap_err(),
                    store.list(mode).unwrap_err(),
                ];
                assert!(errors.iter().all(|error| matches!(
                    error,
                    PlatformError::SecretStore {
                        state: SecretStoreState::Unavailable { .. }
                    }
                )));
            }
            println!("RAN Windows Unavailable: status, get, set, delete and list");
        }
        println!("DID NOTHING secrets_locked_not_allowed: Windows has no unlock prompt");
        println!("DID NOTHING secrets_prompt_dismissed: Windows has no prompt to dismiss");
    }

    pub fn windows_secret_round_trip(env: &Env) {
        if !has_credential_set(env) {
            return;
        }
        let key = key(env, "round");
        let _cleanup = Entry::ade(&key);
        assert_eq!(env.platform.secrets.status(), SecretStoreState::Available);
        secrets_round_trip(env);
        println!("RAN {}: put, read, replace, delete and missing", env.name);
    }

    pub fn windows_secret_size_cap(env: &Env) {
        if !has_credential_set(env) {
            return;
        }
        let _cleanup = Entry::ade(&key(env, "cap"));
        assert_eq!(env.platform.secrets.status(), SecretStoreState::Available);
        secrets_size_cap(env);
        println!("RAN {}: 2048 bytes stored and read, 2049 refused", env.name);
    }

    pub fn windows_secret_list(env: &Env) {
        if !has_credential_set(env) {
            return;
        }
        let _cleanup = Entry::ade(&key(env, "listed"));
        assert_eq!(env.platform.secrets.status(), SecretStoreState::Available);
        secrets_list_partial(env);
        println!("RAN {}: ADE entry listed, partial is false", env.name);
    }

    pub fn windows_secret_redaction_and_invalid_ids(env: &Env) {
        if !has_credential_set(env) {
            return;
        }
        let _cleanup = Entry::ade(&key(env, "canary"));
        let store = &env.platform.secrets;
        assert_eq!(store.status(), SecretStoreState::Available);
        secrets_canary_not_in_errors_or_traces(env);

        let canary = format!("canary-{}", std::process::id());
        let secret = value(canary.as_bytes());
        assert!(!format!("{secret:?} {secret}").contains(&canary));
        let truncated = key(env, "nul").account;
        let with_nul = format!("{truncated}\0id");
        let _empty_cleanup = Entry::new("ADE/");
        let _nul_cleanup = Entry::new(&format!("ADE/{truncated}"));
        for account in ["", &with_nul] {
            let k = SecretKey {
                account: account.into(),
            };
            let errors = [
                store
                    .set(&k, "ADE test", &secret, Interaction::Allowed)
                    .unwrap_err(),
                store.get(&k, Interaction::Allowed).unwrap_err(),
                store.delete(&k, Interaction::Allowed).unwrap_err(),
            ];
            for error in errors {
                assert_eq!(error.code(), "invalid_input");
                assert!(!format!("{error:?} {error}").contains(&canary));
            }
        }
        println!(
            "RAN {}: empty and NUL ids refused, canary absent from formatting and trace",
            env.name
        );
    }

    pub fn windows_secret_rejects_invalid_labels_and_long_targets(env: &Env) {
        if !has_credential_set(env) {
            return;
        }
        let store = &env.platform.secrets;
        let key = key(env, "label-bounds");
        let cleanup = Entry::ade(&key);
        let secret = value(b"fixture");
        let maximum_label = format!("{}x", "\u{10000}".repeat(127));
        for label in [
            format!("{maximum_label}x"),
            format!("{maximum_label}xx"),
            "label\0suffix".to_owned(),
        ] {
            let error = store
                .set(&key, &label, &secret, Interaction::NotAllowed)
                .unwrap_err();
            assert!(
                matches!(
                    error,
                    PlatformError::InvalidInput {
                        what: "secret label",
                        ..
                    }
                ),
                "{error}"
            );
            assert_eq!(native_read(&cleanup.0), Ok(None));
        }
        store
            .set(&key, &maximum_label, &secret, Interaction::NotAllowed)
            .expect("255 UTF-16 code units fit");
        assert_eq!(
            native_read(&cleanup.0),
            Ok(Some((CRED_TYPE_GENERIC, CRED_PERSIST_LOCAL_MACHINE)))
        );

        let oversized = SecretKey {
            account: "a".repeat(32_764),
        };
        for error in [
            store.get(&oversized, Interaction::NotAllowed).unwrap_err(),
            store
                .set(&oversized, "fixture", &secret, Interaction::NotAllowed)
                .unwrap_err(),
            store
                .delete(&oversized, Interaction::NotAllowed)
                .unwrap_err(),
        ] {
            assert!(
                matches!(
                    error,
                    PlatformError::InvalidInput {
                        what: "secret key",
                        ..
                    }
                ),
                "{error}"
            );
        }
        println!("RAN {}: Windows label and target bounds", env.name);
    }

    pub fn windows_secret_two_instances_and_foreign(env: &Env) {
        if !has_credential_set(env) {
            return;
        }
        let k = key(env, "shared-ключ");
        let ade = Entry::ade(&k);
        let mut foreign = Entry::new(&format!("ADE-foreign/{}", k.account));
        foreign.write_foreign();
        let first = &env.platform.secrets;
        let other = native("windows_secret_other_instance");
        let second = &other.platform.secrets;
        first
            .set(&k, "ADE test", &value(b"shared"), Interaction::Allowed)
            .expect("allowed set");
        assert_eq!(
            native_read(&ade.0),
            Ok(Some((CRED_TYPE_GENERIC, CRED_PERSIST_LOCAL_MACHINE)))
        );
        for mode in [Interaction::Allowed, Interaction::NotAllowed] {
            let got = second
                .get(&k, mode)
                .expect("shared get")
                .expect("shared present");
            assert!(got.expose() == b"shared", "shared value changed");
            let list = second.list(mode).expect("shared list");
            assert!(!list.partial);
            let matching: Vec<_> = list
                .keys
                .iter()
                .filter(|key| key.account.ends_with(&k.account))
                .collect();
            assert_eq!(matching, [&k]);
        }
        assert!(
            second
                .delete(&k, Interaction::Allowed)
                .expect("shared delete")
        );
        assert!(
            first
                .get(&k, Interaction::Allowed)
                .expect("shared missing")
                .is_none()
        );
        assert_eq!(
            native_read(&foreign.0),
            Ok(Some((CRED_TYPE_GENERIC, CRED_PERSIST_LOCAL_MACHINE)))
        );
        println!(
            "RAN {}: generic ADE target, local persistence, both modes, two instances, foreign stays",
            env.name
        );
    }

    pub fn windows_secret_concurrent_fixture_writes(env: &Env) {
        use std::sync::Barrier;
        use std::thread;
        use windows_sys::Win32::System::Com::CoCreateGuid;
        use windows_sys::core::GUID;

        const THREADS: usize = 8;
        const ROUNDS: usize = 32;
        const FIXTURES: usize = THREADS * ROUNDS;
        const MODE: Interaction = Interaction::NotAllowed;

        let mut guid = GUID::default();
        // SAFETY: guid is writable storage for the Windows-generated fixture ID.
        assert_eq!(unsafe { CoCreateGuid(&mut guid) }, 0, "create fixture ID");
        let run_id = format!(
            "{:08x}{:04x}{:04x}{:016x}",
            guid.data1,
            guid.data2,
            guid.data3,
            u64::from_be_bytes(guid.data4)
        );
        let fixtures: Vec<_> = (0..FIXTURES)
            .map(|index| {
                let key = key(env, &format!("{run_id}:{index}"));
                (key, value(&index.to_le_bytes()))
            })
            .collect();

        let store = env.platform.secrets.as_ref();
        for (key, _) in &fixtures {
            match store.get(key, MODE) {
                Ok(None) => {}
                Err(PlatformError::SecretStore {
                    state: SecretStoreState::Unavailable { .. },
                }) => {
                    println!("DID NOTHING {}: Windows has no credential set", env.name);
                    return;
                }
                _ => panic!("could not confirm the synthetic fixture target is absent"),
            }
        }

        let other = native("windows_secret_concurrent_fixture_writes_other");
        let stores = [store, other.platform.secrets.as_ref()];
        let start_round = Barrier::new(THREADS);
        let label = format!("{}x", "\u{10000}".repeat(127));
        let (writes, reads, deletes) = thread::scope(|scope| {
            let start_round = &start_round;
            let label = &label;
            let mut workers = Vec::with_capacity(THREADS);
            let (batches, _) = fixtures.as_chunks::<ROUNDS>();
            for (index, batch) in batches.iter().enumerate() {
                let store = stores[index % stores.len()];
                workers.push(scope.spawn(move || {
                    let mut writes = 0;
                    let mut reads = 0;
                    let mut deletes = 0;
                    for (key, expected) in batch {
                        start_round.wait();
                        writes += usize::from(store.set(key, label, expected, MODE).is_ok());
                        reads += usize::from(matches!(
                            store.get(key, MODE),
                            Ok(Some(stored)) if stored.expose() == expected.expose()
                        ));
                        deletes += usize::from(matches!(store.delete(key, MODE), Ok(true)));
                    }
                    (writes, reads, deletes)
                }));
            }

            let mut counts = (0, 0, 0);
            for worker in workers {
                let (writes, reads, deletes) = worker.join().expect("join fixture worker");
                counts.0 += writes;
                counts.1 += reads;
                counts.2 += deletes;
            }
            counts
        });

        let mut unconfirmed_absence = 0;
        for (key, _) in &fixtures {
            if !matches!(store.get(key, MODE), Ok(None)) {
                unconfirmed_absence += 1;
                let _ = store.delete(key, MODE);
            }
        }
        assert!(
            (writes, reads, deletes, unconfirmed_absence) == (FIXTURES, FIXTURES, FIXTURES, 0),
            "synthetic fixtures: wrote {writes}/{FIXTURES}, matched {reads}/{FIXTURES}, \
             deleted {deletes}/{FIXTURES}, absence unconfirmed for {unconfirmed_absence}"
        );
        println!(
            "RAN {}: verified concurrent mutations of {FIXTURES} fixtures",
            env.name
        );
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ProbeReadback {
        Matched,
        Missing,
        Mismatched,
        WriteFailed,
        ReadFailed,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ProbeCleanup {
        Deleted,
        Missing,
        Failed,
    }

    fn probe_mutation<T>(locked: bool, operation: impl FnOnce() -> T) -> T {
        static MUTATIONS: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = locked.then(|| MUTATIONS.lock().expect("probe mutation lock"));
        operation()
    }

    fn probe_secret_arm(
        store: &dyn ade_platform::SecretStore,
        run_id: &str,
        label: &str,
        arm: &str,
        locked: bool,
    ) -> bool {
        const THREADS: usize = 8;
        const ROUNDS: usize = 256;
        const MODE: Interaction = Interaction::NotAllowed;

        let fixtures: Vec<_> = (0..THREADS * ROUNDS)
            .map(|index| {
                let account = format!("test:ade-1163:{run_id}:{}:{index}", u8::from(locked));
                let target = wide(&format!("ADE/{account}"));
                let payload = format!("fixture:{}:{index:04}", u8::from(locked));
                (SecretKey { account }, target, value(payload.as_bytes()))
            })
            .collect();

        println!(
            "ADE-1163 arm={arm} start threads={THREADS} rounds={ROUNDS} planned={}",
            fixtures.len()
        );
        let mut preflight_occupied = 0;
        let mut preflight_failed = 0;
        for (_, target, _) in &fixtures {
            match native_read(target) {
                Ok(None) => {}
                Ok(Some(_)) => preflight_occupied += 1,
                Err(_) => preflight_failed += 1,
            }
        }

        let mut results = Vec::new();
        let mut cleanup_retried = 0;
        let mut cleanup_remaining = 0;
        let mut cleanup_unverified = 0;
        if preflight_occupied == 0 && preflight_failed == 0 {
            let start_round = std::sync::Barrier::new(THREADS);
            results = std::thread::scope(|scope| {
                let start_round = &start_round;
                let threads: Vec<_> = fixtures
                    .as_chunks::<ROUNDS>()
                    .0
                    .iter()
                    .map(|batch| {
                        scope.spawn(move || {
                            batch
                                .iter()
                                .map(|(key, _, expected)| {
                                    start_round.wait();
                                    let write = probe_mutation(locked, || {
                                        store.set(key, label, expected, MODE)
                                    });
                                    let readback = match write {
                                        Ok(()) => match store.get(key, MODE) {
                                            Ok(Some(got)) if got.expose() == expected.expose() => {
                                                ProbeReadback::Matched
                                            }
                                            Ok(Some(_)) => ProbeReadback::Mismatched,
                                            Ok(None) => ProbeReadback::Missing,
                                            Err(_) => ProbeReadback::ReadFailed,
                                        },
                                        Err(_) => ProbeReadback::WriteFailed,
                                    };
                                    let cleanup =
                                        match probe_mutation(locked, || store.delete(key, MODE)) {
                                            Ok(true) => ProbeCleanup::Deleted,
                                            Ok(false) => ProbeCleanup::Missing,
                                            Err(_) => ProbeCleanup::Failed,
                                        };
                                    (readback, cleanup)
                                })
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                threads
                    .into_iter()
                    .flat_map(|thread| thread.join().expect("probe thread"))
                    .collect()
            });

            // Verify absence after all measured mutations. Any recovery stays visible.
            for (key, target, _) in &fixtures {
                if !matches!(native_read(target), Ok(None)) {
                    cleanup_retried += 1;
                    let _ = probe_mutation(locked, || store.delete(key, MODE));
                    match native_read(target) {
                        Ok(None) => {}
                        Ok(Some(_)) => cleanup_remaining += 1,
                        Err(_) => cleanup_unverified += 1,
                    }
                }
            }
        }

        let readbacks = |outcome| results.iter().filter(|row| row.0 == outcome).count();
        let cleanups = |outcome| results.iter().filter(|row| row.1 == outcome).count();
        let attempted = results.len();
        let succeeded = readbacks(ProbeReadback::Matched);
        let missing = readbacks(ProbeReadback::Missing);
        let mismatched = readbacks(ProbeReadback::Mismatched);
        let write_failed = readbacks(ProbeReadback::WriteFailed);
        let read_failed = readbacks(ProbeReadback::ReadFailed);
        let failed = write_failed + read_failed;
        let cleanup_deleted = cleanups(ProbeCleanup::Deleted);
        let cleanup_missing = cleanups(ProbeCleanup::Missing);
        let cleanup_failed = cleanups(ProbeCleanup::Failed);
        println!(
            "ADE-1163 arm={arm} totals attempted={attempted} succeeded={succeeded} missing={missing} \
             mismatched={mismatched} failed={failed} write_failed={write_failed} read_failed={read_failed} \
             cleanup_attempted={attempted} cleanup_deleted={cleanup_deleted} cleanup_missing={cleanup_missing} \
             cleanup_failed={cleanup_failed} cleanup_retried={cleanup_retried} \
             cleanup_remaining={cleanup_remaining} cleanup_unverified={cleanup_unverified} \
             preflight_occupied={preflight_occupied} preflight_failed={preflight_failed}"
        );

        succeeded == fixtures.len() && cleanup_deleted == fixtures.len() && cleanup_retried == 0
    }

    pub fn windows_secret_mutations_probe(env: &Env, locked: bool) {
        use windows_sys::Win32::System::Com::CoCreateGuid;
        use windows_sys::core::GUID;

        let mut guid = GUID::default();
        // SAFETY: guid is writable storage for the Windows-generated run ID.
        assert_eq!(unsafe { CoCreateGuid(&mut guid) }, 0, "probe run ID");
        let run_id = format!(
            "{:08x}{:04x}{:04x}{:016x}",
            guid.data1,
            guid.data2,
            guid.data3,
            u64::from_be_bytes(guid.data4)
        );
        let label = format!("{}x", "\u{10000}".repeat(127));
        let store = env.platform.secrets.as_ref();
        let arm = if locked { "locked" } else { "concurrent" };
        assert!(
            probe_secret_arm(store, &run_id, &label, arm, locked),
            "ADE-1163 arm={arm} failed; see arm totals"
        );
    }
}
