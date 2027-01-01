use std::fs::File;

use ade_platform::{
    AdeDirs, CanonicalPath, CaseSensitivity, FileId, LongPathSupport, NameProblem, PlatformError,
    Rendezvous, fake,
};
use serde_json::json;

use super::*;
use crate::{
    store::Change,
    supervisor::timestamp,
    wire::accounts::{
        Account, AccountHome, AccountKind, AccountOverage, HomeLocation, HomeOrigin, HomeState,
        Projection, ResolvedBy,
    },
};

// The portable platform fake uses path-based IDs on Windows. Return a synthetic
// volume identity that changes when the replacement directory takes the name.
pub(crate) struct SyntheticPaths {
    pub paths: Arc<dyn Paths>,
    pub profile: PathBuf,
}

impl Paths for SyntheticPaths {
    fn home(&self) -> &Path {
        self.paths.home()
    }
    fn dirs(&self) -> &AdeDirs {
        self.paths.dirs()
    }
    fn rendezvous(&self) -> Result<Rendezvous, PlatformError> {
        self.paths.rendezvous()
    }
    fn projects_root_default(&self) -> PathBuf {
        self.paths.projects_root_default()
    }
    fn ensure_private_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        self.paths.ensure_private_dir(dir)
    }
    fn ensure_private_file(&self, file: &File) -> Result<(), PlatformError> {
        self.paths.ensure_private_file(file)
    }
    fn empty_dir(&self) -> Result<PathBuf, PlatformError> {
        self.paths.empty_dir()
    }
    fn canonicalize(&self, path: &Path) -> Result<CanonicalPath, PlatformError> {
        self.paths.canonicalize(path)
    }
    fn is_within(&self, root: &CanonicalPath, path: &CanonicalPath) -> bool {
        self.paths.is_within(root, path)
    }
    fn file_id(&self, path: &Path) -> Result<FileId, PlatformError> {
        let identity = self.paths.file_id(path)?;
        if path == self.profile && path.join("directory-v2").is_file() {
            return Ok(serde_json::from_value(json!("synthetic-replacement-identity")).unwrap());
        }
        Ok(identity)
    }
    fn case_sensitivity(&self, dir: &Path) -> Result<CaseSensitivity, PlatformError> {
        self.paths.case_sensitivity(dir)
    }
    fn check_slug(&self, name: &str) -> Result<(), NameProblem> {
        self.paths.check_slug(name)
    }
    fn sync_file(&self, file: &File) -> Result<(), PlatformError> {
        self.paths.sync_file(file)
    }
    fn durable_rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError> {
        self.paths.durable_rename(from, to)
    }
    fn sync_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        self.paths.sync_dir(dir)
    }
    fn long_paths(&self) -> LongPathSupport {
        self.paths.long_paths()
    }
    fn bundled_exe(&self, name: &str) -> Result<PathBuf, PlatformError> {
        self.paths.bundled_exe(name)
    }
}

pub(crate) fn synthetic_account(
    paths: &dyn Paths,
    id: &str,
    home: &Path,
    client: AccountClient,
    at: i64,
) -> AccountRecord {
    let canonical = paths.canonicalize(home).unwrap();
    AccountRecord {
        account: Account {
            key: None,
            payer_ref: None,
            spending: None,
            id: id.into(),
            client,
            label: "Synthetic".into(),
            kind: AccountKind::Subscription,
            limit_ceiling_percent: None,
            overage: AccountOverage::Unknown,
            extra_charges: None,
            antigravity_google_cloud: false,
            home: AccountHome {
                path: home.to_str().unwrap().into(),
                canonical_path: Some(canonical.as_str().into()),
                location: HomeLocation::Elsewhere,
                origin: HomeOrigin::Adopted,
                state: HomeState::Ok,
                changed: false,
                signed_in_as: None,
            },
            is_default: false,
            sign_in: Default::default(),
            limits: None,
            ceiling: None,
            projection: Projection::None,
            projection_state: None,
            created_at: timestamp(at),
            updated_at: timestamp(at),
        },
        canonical,
        file_id: paths.file_id(home).unwrap(),
        limit_failure: None,
        charges: Default::default(),
        sole_writer_confirmed_at: None,
        created_at: at,
        updated_at: at,
        removed_at: None,
        profile_retired: false,
    }
}

#[test]
fn a_delayed_foreground_observation_does_not_follow_a_same_path_registration() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(fake::FakeConfig::new(root.path())).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
    let home = root.path().join("profile");
    fs::create_dir(&home).unwrap();
    let paths: Arc<dyn Paths> = Arc::new(SyntheticPaths {
        paths: platform.paths.clone(),
        profile: home.clone(),
    });
    let client = AccountClient::Codex;
    let mut old = synthetic_account(paths.as_ref(), "old", &home, client, 1);
    store.apply(&[Change::PutAccount(&old)]).unwrap();
    let mut foreground = ForegroundSession {
        client: ForegroundClient::Codex,
        pid: 12,
        started_ms: 2,
        cwd: root.path().into(),
        home: Some(home.clone()),
    };
    let selected = [AccountBinding {
        client,
        account_id: old.account.id.clone(),
        resolved_by: ResolvedBy::Explicit,
    }];
    let capture = |foreground: &ForegroundSession, store: &Store, selected: &[AccountBinding]| {
        Observation::capture(
            foreground,
            paths.clone(),
            &store.history_accounts().unwrap(),
            selected,
        )
    };
    let observed = capture(&foreground, &store, &selected);
    assert_eq!(
        observed.wire(&store).unwrap().account_id.as_deref(),
        Some("old")
    );

    fs::rename(&home, root.path().join("parked")).unwrap();
    fs::create_dir(&home).unwrap();
    fs::write(home.join("directory-v2"), b"").unwrap();
    assert!(!observed.current());
    assert_eq!(observed.wire(&store).unwrap().account_id, None);
    assert!(!capture(&foreground, &store, &selected).current());

    old.profile_retired = true;
    let fresh = synthetic_account(paths.as_ref(), "fresh", &home, client, 3);
    store
        .apply(&[Change::PutAccount(&old), Change::PutAccount(&fresh)])
        .unwrap();
    assert_eq!(observed.wire(&store).unwrap().account_id, None);
    assert!(!capture(&foreground, &store, &[]).current());
    foreground.started_ms = 4;
    assert_eq!(
        capture(&foreground, &store, &[])
            .account(&store)
            .unwrap()
            .as_deref(),
        Some("fresh")
    );
    assert!(!capture(&foreground, &store, &selected).current());

    let independent = root.path().join("independent");
    fs::create_dir(&independent).unwrap();
    foreground.home = Some(independent);
    let plain = capture(&foreground, &store, &selected);
    assert!(plain.current());
    assert_eq!(plain.wire(&store).unwrap().account_id, None);
}

