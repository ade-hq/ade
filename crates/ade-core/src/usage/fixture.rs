//! A core with a store the tests seed with SQL, so each test states the rows it needs.

use std::{sync::Arc, sync::Mutex, time::Duration};

use ade_platform::fake::{FakeConfig, platform};
use rusqlite::params;
use tempfile::TempDir;

use crate::{
    ipc,
    pty::Manager,
    store::Store,
    supervisor::Service,
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountLimitReading, AccountLimitWindow, AccountSignIn,
            LimitSource, LimitVerdict, SignInState,
        },
        agents::AdapterTokens,
    },
};

pub(crate) struct Fixture {
    pub(crate) service: Service,
    scratch: TempDir,
}

pub(crate) struct AccountSpec {
    pub(crate) id: &'static str,
    pub(crate) client: AccountClient,
    pub(crate) label: &'static str,
    pub(crate) kind: AccountKind,
    pub(crate) is_default: bool,
    pub(crate) created_at: i64,
    pub(crate) sign_in: AccountSignIn,
    pub(crate) ceiling: Option<u8>,
    pub(crate) reading: Option<AccountLimitReading>,
}

impl AccountSpec {
    pub(crate) fn new(id: &'static str, client: AccountClient, created_at: i64) -> Self {
        let method = (client == AccountClient::ClaudeCode).then(|| "claude.ai".to_owned());
        Self {
            id,
            client,
            label: id,
            kind: AccountKind::Subscription,
            is_default: false,
            created_at,
            sign_in: AccountSignIn {
                state: SignInState::SignedIn,
                method,
                ..AccountSignIn::default()
            },
            ceiling: None,
            reading: None,
        }
    }
}

pub(crate) struct BucketSpec {
    pub(crate) terminal: &'static str,
    pub(crate) generation: i64,
    pub(crate) session: &'static str,
    pub(crate) model: &'static str,
    pub(crate) hour: i64,
    pub(crate) project: &'static str,
    pub(crate) role: &'static str,
    pub(crate) client: AccountClient,
    pub(crate) account: Option<&'static str>,
    /// Input, cache read, cache write and output tokens.
    pub(crate) tokens: [u64; 4],
    pub(crate) reasoning: Option<u64>,
}

impl BucketSpec {
    pub(crate) fn new(
        project: &'static str,
        role: &'static str,
        account: Option<&'static str>,
        model: &'static str,
        hour: i64,
        tokens: [u64; 4],
    ) -> Self {
        Self {
            terminal: "t-default",
            generation: 1,
            session: "s-default",
            model,
            hour,
            project,
            role,
            client: AccountClient::ClaudeCode,
            account,
            tokens,
            reasoning: None,
        }
    }
}

pub(crate) fn window(name: &str, used: Option<f64>, resets_at: Option<i64>) -> AccountLimitWindow {
    AccountLimitWindow {
        model: None,
        name: name.into(),
        used_percent: used.and_then(serde_json::Number::from_f64),
        resets_at: resets_at.map(crate::supervisor::timestamp),
        window_minutes: None,
        reached: false,
        read_at: None,
    }
}

