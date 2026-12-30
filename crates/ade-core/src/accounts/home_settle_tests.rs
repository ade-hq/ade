//! A folder whose number differs from the stored one: who takes it, and what it costs (accounts.md
//! 1.3). The start of the core and the passes after it are called here one by one.

use std::sync::atomic::{AtomicUsize, Ordering};

use ade_platform::fake::{Event, FakeConfig, FakeHandle, ProcCtx, platform};
use tempfile::TempDir;

use super::*;
use crate::{
    supervisor::dispatch_tests::FixtureShells,
    wire::accounts::{AccountLimitReading, SignInSource},
};

const PERSON: &str = "person@example.invalid";

/// What the fake Codex answers about the folder it is started for.
#[derive(Clone, Copy)]
enum Codex {
    Holds(&'static str),
    /// It ends without an answer, as with no network.
    Fails,
}

struct World {
    service: Service,
    fake: FakeHandle,
    answer: Arc<Mutex<Codex>>,
    runs: Arc<AtomicUsize>,
    temp: TempDir,
}

impl World {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let (mut platform, fake) = platform(FakeConfig::new(temp.path())).unwrap();
        // On the PATH of this world alone: the vendor's folder is another one on Windows.
        let bin = temp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let program = bin.join("codex");
        fs::write(&program, "fixture").unwrap();
        let mut env = platform.shells.base_environment(false).unwrap().env;
        env.set("PATH", &bin);
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells,
            git: Some((bin.join("git"), env)),
            refresh_pause: None,
        });
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let root = platform.paths.canonicalize(temp.path()).unwrap();
        let answer = Arc::new(Mutex::new(Codex::Holds(PERSON)));
        let runs = Arc::new(AtomicUsize::new(0));
        let (answering, counted) = (answer.clone(), runs.clone());
        fake.register_program(
            &program,
            Arc::new(move |ctx, _| {
                counted.fetch_add(1, Ordering::SeqCst);
                let answer = *answering.lock().unwrap();
                match answer {
                    Codex::Holds(email) => tell(&ctx, email),
                    Codex::Fails => ctx.exit(1),
                }
            }),
        );
        let service = Service::new(
            platform,
            guard,
            root,
            crate::ipc::default_limits(),
            crate::pty::Manager::new(8192, 32, Duration::from_secs(1)),
        )
        .unwrap();
        *service.store.write().unwrap() = Some(Arc::new(Mutex::new(store)));
        Self {
            service,
            fake,
            answer,
            runs,
            temp,
        }
    }

    /// A signed-in default account with a ceiling and a stored reading, in a folder of its own.
    fn account(&self) -> AccountRecord {
        let home = self.temp.path().join("registered-home");
        fs::create_dir(&home).unwrap();
        let service = &self.service;
        let mut row = new_account(
            AccountClient::Codex,
            "Work".into(),
            AccountKind::Subscription,
            service
                .inspect_home_metadata(home.to_str().unwrap(), AccountClient::Codex, "test", false)
                .unwrap(),
            now(),
        );
        row.account.is_default = true;
        row.account.limit_ceiling_percent = Some(80);
        row.account.sign_in.state = SignInState::SignedIn;
        row.account.sign_in.source = SignInSource::VendorStatus;
        row.account.sign_in.method = Some("chatgpt".into());
        row.account.sign_in.identity = Some(PERSON.into());
        row.account.sign_in.plan = Some("pro".into());
        self.put(&row);
        let reading: AccountLimitReading = serde_json::from_value(json!({
            "source": "codex_app_server", "read_at": "2026-01-01T00:00:00.000Z", "verdict": "room",
            "windows": [{"name": "codex.primary", "used_percent": 23,
                         "resets_at": "2100-01-01T00:00:00.000Z", "window_minutes": 300,
                         "reached": false}],
        }))
        .unwrap();
        let store = service.store_handle().unwrap();
        assert!(
            store
                .lock()
                .unwrap()
                .save_account_limits(&mut row, Some(reading), now())
                .unwrap()
        );
        self.stored(&row)
    }

    fn put(&self, row: &AccountRecord) {
        let store = self.service.store_handle().unwrap();
        let mut store = store.lock().unwrap();
        store.change_accounts(&[Change::PutAccount(row)]).unwrap();
    }

    fn stored(&self, row: &AccountRecord) -> AccountRecord {
        let store = self.service.store_handle().unwrap();
        let store = store.lock().unwrap();
        store.account(&row.account.id).unwrap().unwrap()
    }

    /// What the start of the core does before its recovery, and beside it afterwards.
    fn start(&self) {
        let store = self.service.store_handle().unwrap();
        self.service
            .renumber_homes(&mut store.lock().unwrap())
            .unwrap();
        self.service.settle_homes();
    }

    fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }

    fn shown(&self, row: &AccountRecord) -> Account {
        self.service.account_view(self.stored(row))
    }

    fn refusal(&self, row: &AccountRecord) -> serde_json::Value {
        let refused = self.service.require_account_home(&self.stored(row));
        json!(refused.unwrap_err().details)["reason"].clone()
    }
}