#[test]
fn an_intact_removed_home_stays_plain_without_acquiring_an_account_later() {
    const SESSION: &str = "7f3c1f6e-8c1d-4f0e-9a52-2f2f4f0b8f11";
    const START: &str = "2026-01-01T00:00:00.000Z";
    let started_ms = parse_limit_timestamp(START).unwrap();
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(fake::FakeConfig::new(root.path())).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
    let home = root.path().join("profile");
    let cwd = root.path().join("project");
    let encoded: String = cwd
        .to_str()
        .unwrap()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    let project = home.join("projects").join(encoded);
    fs::create_dir_all(&project).unwrap();
    let transcript = project.join(format!("{SESSION}.jsonl"));
    let row = json!({
        "type": "assistant", "sessionId": SESSION, "cwd": cwd,
        "timestamp": START, "message": {"model": "synthetic"},
    });
    fs::write(&transcript, format!("{row}\n")).unwrap();
    File::options()
        .write(true)
        .open(&transcript)
        .unwrap()
        .set_modified(
            DateTime::<Utc>::from_timestamp_millis(started_ms)
                .unwrap()
                .into(),
        )
        .unwrap();
    let paths: Arc<dyn Paths> = Arc::new(SyntheticPaths {
        paths: platform.paths.clone(),
        profile: home.clone(),
    });
    let mut account = synthetic_account(
        paths.as_ref(),
        "removed",
        &home,
        AccountClient::ClaudeCode,
        1,
    );
    account.removed_at = Some(2);
    store.apply(&[Change::PutAccount(&account)]).unwrap();
    let foreground = || ForegroundSession {
        client: ForegroundClient::ClaudeCode,
        pid: 12,
        started_ms,
        cwd: cwd.clone(),
        home: Some(home.clone()),
    };
    let capture = |accounts: &[AccountRecord]| {
        Observation::capture(&foreground(), paths.clone(), accounts, &[])
    };
    let removed = store.history_accounts().unwrap();
    let observation = capture(&removed);
    assert!(observation.current());
    let mut watch = Watch::default();
    watch.refresh(Some(foreground()), Some(observation), started_ms);
    let plain = watch.current.as_ref().unwrap();
    let facts = plain.wire(&store).unwrap();
    assert_eq!(facts.session_id.as_deref(), Some(SESSION));
    assert_eq!(facts.model.as_deref(), Some("synthetic"));
    assert_eq!(facts.account_id, None);

    let mut ambiguous = removed.clone();
    let mut overlap = account.clone();
    overlap.account.id = "also-removed".into();
    ambiguous.push(overlap);
    assert!(!capture(&ambiguous).current());
    let mut retired = account.clone();
    retired.profile_retired = true;
    assert!(!capture(std::slice::from_ref(&retired)).current());

    account.removed_at = None;
    store.apply(&[Change::PutAccount(&account)]).unwrap();
    assert_eq!(plain.wire(&store).unwrap().account_id, None);
    assert_eq!(
        capture(&store.history_accounts().unwrap())
            .account(&store)
            .unwrap()
            .as_deref(),
        Some("removed")
    );

    fs::rename(&home, root.path().join("parked")).unwrap();
    fs::create_dir_all(&project).unwrap();
    fs::write(home.join("directory-v2"), b"").unwrap();
    assert!(!plain.current());
    assert!(!capture(&removed).current());
}

#[test]
fn early_process_times_require_the_applied_account_binding() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(fake::FakeConfig::new(root.path())).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
    let home = root.path().join("profile");
    fs::create_dir(&home).unwrap();
    let client = AccountClient::Codex;
    let row = synthetic_account(platform.paths.as_ref(), "selected", &home, client, 20);
    store.apply(&[Change::PutAccount(&row)]).unwrap();
    let accounts = store.history_accounts().unwrap();
    let selected = AccountBinding {
        client,
        account_id: row.account.id,
        resolved_by: ResolvedBy::Explicit,
    };

    for started_ms in [19, 20] {
        let foreground = ForegroundSession {
            client: ForegroundClient::Codex,
            pid: 12,
            started_ms,
            cwd: root.path().into(),
            home: Some(home.clone()),
        };
        let capture = |selected: &[AccountBinding]| {
            Observation::capture(&foreground, platform.paths.clone(), &accounts, selected)
        };
        assert!(!capture(&[]).current());
        assert_eq!(
            capture(std::slice::from_ref(&selected))
                .account(&store)
                .unwrap()
                .as_deref(),
            Some("selected")
        );
    }
}