pub(crate) fn reading(
    source: LimitSource,
    read_at: i64,
    verdict: LimitVerdict,
    windows: Vec<AccountLimitWindow>,
) -> AccountLimitReading {
    AccountLimitReading {
        codex_credits: None,
        codex_reset_grants: None,
        source,
        read_at: crate::supervisor::timestamp(read_at),
        verdict,
        windows,
        incomplete: false,
        set_aside: Vec::new(),
    }
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(scratch.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        store
            .connection()
            .pragma_update(None, "foreign_keys", false)
            .unwrap();
        let root = platform.paths.canonicalize(scratch.path()).unwrap();
        let service = Service::new(
            platform,
            guard,
            root,
            ipc::default_limits(),
            Manager::new(2_097_152, 1000, Duration::from_secs(3)),
        )
        .unwrap();
        *service.store.write().unwrap() = Some(Arc::new(Mutex::new(store)));
        Self { service, scratch }
    }

    pub(crate) fn with<R>(&self, read: impl FnOnce(&Store) -> R) -> R {
        let handle = self.service.store_handle().unwrap();
        let store = handle.lock().unwrap();
        read(&store)
    }

    fn execute(&self, sql: &str, params: impl rusqlite::Params) {
        self.with(|store| store.connection().execute(sql, params).unwrap());
    }

    /// A real directory and its canonical path and file id, as the store keeps them.
    fn real(&self, name: &str) -> (String, String) {
        let path = self.scratch.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        let paths = self.service.platform.paths.as_ref();
        let canonical = paths.canonicalize(&path).unwrap();
        let file_id = serde_json::to_value(paths.file_id(&path).unwrap()).unwrap();
        (
            canonical.as_str().to_owned(),
            file_id.as_str().unwrap().to_owned(),
        )
    }

    pub(crate) fn project(&self, id: &str, added_at: i64, removed: bool) {
        let (path, file_id) = self.real(&format!("project-{id}"));
        let (common, common_id) = self.real(&format!("project-{id}/.git"));
        self.execute(
            "INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir,
              common_dir_file_id, default_branch, state, added_at, updated_at, removed_at)
             VALUES (?1, ?1, ?2, ?3, ?3, ?4, ?5, ?6, 'main', 'ok', ?7, ?7, ?8)",
            params![
                id,
                format!("name-{id}"),
                path,
                file_id,
                common,
                common_id,
                added_at,
                removed.then_some(added_at + 1)
            ],
        );
    }

    pub(crate) fn account(&self, spec: AccountSpec) {
        let (home, file_id) = self.real(&format!("home-{}", spec.id));
        let client = serde_json::to_value(spec.client).unwrap();
        let kind = serde_json::to_value(spec.kind).unwrap();
        self.execute(
            "INSERT INTO accounts (id, client, label, kind, overage, home_path, home_canonical,
              home_file_id, home_location, home_origin, is_default, projection, sign_in,
              created_at, updated_at, limit_ceiling_percent)
             VALUES (?1, ?2, ?3, ?4, 'none', ?5, ?5, ?6, 'ade', 'created', ?7, 'none', ?8, ?9, ?9, ?10)",
            params![
                spec.id,
                client.as_str().unwrap(),
                spec.label,
                kind.as_str().unwrap(),
                home,
                file_id,
                spec.is_default,
                serde_json::to_string(&spec.sign_in).unwrap(),
                spec.created_at,
                spec.ceiling
            ],
        );
        if let Some(reading) = &spec.reading {
            self.execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, 0)",
                params![spec.id, serde_json::to_string(reading).unwrap()],
            );
        }
    }

    pub(crate) fn role(&self, id: &str, project: &str, key: &str, title: &str, removed: bool) {
        self.execute(
            "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at, removed_at)
             VALUES (?1, ?2, ?3, ?4, 'claude_code', 'never_started', 0, 0, ?5)",
            params![id, project, key, title, removed.then_some(1)],
        );
    }

    /// A role tab with one generation, `generation`, launched on `account`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn tab(
        &self,
        terminal: &str,
        project: &str,
        role: Option<&str>,
        state: &str,
        generation: i64,
        client: AccountClient,
        account: Option<&str>,
        (started_at, ended_at): (i64, Option<i64>),
    ) {
        self.execute(
            "INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args,
              env_names, cols, rows, state, generation, position, created_at, updated_at, role_id)
             VALUES (?1, ?2, '/', '/', 'sh', '[]', '[]', 80, 24, ?3, ?4, 0, 0, 0, ?5)",
            params![terminal, project, state, generation, role],
        );
        let launch = serde_json::json!({
            "client": client,
            "account_id": account,
        });
        self.execute(
            "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
              core_instance, started_at, ended_at, launch)
             VALUES (?1, ?2, 'running', 'boot', 'unknown', '/', 'instance', ?3, ?4, ?5)",
            params![
                terminal,
                generation,
                started_at,
                ended_at,
                launch.to_string()
            ],
        );
    }

    pub(crate) fn bucket(&self, spec: BucketSpec) {
        let client = serde_json::to_value(spec.client).unwrap();
        let [input, cache_read, cache_write, output] = spec.tokens;
        let tokens = AdapterTokens {
            input_tokens: input,
            cache_read_tokens: cache_read,
            cache_write_tokens: cache_write,
            output_tokens: output,
            reasoning_tokens: spec.reasoning,
        };
        self.execute(
            "INSERT INTO usage_buckets (terminal_id, generation, session_id, model, hour, project_id,
              role_id, client, account_id, input_tokens, cache_read_tokens, cache_write_tokens,
              output_tokens, reasoning_tokens, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 'transcript')",
            params![
                spec.terminal,
                spec.generation,
                spec.session,
                spec.model,
                spec.hour,
                spec.project,
                spec.role,
                client.as_str().unwrap(),
                spec.account,
                tokens.input_tokens as i64,
                tokens.cache_read_tokens as i64,
                tokens.cache_write_tokens as i64,
                tokens.output_tokens as i64,
                tokens.reasoning_tokens.map(|value| value as i64),
            ],
        );
    }

    pub(crate) fn role_account(&self, role: &str, client: AccountClient, account: &str) {
        let client = serde_json::to_value(client).unwrap();
        self.execute(
            "INSERT INTO role_accounts (role_id, client, account_id) VALUES (?1, ?2, ?3)",
            params![role, client.as_str().unwrap(), account],
        );
    }

    pub(crate) fn allow(&self, project: &str, account: &str, position: i64) {
        self.execute(
            "INSERT INTO project_accounts (project_id, account_id, position) VALUES (?1, ?2, ?3)",
            params![project, account, position],
        );
    }

    pub(crate) fn share_limit(&self, project: &str, percent: Option<i64>) {
        self.execute(
            "INSERT INTO project_account_settings (project_id, auto_move, limit_share_percent)
             VALUES (?1, 0, ?2)",
            params![project, percent],
        );
    }

    pub(crate) fn block_probe(&self, account: &str) {
        self.execute(
            "INSERT INTO claude_usage_probe_blocks (account_id, cli_version) VALUES (?1, ?2)",
            params![account, crate::accounts::limits::CLAUDE_USAGE_VERSION],
        );
    }
}

/// A rate entry for a test table; `prices` are input, cache write, cache read and output.
pub(crate) fn rate(
    id: &str,
    client: AccountClient,
    model: &str,
    from: &str,
    prices: [u64; 4],
    lower_bound: bool,
) -> crate::wire::usage::UsageRate {
    use crate::wire::usage::{UsageCurrency, UsageMicros, UsageRate};
    UsageRate {
        id: id.into(),
        client,
        model: model.into(),
        from: from.into(),
        currency: UsageCurrency::Usd,
        source: "https://example.invalid/pricing".into(),
        read_on: "2026-12-12".into(),
        evidence: "Test entry".into(),
        id_source: None,
        archive: None,
        archived_on: None,
        lower_bound,
        note: lower_bound.then(|| "test".to_owned()),
        micros_per_mtok: UsageMicros {
            input: prices[0],
            cache_write: prices[1],
            cache_read: prices[2],
            output: prices[3],
        },
    }
}

pub(crate) fn table(rates: Vec<crate::wire::usage::UsageRate>) -> super::rates::RateTable {
    super::rates::RateTable::new(super::rates::RateFile { version: 1, rates })
}