fn tell(ctx: &ProcCtx, email: &str) {
    let mut asked = Vec::new();
    while !String::from_utf8_lossy(&asked).contains("account/read") {
        let greeted = !asked.is_empty();
        let Ok(Event::Input(bytes)) = ctx.next_event(true, Duration::from_secs(5)) else {
            return;
        };
        asked.extend(bytes);
        if !greeted {
            let _ = ctx.write_out(b"{\"id\":0,\"result\":{\"userAgent\":\"fixture\"}}\n");
        }
    }
    let result = json!({"requiresOpenaiAuth": true,
        "account": {"type": "chatgpt", "email": email, "planType": "pro"}});
    let _ = ctx.write_out(format!("{}\n", json!({"id": 1, "result": result})).as_bytes());
}

fn number(id: &str) -> FileId {
    serde_json::from_value(json!(id)).unwrap()
}

/// The same folder as an earlier start of the machine numbered it.
fn on_another_disk(id: &FileId) -> FileId {
    let (_, object) = id.as_str().split_once(':').unwrap();
    number(&format!("another-disk:{object}"))
}

/// Everything about the account that a check of its folder could overwrite.
fn kept(row: &AccountRecord) -> serde_json::Value {
    json!({
        "account": row.account, "file_id": row.file_id, "canonical": row.canonical,
        "updated_at": row.updated_at,
    })
}

#[test]
fn a_renumbered_disk_changes_the_number_alone_and_starts_no_client() {
    let world = World::new();
    let mut row = world.account();
    let present = row.file_id.clone();
    row.file_id = on_another_disk(&present);
    world.put(&row);
    // Even before the number is stored nothing refuses the folder.
    assert!(world.service.require_account_home(&row).is_ok());

    world.start();
    let healed = world.stored(&row);
    assert_eq!(healed.file_id, present);
    assert_eq!(healed.account.sign_in, row.account.sign_in);
    assert_eq!(healed.account.limits, row.account.limits);
    assert!(!world.shown(&row).home.changed);
    assert_eq!(world.runs(), 0);
}

#[test]
fn removed_and_retired_registrations_are_renumbered_too() {
    let world = World::new();
    let mut row = world.account();
    let present = row.file_id.clone();
    row.file_id = on_another_disk(&present);
    row.removed_at = Some(now());
    row.account.is_default = false;
    world.put(&row);
    let mut retired = row.clone();
    retired.account.id = Uuid::now_v7().to_string();
    retired.profile_retired = true;
    world.put(&retired);

    world.start();
    let store = world.service.store_handle().unwrap();
    let store = store.lock().unwrap();
    let rows = store.history_accounts().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.file_id == present));
    assert!(store.retired_profile_identity(&present).unwrap());
}

#[test]
fn a_restored_folder_with_the_same_person_comes_back_by_itself() {
    let world = World::new();
    let mut row = world.account();
    let present = row.file_id.clone();
    row.file_id = number("another-disk:former-folder");
    world.put(&row);
    assert_eq!(world.refusal(&row), "home_changed");

    world.start();
    let healed = world.stored(&row);
    assert_eq!(healed.file_id, present);
    assert_eq!(healed.account.id, row.account.id);
    assert_eq!(healed.account.label, "Work");
    assert!(healed.account.is_default);
    assert_eq!(healed.account.limit_ceiling_percent, Some(80));
    assert_eq!(healed.account.sign_in.identity.as_deref(), Some(PERSON));
    assert_eq!(healed.account.limits, row.account.limits);
    assert!(world.service.require_account_home(&healed).is_ok());
    assert_eq!(world.runs(), 1);
}

#[test]
fn a_foreign_folder_is_asked_about_once_and_overwrites_nothing() {
    let world = World::new();
    let mut row = world.account();
    row.file_id = number("another-disk:former-folder");
    world.put(&row);
    let before = kept(&world.stored(&row));
    *world.answer.lock().unwrap() = Codex::Holds("somebody-else@example.invalid");

    world.start();
    for _ in 0..3 {
        assert!(world.shown(&row).home.changed);
        assert_eq!(world.refusal(&row), "home_changed");
        world.service.settle_homes();
    }
    assert_eq!(world.runs(), 1);
    assert_eq!(kept(&world.stored(&row)), before);
}

/// The page can say who is there and whom the account was recorded for.
#[test]
fn another_person_in_the_folder_is_named_until_the_press_or_a_new_folder() {
    const OTHER: &str = "somebody-else@example.invalid";
    let world = World::new();
    let mut row = world.account();
    row.file_id = number("another-disk:former-folder");
    world.put(&row);
    *world.answer.lock().unwrap() = Codex::Holds(OTHER);
    assert_eq!(world.shown(&row).home.signed_in_as, None);

    world.start();
    let shown = world.shown(&row);
    assert_eq!(shown.home.signed_in_as.as_deref(), Some(OTHER));
    assert_eq!(shown.sign_in.identity.as_deref(), Some(PERSON));
    // It is never stored: another run of the core has to ask.
    assert_eq!(world.stored(&row).account.home.signed_in_as, None);

    // One more folder at the path, whose client says nothing.
    let home = PathBuf::from(&row.account.home.path);
    fs::rename(&home, home.with_extension("former")).unwrap();
    fs::create_dir(&home).unwrap();
    // On Windows the fake numbers a folder by its path, so this one would have the former number.
    let new = (
        row.canonical.as_path().to_owned(),
        number("disk:new-folder"),
    );
    world
        .fake
        .set_faults(|faults| faults.paths.file_id_override = Some(new));
    *world.answer.lock().unwrap() = Codex::Fails;
    let shown = world.shown(&row);
    assert!(shown.home.changed);
    assert_eq!(shown.home.signed_in_as, None);
    world.service.settle_homes();
    assert_eq!(world.runs(), 2);
    assert_eq!(world.shown(&row).home.signed_in_as, None);

    *world.answer.lock().unwrap() = Codex::Holds(OTHER);
    let taken = world.service.same_account(&row.account.id, None).unwrap();
    assert!(!taken.account.home.changed);
    assert_eq!(taken.account.home.signed_in_as, None);
    assert_eq!(taken.account.sign_in.identity.as_deref(), Some(OTHER));
}

/// No answer says neither «the same» nor «another»: the account waits for the person.
#[test]
fn a_check_that_cannot_be_done_leaves_the_account_to_the_press() {
    let world = World::new();
    let mut row = world.account();
    let present = row.file_id.clone();
    row.file_id = number("another-disk:former-folder");
    world.put(&row);
    let before = kept(&world.stored(&row));
    *world.answer.lock().unwrap() = Codex::Fails;

    world.start();
    world.service.settle_homes();
    assert_eq!(world.runs(), 1);
    assert_eq!(kept(&world.stored(&row)), before);
    let shown = world.shown(&row);
    assert!(shown.home.changed);
    assert_eq!(shown.home.signed_in_as, None);
    assert_eq!(world.refusal(&row), "home_changed");

    *world.answer.lock().unwrap() = Codex::Holds(PERSON);
    let taken = world.service.same_account(&row.account.id, None).unwrap();
    assert_eq!(world.runs(), 2);
    assert!(!taken.account.home.changed);
    assert_eq!(taken.account.sign_in.state, SignInState::SignedIn);
    let healed = world.stored(&row);
    assert_eq!(healed.file_id, present);
    assert_eq!(healed.account.limits, row.account.limits);
}

/// The answer of a slow check was compared with the person recorded when it began.
#[test]
fn a_person_recorded_during_the_check_is_not_overwritten_by_it() {
    let world = World::new();
    let mut row = world.account();
    row.file_id = number("another-disk:former-folder");
    world.put(&row);
    let mut newer = row.clone();
    newer.account.sign_in.identity = Some("somebody-else@example.invalid".into());

    let mut recorded = None;
    let answer = world.service.rebind_home(&row, None, |_| {
        world.put(&newer);
        recorded = Some(kept(&world.stored(&row)));
        true
    });
    assert!(answer.unwrap().unwrap().account.home.changed);
    assert_eq!(world.runs(), 1);
    assert_eq!(Some(kept(&world.stored(&row))), recorded);
}

#[test]
fn a_folder_on_a_disk_that_is_mounted_late_is_missing_and_then_heals() {
    let world = World::new();
    let mut row = world.account();
    let present = row.file_id.clone();
    row.file_id = on_another_disk(&present);
    world.put(&row);
    let home = PathBuf::from(&row.account.home.path);
    let away = home.with_extension("away");
    fs::rename(&home, &away).unwrap();

    world.start();
    assert_eq!(world.refusal(&row), "home_missing");
    let shown = world.shown(&row);
    assert_eq!(shown.home.state, HomeState::Missing);
    assert!(!shown.home.changed);

    fs::rename(&away, &home).unwrap();
    world.service.settle_homes();
    assert_eq!(world.stored(&row).file_id, present);
    assert_eq!(world.shown(&row).home.state, HomeState::Ok);
    assert_eq!(world.runs(), 0);
}

#[test]
fn the_press_does_not_take_a_folder_that_belongs_to_another_registration() {
    let world = World::new();
    let mut row = world.account();
    let present = row.file_id.clone();
    row.file_id = number("another-disk:former-folder");
    world.put(&row);
    let mut retired = row.clone();
    retired.account.id = Uuid::now_v7().to_string();
    retired.account.is_default = false;
    retired.removed_at = Some(now());
    retired.profile_retired = true;
    retired.file_id = present;
    world.put(&retired);

    let refused = world.service.same_account(&row.account.id, None);
    assert_eq!(refused.unwrap_err().details["state"], "profile_retired");
    assert_eq!(world.runs(), 0);
    assert_eq!(world.stored(&row).file_id, row.file_id);
}
