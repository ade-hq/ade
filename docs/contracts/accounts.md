# ADE accounts contract: client accounts, homes, the default account and moving a session (S10)

Task ADE-14, 2026-12-09. Contract only: no product code. Every S10 card builds against it (section 8). It extends `docs/contracts/core-ipc.md` (the wire envelope, operation conventions, idempotency, errors and events, cited as "core-ipc N") and uses `docs/contracts/platform.md` (paths, shells and environment, the secret store, cited as "platform N"). ADE-15 (client adapters) owns how each client is started, resumed, stopped and read on screen; this contract owns which account a start uses, what the account record holds and how a session changes account. Where they meet, section 6 names the shared definitions.

Words: "client" here is an agent CLI ADE starts (Claude Code, Codex, Qwen Code, Antigravity CLI), not a protocol client; a protocol client is a "view" (the window, the phone, the CLI). "Home" is the folder a client keeps its settings, history and sign-in in. "Must" binds the implementation.

Decision 45 applies throughout: no sandboxed homes and no installer verification of ADE's own beyond what each vendor ships. There is no card for sandboxed homes (section 8).

Vendor facts are cited inline to the vendor's page or source, all read on 2026-12-09; section 10 lists them with the versions read. Anything not found in a vendor source is marked "not documented" and becomes a research item or an unknown, never a guess.

## 1. The account registry

### 1.1 One registry in the core

The core keeps every account in its store (section 7); the desktop window, every terminal tab and the phone take accounts from it and from nowhere else. Views read accounts through the operations of section 6 and the `accounts` topic; nothing outside the core keeps its own list. A `claude` or `codex` typed in any terminal, inside or outside ADE, uses the client's default home unless its home variable is set, and ADE's default account for that client is registered on that same home where the owner wants them to agree (2.3, 3.2).

### 1.2 Clients

| Client (`AccountClient`) | Program | Home variable | Default home | Credentials kept by the client | Several accounts at once |
| --- | --- | --- | --- | --- | --- |
| `claude_code` | `claude` | `CLAUDE_CONFIG_DIR`: "Override the configuration directory (default: `~/.claude`). All settings, session history, and plugins are stored under this path", "Useful for running multiple accounts side by side" ([env-vars](https://code.claude.com/docs/en/env-vars)) | `~/.claude` plus `~/.claude.json` beside it; on Windows `%USERPROFILE%\.claude` ([settings](https://code.claude.com/docs/en/settings)). With the variable set, `.claude.json` moves inside the directory too ([claude-directory](https://code.claude.com/docs/en/claude-directory)) | Linux: `<home>/.credentials.json`, mode 0600; macOS: Keychain, "keys the macOS Keychain entry to that directory" when the variable is set; Windows: `.credentials.json` under the home ([authentication, credential management](https://code.claude.com/docs/en/authentication#credential-management)) | yes: "give each account its own configuration directory" ([authentication, multiple accounts](https://code.claude.com/docs/en/authentication#log-in-with-multiple-accounts)); exception: "Separate directories don't keep two Claude Console sign-ins without an API key apart, because Claude Code stores that kind of sign-in outside the configuration directory" (same section), and that keyless sign-in also "signs you out of any claude.ai login stored on the machine" ([authentication, sign in without an API key](https://code.claude.com/docs/en/authentication#sign-in-without-an-api-key)). ADE never runs or recommends it (1.8) |
| `codex` | `codex` | `CODEX_HOME`: "Sets the root for Codex state, including config, auth, logs, sessions, skills ... If you set it, the directory must already exist" ([environment variables](https://learn.chatgpt.com/docs/config-file/environment-variables)) | `~/.codex` | `cli_auth_credentials_store`: `file` (`auth.json` under `CODEX_HOME`), `keyring`, `auto`, `ephemeral` ([auth, credential storage](https://learn.chatgpt.com/docs/auth#credential-storage)); the keyring entry is keyed by a SHA-256 of the canonical `CODEX_HOME` (`compute_store_key`, [storage.rs at rust-v0.175.0](https://github.com/openai/codex/blob/rust-v0.175.0/codex-rs/login/src/auth/storage.rs)) | yes, one home per account, file or keyring alike (same sources); on Windows the default keyring backend is `Secrets`: the credentials stay in an encrypted file under the home and only that file's passphrase goes into Credential Manager (service `codex`, account `secrets\|<16 hex of the home hash>`), so no home's credentials are only in the keyring there (ADE-88 section 3.2, `codex-types.rs` at rust-v0.177.0) |
| `qwen_code` | `qwen` | `QWEN_HOME`: "Customizes the global configuration directory (default: `~/.qwen`)", "Stores credentials, settings, memory, skills, and other global state" ([settings.md at v0.29.7](https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/configuration/settings.md)) | `~/.qwen` (`getGlobalQwenDir`, [storage.ts at v0.29.7](https://github.com/QwenLM/qwen-code/blob/v0.29.7/packages/core/src/config/storage.ts)) | Qwen OAuth in `<QWEN_HOME>/oauth_creds.json` (`getOAuthCredsPath`, same file); API keys in `settings.json` or `<QWEN_HOME>/.env` ([auth.md at v0.29.7](https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/configuration/auth.md)) | yes, one `QWEN_HOME` per account (same sources) |
| `antigravity` | `agy` | none documented: the CLI reference, settings, install and troubleshooting pages name no home variable ([CLI reference](https://antigravity.google/docs/cli/reference)) | `~/.gemini/antigravity-cli` (its `settings.json`, [CLI settings and tips](https://antigravity.google/docs/cli/using)) | the OS keyring: "Apple Keychain, Linux secret-service through D-Bus, or Windows Credential Manager" ([troubleshooting](https://antigravity.google/docs/cli/troubleshooting)) | no: to switch, "sign out of Antigravity (run `/logout` in the Antigravity CLI), then sign in again" ([Workspace accounts](https://antigravity.google/docs/workspace)). ADE keeps one Antigravity account (`single_account_client`) on the plain home until Google documents a separation (research card S10-m), and cannot create a relocated Antigravity home (2.4). The keyring sign-in belongs to the OS user and is shared with the Antigravity App and its IDE extensions: a sign-in made in the App changes the account the CLI uses, and the other way round (ADE-88 section 3.4, [Authenticate](https://antigravity.google/docs/install)). So the one ADE account for `agy` can change under ADE without any ADE action, and the check of 1.5 is what shows it |

### 1.3 The account record

`Account` in `common.schema.json`. Fields: `id`; `client`; `label` (the owner's name for it, 1 to 80 characters, default "<client> <n>" or the identity the client reports); `kind` (1.4); `overage` (`AccountOverage`: `none`, `possible` or `unknown`, 1.4); `home` (`AccountHome`: display and canonical path, `location` `client_default`, `ade` or `elsewhere`, `origin` `adopted` or `created`, `state` `ok`, `missing` or `not_a_directory`); `is_default` (1.6); `sign_in` (`AccountSignIn`, 1.5); `limits` (the last `AccountLimitReading`, section 4, or null); `projection` (2.5); `created_at`, `updated_at`.

Rules:

- One live account per canonical home path and client. Registering a home that a live account already has gives `already_exists`; a removed account on the same home comes back (`outcome: restored`), keeping its id.
- `home.location` is `client_default` exactly when the canonical home equals the canonical default home of 1.2 for the user the core runs as; `ade` when it lies inside ADE's accounts folder (2.4); `elsewhere` otherwise (a home the owner made by hand, another tool's profile folder).
- `home.state` is refreshed on every read of the account and before every launch: `missing` when the path no longer exists, `not_a_directory` when it is a file. A launch with such a home fails with `account_unusable` (`reason: "home_missing"`).
- The record never holds a credential, a token or a key, nor a hash of one.

### 1.4 Kinds and metered accounts

| `kind` | Meaning | Examples from the vendors |
| --- | --- | --- |
| `subscription` | A plan with included usage that renews on a schedule. | Claude Pro, Max, Ultra, Team, Enterprise (subscription OAuth from `/login`, [authentication precedence](https://code.claude.com/docs/en/authentication#authentication-precedence)); ChatGPT sign-in for Codex ([auth](https://learn.chatgpt.com/docs/auth)); Qwen OAuth with a Plus or Pro subscription, Alibaba Cloud Coding Plan ("weekly quota included"); Antigravity Free, Google AI Pro and Ultra ([Workspace accounts](https://antigravity.google/docs/workspace)) |
| `api_key` | Pay per use against a key. | Claude Console API key; `codex login --with-api-key`, "OpenAI bills API key usage through your OpenAI Platform account at standard API rates" ([auth](https://learn.chatgpt.com/docs/auth)); QwenCloud or ModelStudio Standard API Key ("pay-as-you-go"); a Gemini API key for Antigravity ([install](https://antigravity.google/docs/install)) |
| `prepaid` | Credit bought ahead and spent per use. | QwenCloud and ModelStudio Token Plan (a monthly credit quota with usage-based billing); Antigravity AI credits bought outside a plan ([CLI AI credits](https://antigravity.google/docs/cli/credits)) |

Non-metered is a positive determination, never a default: `kind` is `subscription` and `overage` is `none`. Everything else counts as metered: `api_key`, `prepaid`, and a subscription whose `overage` is `possible` or `unknown`. A move uses the same determination plus the sign-in the client reports at the time (5.3).

`overage` says whether a subscription can spend money past its plan:

- Claude usage credits "let you keep working past your plan's usage limit" ([costs](https://code.claude.com/docs/en/costs#add-usage-credits-to-your-subscription)).
- ChatGPT plans used by Codex: "If you continue using ChatGPT Work or Codex after your included allowance is exhausted, available credits can be used automatically", and automatic reload buys new credits when the balance drops below a minimum ([OpenAI help, using credits for flexible usage](https://help.openai.com/en/articles/12642688-using-credits-for-flexible-usage-in-chatgpt-personal-plans)); "After you reach your included limits, available credits let you continue working" ([Codex pricing](https://learn.chatgpt.com/docs/pricing)).
- Antigravity's `useG1Credits` "Uses your AI credits for model requests after your plan's quota runs out" ([CLI reference](https://antigravity.google/docs/cli/reference)).

Who sets it:

- A new account starts with `overage: unknown`.
- Only the owner sets `none`, in `account.register`, `account.create` or `account.update`. The dialog asks in plain words whether the owner has checked that the account has no usage credits or credit balance, no automatic reload and no overage switch on, and says that ADE moves sessions onto it only on that answer: until S4 enforces a project spend cap, no move lands on any other account (5.1). ADE never sets `none` itself.
- ADE sets `possible` itself on evidence and tells the owner: a Claude `rate_limit_event` with `overageEnabled: true` ([Agent SDK TypeScript, SDKRateLimitEvent](https://code.claude.com/docs/en/agent-sdk/typescript)), or `useG1Credits: true` in the Antigravity settings file (a setting, not a credential). The core reads that one key from `<home>/settings.json` (at most 1 MiB, only the boolean `true` counts; the rest of the file is not kept) at every sign-in check of 1.5, and sets `possible` from `unknown` and from the owner's `none`: the file says the opposite of what that answer assumed, and a move lands only on `none` (5.1). The account editor (`account.update`) keeps `possible` when it saves `none` while the setting is on; with the setting off the owner's `none` is accepted and stands. The owner can also set `possible`.

ADE proposes `kind` from what the client reports (1.5): Claude `authMethod` `claude.ai` or `oauth_token` gives `subscription`, `api_key` or `api_key_helper` gives `api_key`, `third_party` gives `api_key` (a cloud provider bills it); Codex `account.type` `chatgpt` gives `subscription`, `apiKey` gives `api_key`. The owner confirms or changes it; for Qwen and Antigravity the owner picks it.

### 1.5 Verifying sign-in, per client

ADE learns the sign-in only from the client's own status output or from presence of the client's credential file, never by opening a credential. Each check runs the client as a piped child of the core (`ProcessSupervisor::spawn_piped`, platform 1.5) with the account's environment (3.2), bounded at `vendor_command_timeout_ms` (15,000); a timeout or an unparsable answer leaves the state `unknown`. stdin is the null device (`PipedStdio { stdin: false, .. }`) for every probe except the Codex app-server probe below. stdout is parsed in memory; only the fields named below are kept, and nothing of it is logged. A check made for a move runs in the tab's working directory (5.3); other checks run in the home. The check of a folder that has no account yet (`account.probe_home`, 2.2) runs the same commands and is the only one that returns a Claude Code `email` and `subscriptionType`, for display.

| Client | Check | Result |
| --- | --- | --- |
| `claude_code` | `claude auth status`: "Show authentication status as JSON ... Exits with code 0 if logged in, 1 if not. The JSON includes a `configDirectory` field" (v2.1.268+), "`authMethod` ... one of `none`, `claude.ai`, `oauth_token`, `api_key`, `api_key_helper`, or `third_party`", "From v2.1.318, its `loginExpiresAt` field" ([CLI reference](https://code.claude.com/docs/en/cli-reference)) | `configDirectory` must equal the account's home (canonical comparison); a mismatch means the environment did not take effect and the state is `unknown` with the check logged as a defect. Exit 0: `signed_in`, `method` = `authMethod`, `expires_at` = `loginExpiresAt`. Exit 1: `signed_out`. A `loginExpiresAt` in the past: `expired`. A Claude Code older than v2.1.268 gives no `configDirectory`: `unknown` |
| `codex` | `codex app-server` over stdio (the probe below), `account/read` with `refreshToken: false`, which returns `account` null or `{type: "chatgpt", email, planType}`, `{type: "apiKey"}` and others ([app-server, auth](https://learn.chatgpt.com/docs/app-server)). `codex login status` "to see the active authentication method" ([auth](https://learn.chatgpt.com/docs/auth)) has no documented machine format, so ADE does not parse it | `account` non-null: `signed_in`, `method` = `type`, `identity` = `email`, `plan` = `planType`. Null with `requiresOpenaiAuth: true`: `signed_out`. The app-server is marked `[experimental]` in `codex --help` (0.175.0); a failure there is `unknown` |
| `qwen_code` | none: the `qwen auth` command "has been removed", and checking current authentication is "Run `/doctor` inside Qwen Code" ([auth.md](https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/configuration/auth.md)) | `configured` with `source: credential_present` when `<home>/oauth_creds.json` exists (tested for existence only: the file is never opened, so no content of it is read or kept); else `unknown`. The core runs this presence check when a Qwen account is registered or created, when its sign-in tab's process exits (1.8), and before a launch when the stored check is older than 10 minutes, like the other clients' refresh. A launch here is a shell tab's binding, and the start or relaunch of a role on the account: a role runs the check before it resolves the account, and only when the selected account is of the role's client (an account of another client is refused with `client_mismatch` and is not probed), so that the resolution and the stored state follow the folder as it is now (a sign-in made outside ADE shows as `configured`; a credential file that is gone shows as `unknown`, and the reading is dropped by the rule of 4.3). It runs it on the account's home and nothing else, and it stores only the typed state; `method`, `identity`, `plan` and `expires_at` stay null, since the file is not read. A session that ends with "Your login credentials are no longer valid. Run /auth to sign in again." (`SUBSCRIPTION_SIGN_IN_REQUIRED_MESSAGE`, [subscription-errors.ts](https://github.com/QwenLM/qwen-code/blob/v0.29.7/packages/core/src/qwen/subscription-errors.ts)), reported by the adapter (the exact string in a `StopFailure` hook's `error_details`, adapters.md 6.4; not recorded from a real subscription), sets `expired` with `source: session`. A `Notification` `auth_success` of the running session (the owner ran `/auth`) or a successful turn lifts that mark, back to `configured` with `credential_present` when `<home>/oauth_creds.json` exists and to `unknown` otherwise (adapters.md 6.4). The presence check above never lifts the mark by itself, because a file that existed before the message says nothing about the sign-in. The one exception is the check after the account's sign-in tab (1.8): an `expired` mark with `source: session` is lifted when `<home>/oauth_creds.json` was modified after the mark's `checked_at`, read from the file's metadata alone (modification time), because Qwen Code rewrites that file when `/auth` completes. Without this, a launch on an `expired` account is refused (3.1) and no session could ever report the success that lifts the mark. A sign-in tab that ends with the file untouched leaves the mark. `account.check_sign_in` and `account.probe_home` stay unavailable for this client (`unsupported`) |
| `antigravity` | `agy usage --json` (v1.5.22+) ([/usage](https://antigravity.google/docs/cli/commands/usage)); headless runs use "your cached credentials" and one "that isn't already authenticated exits with an `authentication required` error" ([headless](https://antigravity.google/docs/cli/headless)) | The command runs in the base environment without the key and Cloud variables of 1.7, from an empty directory, after `agy --version` shows 1.5.22 or later (an older or unreadable version, a missing client, a home that is gone, or a non-subscription account: `unknown`, nothing is run). stdout is one JSON envelope (qualified on 2026-12-11 on Linux, ADE-106: one run, exit 0, `status` `SUCCESS`, `num_turns` 0, zero tokens, `command.data.groups[].buckets[]`; fixture `tests/fixtures/antigravity/usage/recorded.json`). Exit 0 with a complete report of that shape: `signed_in`, `source: vendor_status`, and `method`, `identity`, `plan` and `expires_at` stay null, since the report names no account. Every other outcome is `unknown` and never `signed_out`: a non-zero exit, `status` `ERROR`, an `error` text such as `authentication required`, an unparsable body, a report that has a turn or a token, and the same text on exit 0. No failure of `agy usage` was recorded: no run was made signed out, because the sign-in lives in the OS keyring, which Antigravity cannot relocate, and signing the owner out was not allowed. The headless page's `authentication required` error is therefore kept as a derived fixture of the unknown case, and `signed_out` for Antigravity waits for a recorded failure (card S10-k stays open for it). A false `signed_out` would refuse the owner's launches with `account_unusable`; an `unknown` refuses nothing. The error text is not shown to the owner yet: `AccountSignIn` has no field for it, and adding one is a wire change for a later card. One run gives the sign-in and the reading together: a complete report stores `signed_in` and its windows in one write, and any other outcome stores `unknown` and drops the stored reading, so the quota of another Google account signed in under the same home is never kept (the report names no account, so the identity cannot tell them apart). "The `agy usage` command isn't available when you sign in with a Gemini API key" (same page): such an account stays `unknown` |

The Codex app-server probe. The app-server takes newline-delimited JSON on stdin and answers on stdout, and "Clients must send a single `initialize` request per transport connection before invoking any other method on that connection, then acknowledge with an `initialized` notification. Requests sent before initialization receive a `Not initialized` error" ([app-server, initialization](https://learn.chatgpt.com/docs/app-server#initialization)). So this probe alone gets a writable stdin, `PipedStdio { stdin: true, stdout: true, stderr: false }`. That is the `PipedStdio` of platform 1.5 at platform.md line 519, whose `false` means the null device (line 518), and `spawn_piped`'s own comment already names "a client's JSON-RPC server". So the exception is to this contract's stdin rule above; platform.md needs no change. Steps:

1. Spawn `codex app-server` with the account's environment.
2. Write `initialize` (id 0, `clientInfo` naming ADE) and read lines until the response with id 0.
3. Write the `initialized` notification.
4. Write exactly one request (id 1): `account/read` with `refreshToken: false` for a sign-in check, or `account/rateLimits/read` for a reading (4.1). Read lines until the response with id 1, skipping notifications, and keep at most 1 MiB of output.
5. Drop stdin, so the server sees end of input, then `ProcessTree::stop(Signal::Terminate, 2 s)`. The platform signals every member, waits up to the grace for the unit to empty, then kills it, all bounded by grace + 4 s (platform 1.5).

Steps 1 to 4 are bounded together by `vendor_command_timeout_ms` (15,000). On expiry the core goes straight to step 5 and the result is `unknown`. A probe therefore ends within 21 s. One probe never sends a second request, and ADE keeps no long-lived app-server.

When checks run: on registration, on `account.check_sign_in`, after a sign-in tab ends (1.8), before every launch whose last check is older than 10 minutes, and when the adapter reports a sign-in error. A launch onto `signed_out` or `expired` fails with `account_unusable` (`reason: "signed_out"` or `"expired"`); `configured` and `unknown` launch, because a stale check must not block the owner.

### 1.6 Default account

- Each client has zero or one default account (`is_default`). Registering, restoring or creating an account becomes the default when that client has no live accounts. With live accounts, changing the default requires `make_default` or `account.set_default`.
- Setting a new default clears the old one in the same transaction (`previous_default_id` in the result).
- Removing the default leaves the client without one; ADE does not pick another by itself. The accounts screen shows the client without a default, and a launch that reaches the last rule of 3.1 fails with `no_account`.
- The default is what ADE uses when nothing more specific names an account (3.1) and what ADE's shell tabs export (3.3). To make a `claude` typed in any terminal agree with ADE, the owner registers the plain home (`~/.claude`) and makes it the default; ADE never edits the owner's shell profile to export a variable.

### 1.7 Credentials

Credentials stay in each client's own files or keyring, per account home (1.2). ADE never opens, copies, moves or logs them, never reads `auth.json`, `.credentials.json` or `oauth_creds.json`, and never asks the OS keyring for a client's entry. It tests the existence of a credential file by name only where 1.5 says so.

ADE never asks for, retrieves, stores or sets an API key, for any client, Antigravity included. API-key and prepaid accounts, and Claude Console accounts, are set up by the owner in that home with the vendor's own steps. ADE shows those steps with links to the vendor's page (1.8) and then registers the home or checks it. Examples: `codex login --with-api-key` ([auth](https://learn.chatgpt.com/docs/auth)), and Qwen's `/auth` into its settings in the home. An Antigravity Gemini API key needs `modelProvider: "gemini"` in the settings file and the `GEMINI_API_KEY` variable ([install](https://antigravity.google/docs/install)). The owner puts that variable in their own environment, and a launch passes the base environment through without setting or storing it. S10 therefore does not use the API-key case that platform 6.2 lists for S10 (`${VAR}` references filled at launch).

Variables in the owner's environment that outrank a home's stored sign-in would make a launch use a different account than the one shown. For Claude Code these are, above "Subscription OAuth credentials from `/login`" ([authentication precedence](https://code.claude.com/docs/en/authentication#authentication-precedence)):

- `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_API_KEY` and `CLAUDE_CODE_OAUTH_TOKEN`;
- `ANTHROPIC_PROFILE`, which ranks a named profile there;
- the provider selectors `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX` and `CLAUDE_CODE_USE_FOUNDRY`.

A launch on a `subscription` account removes them from the child's environment. A launch on an `api_key` or `prepaid` account leaves the owner's environment as it is, because the owner's own setup may rely on it. Some sources of a different credential are not variables: `apiKeyHelper` is a settings key, and an Anthropic profile or federation credential lives outside the home (same section). So the environment filter alone does not prove which sign-in a session uses. The sign-in check of 1.5, run in the session's working directory, is what a move relies on (5.3). The accounts screen says when the owner's environment carries one of these variables, because a `claude` typed outside ADE would use it. ADE-15's adapter cards list the same set for the other clients from each vendor's precedence documentation.

For Qwen Code, no variable outranks a subscription sign-in: the `qwen-oauth` and `qwen-subscription` auth types have no API key, base URL or model variable ([`AUTH_ENV_MAPPINGS`, v0.29.9](https://github.com/QwenLM/qwen-code/blob/v0.29.9/packages/core/src/models/constants.ts#L88-L121)), so a launch on a `subscription` account removes nothing and no Qwen name joins the refused account variables of 3.2. The variables an `api_key` or `prepaid` setup uses (`OPENAI_API_KEY`, `OPENAI_BASE_URL`, `ANTHROPIC_API_KEY`, `ANTHROPIC_BASE_URL`, `GEMINI_API_KEY`, `GOOGLE_API_KEY`, and each `envKey` of a `modelProviders` entry) stay as the owner has them (adapters.md 4.4).

For Antigravity CLI, two routes outrank the Google sign-in: a Gemini API key (`modelProvider: "gemini"` in the CLI's `settings.json` with `GEMINI_API_KEY`; `GOOGLE_GEMINI_BASE_URL` redirects its requests) and Google Cloud Application Default Credentials (`AGY_ADC_AUTH=true`, qualified by `GOOGLE_CLOUD_QUOTA_PROJECT`; the SDK switches `GOOGLE_GENAI_USE_VERTEXAI` and `GOOGLE_GENAI_USE_ENTERPRISE`) ([install](https://antigravity.google/docs/install), [enterprise](https://antigravity.google/docs/enterprise)). A launch on a `subscription` account removes `GEMINI_API_KEY`, `GOOGLE_API_KEY`, `GOOGLE_GEMINI_BASE_URL`, `AGY_ADC_AUTH`, `GOOGLE_CLOUD_QUOTA_PROJECT`, `GOOGLE_APPLICATION_CREDENTIALS`, `GOOGLE_GENAI_USE_VERTEXAI` and `GOOGLE_GENAI_USE_ENTERPRISE` from the child's environment, on every version, and on agy 1.5.28 and later passes `"modelProvider": ""` in its per-launch `--settings` file, which outranks the owner's `settings.json` (recorded on agy 1.5.28). Below 1.5.28, or with no detected version, nothing can override the owner's files, so the launch is refused with a plain reason when the CLI's `settings.json` has a non-empty `modelProvider` or `~/.gemini/config/config.json` has `userSettings.enableAdc: true` (adapters.md 4.5 "Provider"). No Antigravity name joins the refused account variables of 3.2, because the key variables are other clients' API-key names. An `api_key` or `prepaid` account keeps the owner's environment and setting.

For Codex, `CODEX_API_KEY` and `CODEX_ACCESS_TOKEN` can take precedence over the stored login. Codex 0.175.0 loads a stored ChatGPT login without consulting `OPENAI_API_KEY`. [Codex auth manager at rust-v0.175.0](https://github.com/openai/codex/blob/rust-v0.175.0/codex-rs/login/src/auth/manager.rs#L1633-L1724)

### 1.8 Signing in

`account.sign_in` opens a terminal tab (core-ipc 4.5.3) in the account's home environment (3.2) running the client's own subscription sign-in, and the owner finishes it in the browser. ADE automates no browser step. For an `api_key` or `prepaid` account it opens no tab and is refused with `invalid_argument` (`reason: "owner_setup"`). The UI shows the vendor's setup steps instead (1.7), and the owner runs `account.check_sign_in` afterwards.

| Client | Command in the tab |
| --- | --- |
| `claude_code` | `claude auth login` without `--console`. ADE never passes `--console` ("to sign in with Anthropic Console for API usage billing instead of a Claude subscription", [CLI reference](https://code.claude.com/docs/en/cli-reference)) and never offers the keyless Console sign-in |
| `codex` | `codex login` (ChatGPT sign-in) |
| `qwen_code` | `qwen` with no arguments, then the owner types `/auth` in the tab: "OAuth cannot be configured with env vars alone" ([auth.md](https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/configuration/auth.md)). ADE passes neither `--auth-type` nor a prompt, so it chooses nothing for the owner, and the tab's text says to run `/auth` and pick the Qwen OAuth option for a subscription |
| `antigravity` | `agy`, which starts the browser sign-in; `/logout` first to change account ([Workspace accounts](https://antigravity.google/docs/workspace)) |

The add-account text for Claude Code says, in plain words, before the tab opens:

- Sign in with the Claude subscription (claude.ai) account in this tab.
- Do not choose the Console account. Its recommended keyless option stores an Anthropic profile outside this account's folder, so separate ADE accounts cannot keep two of them apart. It also "signs you out of any claude.ai login stored on the machine", which can sign another account out ([authentication, sign in without an API key](https://code.claude.com/docs/en/authentication#sign-in-without-an-api-key)).
- A Console account the owner sets up outside ADE, by their own choice, can be registered as `api_key` afterwards.

When the tab's process exits, the core runs the check of 1.5 and publishes `account.updated`. Open a new tab through `account.sign_in` to repeat the sign-in. If the Claude check then reports an `authMethod` other than `claude.ai`, the account is shown with that method and stays metered (1.4, 5.3).

Qwen Code's tab runs `qwen` in the account's home environment (3.2), so on an ADE-created home it carries the shared runtime directory too. The tab has no adapter and reports nothing, so the check that follows the tab's exit is the presence check of 1.5 with its one lift rule. A bare `qwen` is also what a role's stored terminal and a tab the owner opens by hand run, so for Qwen Code the program and its arguments say nothing. `account.sign_in` marks the tab it opens: it records the reserved name `ADE_ACCOUNT_SIGN_IN` among the names stored with the terminal (`env_names`, core-ipc 4.5.3), and only that mark makes a Qwen tab a sign-in tab. A caller's `env` cannot carry the name, since the `ADE_` prefix is reserved, and the core removes it from the base environment of every terminal and role, with the other `ADE_` names it sets itself, so a login shell or core environment that carries it marks nothing, and the name is stored with the terminal, so it outlives the process and `terminal.respawn` of an ended sign-in tab is refused as the other clients' tabs are. A role's terminal and a bare `qwen` tab never carry it: a running role does not block `account.sign_in` on its account, and the owner's own `qwen` tab keeps its respawn. Claude Code's and Codex's sign-in tabs are still told by their command, which no other tab runs. The name is not a variable of the process and is not shown on the wire. An `api_key` or `prepaid` Qwen account has no tab (`owner_setup`): the owner runs `/auth` and picks an API key in the vendor's own steps (1.7).

A second `account.sign_in` for the same account while its tab is starting or running returns `conflict` with `details.state: "sign_in_running"` and the active `terminal_id`. Replaying an accepted operation with the same `op_id` returns its recorded result. `terminal.respawn` on a sign-in tab returns `conflict` with `details.state: "sign_in_tab"`.

## 2. Detection and homes

### 2.1 Installed clients

`account.detect` resolves `claude`, `codex`, `qwen` and `agy` with `Shells::resolve_program` in `Shells::base_environment(false)` (platform 5.1, 5.3). Each client gives an `AccountClientInfo`: `installed`, `program` (the absolute path, which launches then use, platform 5.3 "S10's detector stores each client's absolute path"), `version`, `home_variable`, `default_home`, `multi_account`. A program that PATH does not show is looked for in the vendor's default install folder before the client counts as missing (2.7, "Detection fallback"). Installing a missing client is card S10-l (`docs/product.md` item 14); it runs the vendor's own installer and the vendor's own checks only (decision 45), and 2.7 is its flow. For a client that is not installed, `AccountClientInfo` carries `install`, the plan 2.7 describes.

OpenCode 2 is listed with `launch_available: false` while qualification is pending. Its optional `home_variables` gives the XDG config, data, cache and state variable names in that order. `home_variable` remains required and nullable for older IPC clients. Each OpenCode process uses the corresponding `config`, `data`, `cache` and `state` directory beneath the account home, with the vendor's `opencode` child beneath each. Ordinary terminal and installer environments retain their XDG values. The Console limits source includes available Go windows and workspace budgets and leaves the automatic switching verdict unknown.

The core caches the last version in memory by client and resolved path. Detection returns the last known version for that path, or `null` before the first result. The first detection, a change to the executable's identity or modification metadata, or `rescan: true` schedules a bounded `<program> --version` probe in the background (1.5). A probe that yields no version preserves the cached value and is retried on the next detection. When the reported version changes, the core publishes `account.client_version.updated` on the existing `accounts` topic, including when the client has no registered accounts. The event identifies the client and resolved program path so the UI can apply it to the matching detection result.

### 2.2 Existing homes

Candidates, per client, from three sources in this order:

1. the client's default home of 1.2;
2. the value of the client's home variable in the owner's base environment, when it is set and differs;
3. homes the scan below finds.

A candidate carries `found_by` (`client_default`, `environment` or `scan`), `exists`, the registered `account_id` if any, and `generator` evidence (2.5). A home found by two sources is listed once, under the earlier one.

The owner has sign-ins in other folders (another agent manager's per-account profiles, a hand-made `~/.claude-work`), and asking them to type a path or sign in again would be wrong when a sign-in already sits on the disk. So `account.detect` also runs a bounded, generic scan for homes that hold a sign-in. The scan knows no other tool's folder layout; it asks only what each client's own home looks like:

| Client | A directory is a home when it holds, as regular files or folders by name |
| --- | --- |
| `claude_code` | `.claude.json` and `.credentials.json` (1.2: with the variable set, the client keeps both inside the home) |
| `codex` | `auth.json`, and `config.toml` or a `sessions` folder |
| `qwen_code` | `oauth_creds.json` and `settings.json`, without the `google_accounts.json` file written by [Gemini CLI](https://github.com/google-gemini/gemini-cli/blob/v0.73.0/packages/core/src/utils/userAccountManager.ts#L100-L117) |
| `antigravity` | none: it keeps no home elsewhere (1.2) |

A directory with only one of a client's files is not a home: a `.claude.json` without a credential file is a signed-out home, which offers nothing to adopt.

Bounds and rules, all fixed in the core and none read from a configuration:

- Roots: the user's configuration folder (`XDG_CONFIG_HOME`, else `~/.config`), then the user's home. Breadth first, so the homes nearest a root come first when a limit ends the walk. A root follows the rules of a child below: a root whose last component is a symbolic link is not followed. A link higher up the path (`/home` to `/var/home` on an image-based Fedora) is an ordinary layout and is allowed: each root is resolved first, and the skipped names and the skipped folders (the projects folder, ADE's accounts folder) are compared on resolved paths, so a root that resolves to a skipped name or into a skipped folder is not walked however its path is written. A home is reported under the root as it was given.
- Depth: a directory up to 6 levels below a root is looked at; a home deeper is not found.
- Reuse: the core keeps the last scan result for 10 minutes. `account.detect` answers from it while it is that young and the roots are the same, so opening the accounts screen and every account change walk nothing; `account.detect` with `rescan: true` (the screen's «Найти снова») walks again and replaces it.
- Time: 2 s for the whole walk, counted from its start, and at most 64 homes. When either limit ends the walk, or a directory read stalls past the time, the result carries `scan_partial: true` and the screen says so; «Найти снова» runs it again. The depth limit is the scan's reach and does not make a result partial.
- No symbolic link is followed and none counts as a file or a folder, so a loop cannot trap the scan and a link cannot stand in for a sign-in file.
- Never entered: the projects folder, `.worktrees` and `worktrees`, `node_modules`, `.cache`, `.git`, `.cargo`, `.rustup`, `.npm`, `.gradle`, `.bun`, `.m2`, `.pnpm-store` (package caches and toolchains), and ADE's own accounts folder (2.4). A found home is not entered either: a client's home holds history and plug-ins, not other homes.
- The scan lists directory entries and looks at their names and kinds. It never opens, reads, copies or hashes a file, so it never reads a credential (1.7). What a client holds in the home is asked of the client alone.

A scanned home that holds sign-in files may still be signed out or expired: the files say a sign-in once existed. `account.probe_home` (6.2) asks the client's own status command (1.5) what the folder holds, for Claude Code and Codex only, with the client's environment for that folder (3.2, as for a `subscription` account). It stores nothing and creates no account. Its answer carries the state, the method and, for display only, the identity the client reports: Codex's `email` and `planType` (1.5), and for Claude Code the `email` and `subscriptionType` of `claude auth status`. A registered Claude Code account still keeps neither (1.5): the e-mail is shown to help the owner choose a folder and is not written to the store.

Running a client in a folder can write there: Codex opens and migrates its state databases and logs in its home before it answers. So nothing asks on its own:

- The screen asks only when the owner taps «Проверить вход» on that candidate's row. Before a Codex check the row says that Codex will write its state files in that folder.
- The core accepts `account.probe_home` only for a path `account.detect` offers for that client: its default home, the home its home variable names, or a home of the last scan, compared by canonical path. Any other path, at any time, is refused with `invalid_argument` (`reason: "not_a_candidate"`), so a paired device cannot make ADE run a client in an arbitrary folder.

What the screen does with candidates:

- Each shows the folder, the client, and the identity the probe reports once the owner taps «Проверить вход»; where it was found is the row's description. «Добавить» registers it in place (2.3): `location` `elsewhere`, `origin` `adopted`; one live account per home stays.
- The found folders are offered on the accounts screen only, folded under «Найдено: N» in each client's section; «Добавить папку» and «Новый аккаунт» are in the client's «⋯», and stay there when no folder was found, since the scan is bounded and can miss one. A launch surface that finds no account of a client (the single agent's start form, the team's launch bar) shows one line, «Нет аккаунта <client> · Добавить», whose link opens the accounts screen; it lists no folders and starts no sign-in. «Добавить папку» opens the system folder dialog in the desktop window and asks for a typed path on the phone and in a plain browser; the window's capability grants the dialog's open command only. Creating a new empty home (2.4) is the last choice, after the found folders.
- A folder the check showed as signed in is adopted without the sign-in instructions of 1.8: the form says a sign-in is already there.
- A home another program also uses keeps that program's settings, hooks and rules. ADE leaves them as they are and adds its own settings per launch (3.2); the handover rule of 2.5 decides whether ADE ever writes into the folder.

### 2.3 Registering a home in place

`account.register` (`op_id`) `{client, path, kind, label?, overage?, projection?, confirm_sole_writer?, make_default?}`:

1. `Paths::canonicalize` and `Paths::file_id` succeed and the path is a directory (`path_not_found`, `home_not_a_directory`, the path codes of core-ipc 4.1).
2. No live account has this canonical home for this client (`already_exists`); a removed one is restored. A live account of another client on the same canonical home gives `home_taken`: two clients never share a home folder.
3. Antigravity: no other live Antigravity account (`single_account_client`), and the home must be the default home of 1.2, since no variable can point the client elsewhere.
4. `projection: ade` needs `confirm_sole_writer: true` (2.5), else `projection_needs_confirm`. Without `projection` a registered home gets `none`.
5. Admission and one transaction: the account row (`overage` as given, else `unknown`), the default rule of 1.6, then the sign-in check of 1.5 after commit, which publishes `account.updated`.

ADE moves, copies, renames and rewrites nothing in a registered home. Registration only records the path. Removing the account later leaves the folder as it was (2.6).

#### Changed Codex folders

The local owner may register the directory now at the saved path as a **new account** for future use. A later sign-in or a matching folder name cannot establish continuity. A review reads directory metadata and shows the affected default, projects and roles. The desktop explains that an account action can change client state. Only a separate confirmation creates the new registration. Review and confirmation never sign in, run a client or write to the home.

The old ID stays in its sessions, history and saved assignments. The registration is retired and cannot be revived by adding its path again. The new subscription registration has its own ID. The owner still has to select it. No settings, default, assignments, usage, sign-in evidence, access or billing choices transfer. The paired phone can explain the problem and direct the owner to the desktop. See core-ipc 14.3.

### 2.4 Homes ADE creates

`account.create` makes a new home at `<data>/accounts/<client>/<account id>/` with `Paths::ensure_private_dir` (platform 4.2, 4.6; `~/.local/share/ade/accounts/...` on Linux), then registers it with `origin: created`, `location: ade`. Codex requires the directory to exist before `CODEX_HOME` names it (1.2), which this satisfies. A created home starts empty (a Codex home holds only the two links below); the client writes its own files on first start and sign-in. Projecting skills and rules into it is S11's (2.5); a created home starts with `projection: ade`.

A Qwen Code home is created the same way, and the same call also makes the one shared runtime directory `<data>/accounts/qwen_code-runtime/` (`Paths::ensure_private_dir`) when it is not there. Every ADE-created Qwen home uses that one directory for its session records (3.2), so a session's history exists once, however many created homes there are, and a later move between created homes has nothing to carry (5.5). The directory is beside the homes and not inside any of them, and it is below ADE's accounts folder, which the scan of 2.2 never enters. The Qwen account the owner adopted keeps its sessions in its own folder (5.5, "plain home").

A Codex home is created the same way, and the same call also makes the one shared store `<data>/accounts/codex-shared/` (`Paths::ensure_private_dir`) when it is not there, with three folders: `sessions`, `archived_sessions` and `sqlite`. In the new home, `sessions` and `archived_sessions` are links to the shared folders of those names (`Paths::link_directory`, platform 4.6), and every launch of the home names `sqlite` as `CODEX_SQLITE_HOME` (3.2). So every ADE-created Codex home reads and writes one set of rollout files and one state database: a thread's history exists once, however many created homes there are, and a rollout that refers to its ancestors finds them, since the reader accepts an ancestor only under the home's own `sessions` or `archived_sessions` after resolving links, and both resolve to the one shared folder (5.5). Credentials stay in each home, since `auth.json` is under `CODEX_HOME`, so the accounts stay separate. The store is beside the homes and not inside any of them, and it is below ADE's accounts folder, which the scan of 2.2 never enters. The same call lists the new home in the store, as the empty folder `<data>/accounts/codex-shared/homes/<account id>/` (`Paths::ensure_private_dir`): the list is how a launch tells a home made with the links from one made before them, and a home that lost a link from one that never had it (3.2). A home whose `sessions` or `archived_sessions` is a link counts as a store home even when its list entry is gone, so an entry lost in a restore does not make it an old home. The list is a folder of the store and not a field of the account record, so no schema changes. When a link, a shared folder or the list entry cannot be made, `account.create` fails with the path error of any other home it cannot make and registers nothing. A Codex home made before this rule is not on the list: it has its own `sessions` folder and no links, it is a plain home (5.5), launches as it did, and gets no migration. The Codex account the owner adopted keeps its sessions in its own folder (5.5, "plain home").

Antigravity has no home variable (1.2), so ADE cannot create a relocated Antigravity home: `account.create` with `client: antigravity` is refused with `invalid_argument` (`reason: "home_fixed"`). The UI sends a first-time Antigravity user to the vendor's own setup in the plain home: install, then run `agy` and sign in ([install and authenticate](https://antigravity.google/docs/install)). After that, "Add an existing home" registers `~/.gemini/antigravity-cli` (2.3).

### 2.5 Another generator writes into the home

What Rulesync v46.0.0 documents:

- Its global mode "writes the generated files under your home directory (for example `~/.claude/CLAUDE.md`, `~/.claude/skills/`, `~/.codex/AGENTS.md`, `~/.agents/skills/`)" ([global mode](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/guide/global-mode.md)). That directory is `HOME_DIR` when set, else the OS home (`$HOME` on Linux), and global mode ignores `outputRoots` and `--output-roots` for the four clients ADE supports ([config resolver, `getOutputRootsInLightOfGlobal`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/config/config-resolver.ts); [CLI commands, "Tool home overrides win over the output root in global scope"](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/reference/cli-commands.md)). So a global run reaches a home ADE created only through a link.
- Project mode writes under `outputRoots`, which can name any folder, the home directory included (same pages). A source run in global mode from the command line need not say `"global": true` in its file.
- By default "Rulesync owns each generated root rule file as a whole" and writes no marker. The marker `<!-- Generated by Rulesync -->` appears only with `preserveUnmanagedRuleContent`, with hand-written text allowed above it (global-mode page, "Keeping hand-written content in root rule files"). With `preserveUnownedHooks` it writes `.rulesync-hooks-lock.json` beside each hooks file ([configuration](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/guide/configuration.md)).

So ADE cannot prove that no other tool writes a home, and detection is a hint only. When a home is registered, detection looks for the hints of `homes.md` 1.3 without reading file contents beyond marker lines: a root rules file containing the marker on any line, a hooks lock file beside a hooks file (by name), or a Rulesync configuration that names the client's target, with or without `"global": true`, in the places `homes.md` 1.3 lists. Hints go into `AccountHomeCandidate.generator`. No hint proves nothing.

`projection` on each account records who writes skills and rules there:

- `ade`: ADE projects into the home (`homes.md`): every target of a created home, and on an adopted home only the targets handed over to it.
- `external`: another tool owns it; ADE writes nothing there.
- `none`: ADE writes nothing; the owner manages it by hand.

The handover rule:

- An adopted home (`origin: adopted`) starts at `none` or `external` and stays untouched by ADE until the owner hands targets over in an adoption (`homes.md` 1.5) and confirms that no other tool (Rulesync or any other) writes those targets any more. Targets not handed over keep their writer, and ADE never writes them.
- The UI asks this in plain words, naming the hints it found and listing the targets handed over, each with its scope (`homes.md` 1.1), and sends the answer as `confirm_sole_writer: true` in the same `account.register` or `account.update` request that sets `projection: ade`. Without it the request is refused with `projection_needs_confirm`.
- The core stores when the owner confirmed. The latest adoption manifest holds the list of targets handed over (`homes.md` 1.5 and 1.6). A created home starts at `ade` without the question, since ADE made it. The owner's one consent for created homes (`homes.md` 1.1) covers targets inside its folder.
- ADE never projects into a home whose `projection` is not `ade`, nor outside the targets and scopes `homes.md` 1.1 allows.
- With a Rulesync hint the dialog offers three paths (`homes.md` 1.5, as amended by ADE-103 for options 2 and A): keep the home `external`, the default; add ADE's layer as one more input of the owner's Rulesync, which leaves the home `external` and writes no home; or hand targets over (card S10-n). ADE never imports the Rulesync source: it reads the source in place at each generation (`homes.md` 1.6). On a handover the owner stops Rulesync from writing the targets handed over before confirming.

On the accounts screen, register a detected home first. The core sets `projection: external` and leaves the home alone. Open its details to see the choices. `account.generator.get` returns the hints, the applicable Rulesync source folders and the layer's line, destination and conditions. `account.generator.layer` adds or disables that layer. To add it, the request repeats the reviewed destination and line. Existing local configuration is left for the owner to edit.

`account.generator.preview` takes the account and source folder. It runs the pinned engine in scratch and returns a review ID and the target list, including the live and generated hashes. The owner selects targets and sends the review ID and selected row IDs in `handover` with `projection: ade` and `confirm_sole_writer: true` in `account.update`. The core checks the current file identity, live hashes and overlapping ownership, then records the adoption and approved input roots before committing the account update. The first adoption uses manifest 0. A subsequent adoption takes the next manifest number. If the account update fails, the review can be retried and the account keeps its previous writer until the row commits. The first write uses the S11-b projector.

### 2.6 Removing an account

`account.remove` (`op_id`) removes the account from ADE's list only: the folder, its history and its credentials stay. Refused while a running terminal uses it (`conflict` with `details.state: "in_use"` and the terminal ids). Project entries naming it are dropped in the same transaction (`account.project.updated` for each project concerned), and a role's saved binding to it is cleared. The row is soft-deleted, so registering the same home again restores it (2.3).

### 2.7 Installing a missing client (S10-l)

Input: ADE-88 sections 3, 5 and 7 (vendor channels per OS, the install flow, what ADE never does), read 2026-12-11. Decision 45 rules every step: ADE runs the vendor's own installer as the vendor ships it and adds no check, no patch and no channel of its own.

**What is offered.** `account.detect` gives each client that is not installed an `install` field, an `AccountInstallPlan`, for the OS the core runs on, **on Linux only for now**. On macOS and Windows the field is absent and the accounts screen keeps «Как установить»: the platform layer has no shell there (`Shells::base_environment` and `resolve_program` return `unsupported` in `crates/ade-platform/src/macos/shell.rs` and `windows/shell.rs`) and no piped spawn (`ProcessSupervisor::spawn_piped` is refused in `macos/process.rs` and `windows/process.rs`), both of which the flow needs, so the offer would fail at the first step. The rows for macOS and Windows below are what the E1 runs showed the vendor scripts do there; they are kept for the day those two pieces exist, and `account.install` on those systems is refused with `unsupported` (`details.what: "account.install"`). A client that is installed has none. The plan is facts, never prose; the UI writes the plain words from it (below). Fields: `platform` (`linux`, `macos` or `windows`); `command` (the command line in display form, with the script file named `<script>`); `script_url` and `source_host`; `other_hosts` (the other hosts the install touches: the vendor's own host the download of the script is passed on to, which is the only host a redirect of that download may name besides `source_host`, and hosts the vendor's script itself fetches its files from, as its source shows); `files` (display paths where the vendor puts its files); `profile_edit` (`none`, `shell_profile` or `user_path`, what the vendor's script changes outside its own folders) and `profile_files` (the profile files it edits for the user's shell, taken from `SHELL` of the base environment; empty when it edits none, and a script that does not know the shell, such as Qwen's for `dash`, makes `profile_edit` `none`); `notes` (a list of `InstallNote`).

| Client | Linux and macOS | Windows |
| --- | --- | --- |
| `claude_code` | `bash <script>` from `https://claude.ai/install.sh`, passed on by the vendor to `downloads.claude.ai` (the E1 runs saw the redirect); files `~/.local/bin/claude`, `~/.local/share/claude`, `~/.claude.json` and `~/.claude` (the script ends with `claude install`, which writes the default home; ADE removes `CLAUDE_CONFIG_DIR`, so it is never an account's folder); `profile_edit: none` | `powershell -NoProfile -ExecutionPolicy Bypass -File <script>` from `https://claude.ai/install.ps1`; files `%USERPROFILE%\.local\bin\claude.exe`, `%USERPROFILE%\.local\share\claude`, `%USERPROFILE%\.claude.json`, `%USERPROFILE%\.claude`; `none` |
| `codex` | `sh <script>` from `https://chatgpt.com/codex/install.sh`, passed on to `releases.openai.com`; files `~/.local/bin/codex`, `~/.codex/packages/standalone` (the installer reads `CODEX_HOME`, which ADE removes, so this is the default home); `shell_profile`; `profile_files`: `~/.bashrc` or `~/.zshrc` on Linux, `~/.profile` for another shell; `~/.zprofile` or `~/.bash_profile` on macOS (the script's own `pick_profile`) | the same command form with `https://chatgpt.com/codex/install.ps1`; files `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin`, `%USERPROFILE%\.codex\packages\standalone`; `user_path`; note `windows_sandbox_admin` |
| `qwen_code` | `bash <script>` from `https://qwen-code-assets.oss-cn-hangzhou.aliyuncs.com/installation/install-qwen-standalone.sh`; files `~/.local/lib/qwen-code`, `~/.local/bin/qwen`; `shell_profile`; `profile_files`: for bash the file the script itself picks, `~/.bashrc`, or `~/.bash_profile` when that is the only one of the two that exists as a file (the script's `[[ -f ]]` test; the core checks existence of the two paths in the `HOME` of the base environment and reads no content), `~/.zshrc` (zsh), `~/.config/fish/config.fish` (fish), none for another shell; `other_hosts: ["github.com"]`; note `alibaba_bucket` | the `.ps1` of the same folder; files `%LOCALAPPDATA%\qwen-code`; `user_path`; `alibaba_bucket` |
| `antigravity` | `bash <script>` from `https://antigravity.google/cli/install.sh`; files `~/.local/bin/agy`; `shell_profile` (the script runs `agy install`, which adds a PATH line to `~/.profile`, `~/.bashrc`, `~/.bash_profile`, `~/.zshrc` and `~/.zprofile`, all five, as the E1 runs on Linux and macOS showed; `--skip-path` is not accepted by the script: it exits 1 with "Unknown parameter", so ADE offers no such option); `other_hosts: ["storage.googleapis.com"]`; notes `needs_secret_service` on Linux, `clears_quarantine` on macOS | `https://antigravity.google/cli/install.ps1`; files `%LOCALAPPDATA%\agy\bin`; `user_path` |

Notes mean: `alibaba_bucket` (the files may come from an Alibaba Cloud bucket in Hangzhou, the vendor's own host); `windows_sandbox_admin` (Codex's Windows sandbox setup needs an administrator and stays the owner's step, ADE never runs it); `needs_secret_service` (Antigravity keeps its sign-in in the Secret Service, which must be running and unlocked before the sign-in); `clears_quarantine` (the vendor's script removes the macOS quarantine mark from its own binary; ADE does not, ADE-88 section 7.10). The Windows `-ExecutionPolicy Bypass` is the vendor's documented file form (Codex, [Windows deployment](https://learn.chatgpt.com/docs/enterprise/windows-deployment)) and holds for that one process only. The shells are `bash` or `sh` resolved in the base environment (platform 5.3), and `powershell` on Windows; one that cannot be resolved ends the install with `spawn_failed`.

**The offer.** The accounts screen shows «Установить» on a client that is not installed, with the plan as plain words before anything runs: the command and its source host (and `other_hosts`), where the files go, whether the vendor's script edits the shell profile or the user PATH ("ADE does not edit it and starts the client by its full path"), the notes in one line each, and "ADE does not sign in and does not run anything as an administrator." The owner confirms in the same dialog; there is no install without that confirmation, and `account.install` is the confirmed request.

`account.install` (write, `op_id`, args `{client}`) returns at admission with `AccountInstall` in `downloading` and runs the rest in the background. Admission refusals: `unsupported` where the offer is not made (above); `conflict` with `details.state: "install_elevated"` when the core itself runs elevated (as root on Unix; no install of any client starts, and the UI says "start adehq as your own user"); `client_installed` (`conflict`, `details.state: "client_installed"`, `program`) when detection already finds the client; `conflict` with `details.state: "install_running"` and the `install_id` while an install of the same client runs; `invalid_argument` for an unknown client. Replaying an accepted `op_id` returns its recorded result. `account.install.get` (read, args `{client}`) returns the latest `AccountInstall` of that client, or `not_found`; the core keeps the last install of each client in memory, so a view that opens late or reconnects reads it. After a core restart there is none: detection is the truth. A view that reads `not_found` drops the install it cached before the restart, but only if no `account.install.updated` and no other answer for that client arrived after the read was sent; one that did arrive is newer than the empty answer and stays.

**Steps.** In order, each state change published as `account.install.updated` (`{install}`, topic `accounts`):

1. `downloading`: GET the plan's `script_url` with at most five redirects, no proxy, bounded at 60 s and 2 MiB. Every hop, the first and each redirect, must be https on port 443 and name one of the recipe's vendor hosts: `source_host` or an `other_hosts` entry the plan lists for the script's download (Claude `claude.ai` and `downloads.claude.ai`, Codex `chatgpt.com` and `releases.openai.com`, Qwen and Antigravity their one host). A redirect to any other host ends the install before anything is saved or run: `failed`, `failure: download_failed`, `failure_detail` "refused a redirect". The vendor's later downloads of archives and checks stay inside its unchanged script and are not ADE's to check. The body is written to a new file in ADE's own folder `<cache>/install/<install_id>/`, private to the user. Its SHA-256 is written, with the install id, the client, the address and the size, as one line of `<logs>/install.log` (never the script's text) and into `script_sha256` of the record, for information only: no vendor publishes a hash of its script, ADE compares it with nothing and never refuses on it. A failed GET (no connection, a status other than 200, a body over the bound) ends the install: `failed`, `failure: download_failed`, `failure_detail` the status or the cause in a few words.
2. `running`: the file runs unchanged, never through a pipe, in the folder of step 1, as the owner, never elevated, never with `sudo`, as the shell of the table. The environment is the base environment (platform 5.1) without `CLAUDE_INSTALL_ALLOW_SUDO` (Claude's script runs as root only with it; the vendor's own refusal stays in force), `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `QWEN_HOME`, every account variable of 1.7 (the Claude and Codex lists) and every variable whose name ends in `_API_KEY`, `_AUTH_TOKEN`, `_ACCESS_TOKEN` or `_OAUTH_TOKEN`, plus `GOOGLE_APPLICATION_CREDENTIALS` and `AGY_ADC_AUTH`. stdin is the null device. stdout and stderr are both piped; the last 32 KiB of their lines, in arrival order, are `output`, with `output_truncated` when the start was dropped. Output events are sent at most four times a second. The script's own exit ends the run; a process it left running is stopped with its tree (`ProcessTree::stop`, platform 1.5) once the pipes close or after 2 s. The run is bounded at 10 minutes; at the bound the core stops the process tree (`ProcessTree::stop`, platform 1.5) and ends the install `failed` with `failure: timed_out`. The core never retries.
3. `detecting`: the exit code is stored in `exit_code`. A non-zero exit ends the install `failed` with `failure: exit_nonzero`; the output stays. After exit 0, detection runs again (`account.detect` logic with `rescan: true` and a refreshed base environment): the program is resolved on PATH, then in the vendor's default folder of 2.1. Found: `succeeded`, with `program` and `version`. Not found: `failed`, `failure: not_found_after`, which the UI says in plain words with the vendor's output, because a script can exit 0 and put the binary somewhere ADE does not know.
4. The script file and its folder are removed. The record stays in memory.

A process that cannot start is `failed` with `spawn_failed`. **A core stop during an install** ends it: shutdown stops the installer's process tree (`ProcessTree::stop`, platform 1.5, terminate then kill after 2 s), removes the staged script and its folder, abandons a download still running, and waits up to 5 s for that cleanup before the process ends, so no installer is left running and no script is left in the cache. The record is gone with the core; the next detection says what is on the disk, and the next attempt starts clean.

**How it is tested.** The gate runs the flow twice. With the fake platform it checks the states, the events, the hosts of every hop and the refusals. Then `crates/ade-core/tests/install_real.rs` starts the real `ade-core` on the real Linux platform layer with its own home, cache and logs, serves a harmless script from a loopback server (a test build only: the flag naming that origin does not exist in a release build) and checks the file-form invocation as a real child, the environment it receives, its exit, the cleanup, the log line and detection afterwards, and a core stop while an installer runs with a child of its own.

**Never** (ADE-88 section 7; no step of this flow may do any of it): patch, wrap or re-implement a vendor script; replace or add a checksum or signature check; turn a vendor check off or hide its failure (`curl -k`, ignoring a non-zero exit, setting or passing on `CLAUDE_INSTALL_ALLOW_SUDO`); run elevated, or run at all in a core that runs elevated, as SYSTEM or as another OS user; run a dnf, apt, apk, Homebrew, npm or WinGet route, which ADE may show as an alternative and never runs; take a script or an archive from a mirror, a package ADE builds or a pinned copy; export a home variable into the run; edit a shell profile, `config.toml`, `settings.json` or the PATH on the vendor's behalf; read, copy, move or print a credential; start a sign-in or feed an API key into the run; switch off a vendor's self-update, pin a version or cache a version past the 2.1 rule; clear a quarantine or "downloaded from the internet" mark. The vendor's release channel (Claude `stable`, Codex `-Release`, Qwen `--version`) is not offered in S10-l: every run uses the vendor's default.

**After install.** The UI shows the found client with its version and the line "ADE starts it by its full path; open a new terminal to use it there if the vendor changed your shell profile". No sign-in is part of the flow: the owner adds the account on the accounts screen as before (1.8; for Antigravity, check the Secret Service first).

Detection fallback: `account.detect` and the checks of 1.5 resolve a program with `Shells::resolve_program` in the base environment first, then, when that fails, in the vendor's default install location: `~/.local/bin/<program>` on Linux and macOS; on Windows `%USERPROFILE%\.local\bin\claude.exe`, `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin\codex.exe`, `%LOCALAPPDATA%\qwen-code\bin\qwen.cmd`, `%LOCALAPPDATA%\agy\bin\agy.exe` (the last name is an inference of ADE-88; the vendor's page gives the folder). The fallback needs a regular file the user can execute. This is why a fresh install, which no PATH shows yet, is found. The path found this way is stored as the client's `program` like any other.

Plain-word texts (the UI wording; Russian and English, one string per sentence): the offer sentence "adehq will download the installer from <source host> and run it unchanged as you, without administrator rights. It puts files in <files>. <profile sentence>"; the profile sentence is "The installer does not change your shell profile." for `none`, "The installer adds a line to your shell profile (<file>); adehq does not touch it." for `shell_profile` and "The installer adds its folder to your user PATH; adehq does not touch it." for `user_path`; progress "Downloading the installer", "Running the installer", "Looking for the client"; done "Installed: <path>, version <version>"; failures "The installer could not be downloaded (<detail>)", "The installer ended with code <code>", "The installer took longer than 10 minutes and was stopped", "The installer finished, but adehq did not find the client", "The installer could not be started".

### 2.8 A person's own skills and rules (ADE-448)

A person can have their own skills and rules in the Claude Code and Codex accounts ADE created. What is read, copied and left out, and where it is kept, is `homes.md` 1.6.

- The person is asked once, for all accounts. A pass brings each created account to the approved copy: after every decision, and with the periodic projection pass (every 15 seconds), so an account made later gets it too. The pass does nothing on a machine where nobody approved a folder, and on Windows.
- An account whose copy is the approved one is left alone. One whose agents run waits until they are closed; ADE restarts nothing. One that failed runs again only after a decision of the person. One where a copied file was changed by hand is paused (`homes.md` 1.9), and nothing is written there until the person decides.
- An adopted account is never touched.

Three calls serve the Settings screen. Like the account import they are for the owner on this computer only (`via: peer`): a phone, a role and a scoped CLI are refused with `permission_denied` (`reason: "owner_only"`).

- `account.own_skills.get` returns whether copying is available on this OS, the folder, whether it still equals the copy (`folder_state`), the version `back` returns (`previous`: its skills, rules and when it was approved, `null` without one), how many skills and rules are in use, and each created account with its state. `waiting` names the agents that have to be closed, by title and project; `outside` says that the client runs outside ADE.
- `account.own_skills.preview` (`folder?`, the approved one by default) reads the folder and writes nothing. It returns the content hash, each skill and rule as added, changed, removed or the same as the copy in use, and each path left out with a reason and never its content. `needs_download` says that the first copy downloads Node and Rulesync (`homes.md` 1.11).
- `account.own_skills.set` takes `apply` (`folder` and the `hash` that was shown), `back`, `off` or `retry` (`account_id`: that failed account once more). Each takes its own arguments and no others. The first three also run every failed account again. It records the decision, starts the pass in the background and returns the state. Each account's progress comes as `account.projection.updated`.
- Refusals are `conflict` with `details.state`: `own_skills_refused` (`reason`: `gone`, `unreadable`, `client_home`, `nothing_there`, `other_folders`), `own_skills_changed` (the folder is not what was shown: review it again), `own_skills_no_previous`, `own_skills_unavailable` (Windows) and `own_skills_failed` (`reason`: a `projection_failed` reason).

## 3. Launching with an account

### 3.1 Launch account order

For a client, a launch uses the first rule that names an account:

1. explicit: the account the owner picked for this start;
2. role: the role's saved account for this client (S2 roles; 3.4);
3. project: the first account of this client in the project's allowed list (3.4);
4. client default (1.6).

Before applying this order, the core validates any supplied project and role. An unknown or removed role gives `not_found` with `details.kind: "role"`. A live role from another project gives `invalid_argument` with `details.pointer: "/args/role_id"` and `details.reason: "project_mismatch"` when both IDs are supplied.

If no rule names one: `no_account` (`details.client`). The rule that names an account decides, and resolution never falls through to a later rule when that account cannot be used: a home that is missing, a sign-in that is `signed_out` or `expired`, or a client that is not installed gives `account_unusable` with `details.reason` and `details.account_id`, so the owner sees why instead of silently getting another account. The vendor's limits are not part of resolution; a session that hits its limit can be moved (section 5). The owner's subscription ceiling and project share are checked after resolution, with the same no-fall-through rule (4.4). `account.resolve` returns the `AccountBinding` (`client`, `account_id`, `resolved_by`) a launch would use, so the UI shows the account before the start.

### 3.2 The environment per client

The child's environment is built as core-ipc 4.5.3 says, and the account's home goes in after `base_environment` and before the caller's `env`:

| Client | Home elsewhere (`location` `ade` or `elsewhere`) | Home at the client default |
| --- | --- | --- |
| `claude_code` | `CLAUDE_CONFIG_DIR=<canonical home>` (an absolute path, as the env-vars page asks for settings files) | `CLAUDE_CONFIG_DIR` removed |
| `codex` | `CODEX_HOME=<canonical home>`; on an ADE-created home whose `sessions` is the link of 2.4 also `CODEX_SQLITE_HOME=<data>/accounts/codex-shared/sqlite` (canonical path, below) | `CODEX_HOME` removed; `CODEX_SQLITE_HOME` is left as the owner has it |
| `qwen_code` | `QWEN_HOME=<canonical home>`; on an ADE-created home also `QWEN_RUNTIME_DIR=<data>/accounts/qwen_code-runtime` (canonical path, below) | `QWEN_HOME` removed; `QWEN_RUNTIME_DIR` is left as the owner has it |
| `antigravity` | not possible (1.2) | nothing set |

The default home is launched with the variable removed rather than set to the default path because the clients do not treat the two alike: with `CLAUDE_CONFIG_DIR` set, Claude Code keeps `.claude.json` inside the directory ([claude-directory](https://code.claude.com/docs/en/claude-directory)) instead of at `~/.claude.json`, and on macOS keys the Keychain entry to the directory ([authentication](https://code.claude.com/docs/en/authentication#credential-management)), so `CLAUDE_CONFIG_DIR=~/.claude` would not be the same account as a plain `claude`. Codex keys its keyring entry by the canonical `CODEX_HOME` (1.2), which for the default is the same, but one rule for all clients is simpler to check. The credential variables of 1.7 follow 1.7's conditional policy, for launches and for the probes of 1.5 alike. On a `subscription` account they are removed. On an `api_key` or `prepaid` account, whose key the owner manages, the owner's environment is kept as it is, so a key the owner set up in their own environment (such as `ANTHROPIC_API_KEY`, which the precedence list ranks above `/login`) reaches the client. The home variable is set or removed as the table says in both cases. These names are not reserved (`Environment::is_reserved` covers `ADE_` only), so the core applies them itself with `Environment::set` and `Environment::remove` (platform 1.3) before the caller's `env`. Whatever the account's kind, when the accounts feature is negotiated, a caller's `env` that names a home variable of 1.2 or a credential variable of 1.7 is refused with `invalid_argument` (`reason: "account_variable"`), so a request cannot point a launch at another account behind the registry's back; without the feature, launches behave as in core-ipc and export no account.

`QWEN_RUNTIME_DIR` "Overrides the runtime output directory (session records, logs, todos)" ([settings.md](https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/configuration/settings.md)). It follows the account's origin, not its location: a launch or sign-in tab on an account with `home.origin` `created` sets it to the shared directory of 2.4, after `base_environment` and whatever the owner exported, since one history place for all created homes is the rule (A2). A launch on an adopted account, in any location, neither sets nor removes it, so the owner's own value, or the client's rule that sessions live in the home, stays; a setting `advanced.runtimeOutputDir` in a home's `settings.json` is lower than this variable and cannot move a created home's sessions. The core makes sure the directory exists before the launch and, when it cannot, refuses the launch with `account_unusable` (`reason: "runtime_unavailable"`) rather than let the client write the history into the home, where the shared directory would miss it. This applies to the agent launch of adapters.md 4.4 as well as to shell tabs and the sign-in tab, which all pass through the account's environment. `QWEN_RUNTIME_DIR` is an account variable like the home variables: a caller's `env` that names it is refused with `invalid_argument` (`reason: "account_variable"`) when the accounts feature is negotiated, so a request cannot split a created home's history from the shared directory behind the registry's back. The Qwen variables of 1.7 are not removed on any kind of account.

`CODEX_SQLITE_HOME` "Sets where SQLite-backed state is stored" ([environment variables](https://learn.chatgpt.com/docs/config-file/environment-variables)); a `sqlite_home` key in a home's `config.toml` wins over it, so the owner's own setting there can move a created home's database, which ADE does not edit (adapters.md 2.2). It follows the account's home, not only its origin: a launch or sign-in tab sets it when the account's `home.origin` is `created` and the home is a store home (2.4): it is on the store's list of homes, or `sessions` or `archived_sessions` in it is a link, after `base_environment` and whatever the owner exported, since one history place for all such homes is the rule (A2). A launch on any other Codex account, in any location, a created home made before the store included, neither sets nor removes it. A store home must still have both links: `sessions` and `archived_sessions` are links that resolve to the shared folders of those names. A link that is missing, dangling (the shared folder it points at is gone) or replaced by a folder makes the home damaged, not old, and the launch is refused with `account_unusable` (`reason: "store_unavailable"`) rather than let the client run on a database of its own; so is a launch where the list cannot be read for a reason other than the entry being absent (it is not read as "not listed") and split the history once the links come back; the core does not mend the links. The core also makes sure the shared folders exist before the launch and, when it cannot, refuses the launch with the same reason. This applies to the agent launch of adapters.md 4.2 as well as to shell tabs and the sign-in tab. `CODEX_SQLITE_HOME` is an account variable like the home variables: a caller's `env` that names it is refused with `invalid_argument` (`reason: "account_variable"`) when the accounts feature is negotiated.

A Codex subscription removes only `CODEX_API_KEY` and `CODEX_ACCESS_TOKEN`. ADE passes through the owner’s `OPENAI_API_KEY` for other OpenAI tools in the shell, and the caller’s `env` may set it.

Claude Code reads `CLAUDE_CONFIG_DIR` only from the environment for this purpose; "Project and local settings can't set some variables, such as `CLAUDE_CONFIG_DIR`" ([env-vars](https://code.claude.com/docs/en/env-vars)), so a project's settings cannot redirect it. ADE does not use `CLAUDE_CODE_PROJECT_DIR_NAME`, which names one `projects/` directory for every working directory ([sessions](https://code.claude.com/docs/en/sessions#name-the-project-directory-yourself)); transcripts stay per working directory as Claude Code arranges them.

### 3.3 ADE's shell tabs

A shell tab carries at most one binding per client. For each client, `terminal.create` uses the explicit choice in its optional `accounts` array or resolves the account by 3.1 with the tab's project and no role. A client with no selected account gets no binding, including when the array specifies other clients. A negotiated `terminal.respawn` uses the previous generation's stored bindings when its `accounts` field is omitted, or uses the supplied array in their place. Caller-supplied entries resolve as `explicit`. A tab opened without the accounts feature, or before any account exists, has no `accounts` and exports nothing.

On both create and respawn, the core checks each binding separately. An unusable binding (`signed_out`, `expired`, `home_missing` or `client_not_installed`) with `resolved_by: "explicit"` returns `account_unusable`. For any other `resolved_by`, the tab opens without that binding or its account environment, and the core traces only the account ID and reason. This also applies if the account of a stored implicit binding was removed after the tab stopped. A removed explicit account returns `not_found`. `Terminal.accounts` (optional, `AccountBinding[]`) carries only the applied bindings, which are stored and fixed for that generation. A later respawn with the field omitted carries only those bindings and does not re-resolve implicit clients. To pick up a previously skipped default after signing in, open a new shell tab or request the account explicitly on respawn. The tab's environment gets the variables of 3.2 for each applied binding, and the tab header shows that client's account label.

### 3.4 Role and project settings

- Role: S2's role record keeps a saved account per client (`role_accounts`, section 7). An explicit role start or restart saves the chosen account for its client. A completed move also updates it (5.4), so the next start without an explicit choice uses the saved account.
- Subscription: `Account.limit_ceiling_percent` is the maximum share of that subscription's limit ADE may use across projects. It accepts a whole number from 0 through 100, or `null` for no ceiling (the default). Owners set it with `account.update`. An omitted field leaves the ceiling as it was, and `null` clears it. A non-null ceiling requires a subscription. Changing the account to another kind clears its ceiling.
- Legacy project policy: `AccountProjectSettings` holds `auto_move` (5.1), `limit_share_percent`, and `allowed`, an ordered list of entries with `account_id` and `spend_cap`.
  - The first allowed account of a client is the project's preferred account for rule 3 of 3.1.
  - The list is authoritative for automatic moves: they take targets from it and from nowhere else (5.3).
  - An empty list means no project preference or automatic move target. A launch continues to rule 4 when rules 1 and 2 name no account.
  - Each entry refers to a live account and can include its `client`. If supplied, `client` must match the registry. An account may appear only once. `account.project.set` replaces the settings as one write. `account.project.get` returns the saved settings or the defaults if the project has never saved them. The core includes each entry's registered `client` in its results and omits percentage fields when they have their default meaning.
  - `limit_share_percent` is the share of each subscription's limit this project may use. It accepts a whole number from 0 through 100, or `null` for all limits (the default). Omitting it on replacement has the same meaning as `null`. Projects can share a subscription and work in parallel, subject to the subscription ceiling and each project's own share (4.4).
  - `spend_cap` (`AccountSpendCap`: amount in minor units, ISO 4217 currency, period) is stored for S4, whose spend ledger will enforce it. Until then a cap bounds nothing, and no move lands on a metered or unknown-overage account (5.1).
  - `auto_move` defaults to `false`. Setting it to `true` enables moves onto verified non-metered targets after a verified limit prompt (5.1).

Schema v25 adds managed plan storage under the [Account plan contract](account-plan.md#storage-and-compatibility). Each primary entry adds nullable weekly and five-hour shares. Overflow entries have a separate order and can carry an account-wide maximum for one normalized vendor window. The mode and revision cover both lists. Adoption preserves the legacy policy for rollback and leaves existing role preferences intact. A legacy write to a managed project returns a conflict. Removed account IDs stay in managed lists until edited.

An implicit managed role start uses the per-kind model, effort and account selected by [the native picker](pick.md). It ranks all primary tuples before overflow and uses saved account order to break ties within a tuple. The running account belongs to the generation. Managed selection leaves the saved per-client preferences available to legacy starts.

The optional global template is copied in the registration transaction when project creation initializes a repository or clones a new checkout. Adding an existing folder, restoring or relocating a project, and setting up a sandbox keep their own policies. The storage slice leaves managed edits and template configuration behind the core boundary until the negotiated interface and enforcement are available.

`account.project.get` includes `plan_limits` when a managed plan exists. It returns the primary rows followed by overflow, including unavailable saved accounts and an empty array for an empty plan. The legacy account and share fields remain readable. Usage projects the same managed gates for its live accounts.

ADE stores, shows and enforces the subscription ceiling and the project share (4.4): it refuses starts and stops running sessions at the end of their turn. Team shares will join them as another gate of 4.4.

## 4. Limit readings

### 4.1 Per client

| Client | What the client exposes | How ADE reads it | Windows |
| --- | --- | --- | --- |
| `claude_code` | The status line payload contains quota windows after the first API response on supported subscriptions or when a Claude apps gateway tracks spend. The `get_usage` SDK control request returns structured quota windows for qualifying Claude.ai credentials. Headless `/usage` can return a structured `usage_report`. [Status line](https://code.claude.com/docs/en/statusline#available-data) · [Agent SDK](https://code.claude.com/docs/en/agent-sdk/typescript#sdkassistantmessage) | Running sessions: read `claude_statusline` from verified sessions when `prompt_id` or `cost.total_api_duration_ms` changes and the report includes non-empty `rate_limits`. Idle status-line reruns preserve `read_at`. Idle accounts: read `claude_usage_control` or fall back to `claude_usage_command` as described below. | Status line: `five_hour`, `seven_day`, `spend_limit`. Idle probe: `five_hour`, `seven_day`, and `seven_day_scoped.<n>` in response order. |
| `codex` | `account/rateLimits/read` on the app-server: `rateLimits` and `rateLimitsByLimitId`, each bucket with `primary` and `secondary` `{usedPercent, windowDurationMins, resetsAt}` and `rateLimitReachedType`, which "identifies the server-classified limit state when one has been reached"; `account/rateLimits/updated` notifies changes ([app-server, rate limits](https://learn.chatgpt.com/docs/app-server)) | The app-server probe of 1.5 with the account's `CODEX_HOME` and the one request `account/rateLimits/read`, `source: codex_app_server`. One window per bucket and side: `name` `<limitId>.primary` or `<limitId>.secondary`; `reached` when `rateLimitReachedType` is non-null | as the service returns them; `windowDurationMins` gives `window_minutes` |
| `qwen_code` | The [Model Studio Token Plan console](https://www.alibabacloud.com/help/en/model-studio/token-plan-personal-overview) reports the month's percentage and reset. The Qwen Code CLI reports HTTP 402 when a subscription quota runs out. | A second desktop WebView for each subscription reads monthly usage in the signed-in page. It sends only a status or the percentage, reset and read time to the core. The `qwen_console` reading is for the Limits view. The adapter still records `qwen_quota_error` from a subscription's 402 (adapters.md 6.4) and clears it on a successful subscription turn. Only the CLI evidence applies to the spend gates and moves. | `month` in the console, `quota` from a 402 |
| `antigravity` | `agy usage` "prints one row per quota limit, showing the model group, the limit, how much is left (a percentage or a count), and when it resets", with `--json` for scripts; groups "share a weekly limit and a five-hour limit"; not available with a Gemini API key ([/usage](https://antigravity.google/docs/cli/commands/usage)) | `agy usage --json`, `source: agy_usage`, the same run as the sign-in check of 1.5 and no other: `account.read_limits` inside the minimum interval returns the stored reading, and outside it runs the sign-in check, which stores both. Pinned on 2026-12-11 (ADE-106): each `command.data.groups[]` has a `name`, each of its `buckets[]` a `window` (`weekly` or `5h`), a `remaining_fraction` from 0 to 1 and a `reset_time` (RFC 3339, UTC). `used_percent = (1 - remaining_fraction) * 100`, rounded to two decimals; `reached` when the fraction is 0; `window_minutes` 10,080 for `weekly` and 300 for `5h`, null for another word. A bucket without a fraction, a fraction outside 0 to 1, an unreadable `reset_time`, a repeated name or no bucket at all makes the whole report unreadable: a reading with no windows (`unknown`). The page's "count" form was not seen in the recording and is not read: a report with a count and no fraction gives no windows (`unknown`), a deferral until a count is recorded | one per bucket: `<group name>.<window>` (`Gemini Models.weekly`, `Claude and GPT models.5h`) |

ADE-63 qualified headless `/usage` on Linux with Claude Code 2.1.341 and a signed-in subscription. Its transcript had zero assistant records and the result reported zero model turns and tokens. ADE-175c uses the `get_usage` control request starting at Claude Code 2.1.318, with headless `/usage` as a fallback from 2.1.341. Both readers are available on Linux and macOS. Windows lacks piped child processes in ADE's native platform layer (W1), so its idle row gives `claude_platform_unsupported`.

ADE resolves the CLI executable once for version, auth status, and quota. It verifies that auth status identifies the registered config directory and a Pro, Max, or Ultra Claude.ai sign-in. Before launching, ADE checks for `managed-settings.json`, `managed-settings.d` and `managed-mcp.json` in `/etc/claude-code` on Linux and `/Library/Application Support/ClaudeCode` on macOS. On macOS it also checks for the system managed preferences plist for `com.anthropic.claudecode`. Cached remote settings in the account home also make it ineligible. Both commands run from an empty ADE directory in safe mode, with hooks and tools disabled and session persistence off. [Claude Code managed settings](https://code.claude.com/docs/en/managed-settings#where-each-mechanism-stores-the-policy) · [Claude Code CLI flags](https://code.claude.com/docs/en/cli-reference#cli-flags)

ADE sends a single `get_usage` control frame via `claude -p --input-format stream-json` with the transcript scan disabled. It accepts one matching success reply with zero API duration, cost and model usage, an eligible subscription, and valid structured windows. Extra reply fields and unrelated JSON stream records are ignored after the model-call check. A window with null utilization is kept with `used_percent: null`, so the reading is incomplete and the verdict is `unknown`. A failed or unrecognised response can fall back to headless `/usage` within the original deadline. The fallback requires a successful zero-turn result and validated structured quota rows. Both paths map five-hour, weekly and scoped weekly windows to the same account window names. [Anthropic Agent SDK protocol declarations](https://www.npmjs.com/package/@anthropic-ai/claude-agent-sdk/v/0.3.346)

Model-call evidence, including an API retry event, blocks idle probes for that account and CLI version across restarts. A launched fallback without a complete bounded capture also blocks that pair. A failed read returns `reading: null` and records a reason for `usage.limits`. A blocked read checks the installed version before deciding whether the account can be tried again. Live ADE sessions continue to report limits through the status line.

#### Display fields for Limits (ADE-310)

- Claude's idle `get_usage` reader keeps `rate_limits.model_scoped[].display_name`.
  The `/usage` reader keeps `rate_limits.limits[].scope.model.display_name` on
  `weekly_scoped` windows. The legacy control fields `seven_day_opus` and
  `seven_day_sonnet` name those model families explicitly. Both readers store
  the name in optional `AccountLimitWindow.model`. The ordinal window key
  remains the quota identifier. A scope without a model, including
  `seven_day_oauth_apps`, can omit the display field.
- Codex stores the optional `AccountLimitReading.codex_credits` from
  `rateLimits.credits` (`balance` in Codex credits and `unlimited`) and
  `codex_reset_grants` from `rateLimitResetCredits` (`available_count` from
  `availableCount`, and `earliest_reported_expires_at` from the earliest
  available full-reset detail with a reported expiry). The vendor can return
  fewer details than the reported count. Values describe the reading at
  `read_at`; both blocks are display-only, including when windows are absent.
  ADE never calls the reset-credit redemption operation.
- An administrator can record API grant observations from the provider console
  or a budget record in ADE's config directory as `api-grants.json`. The file
  is a JSON object keyed by live ADE account UUID. Each entry has RFC 3339
  `observed_at`, optional RFC 3339 `expires_at`, and optional nonnegative
  amounts in USD in `remaining_usd`, `spent_usd` and `spend_usd_per_day`.
  Record the amounts from the same grant and leave each unreported field
  absent. Use a fresh reading after
  renewing a grant or changing the account's billing identity. The core reads
  a regular file of at most 256 KiB on each limits query, ignores observations
  from the future and exposes the values as optional `api_grant` for API-key
  and prepaid accounts. Project spend caps remain separate. The file holds
  observation data only and ADE makes no billing calls for it.

### 4.2 Verdict, freshness, unknown is full

A reading's `verdict`:

- `room`: the reading has at least one window, every window the client reports for the account was read, none is `reached`, each has a known `used_percent` at or below `limit_room_percent` (config, default 90), and no window's `resets_at` lies in the past (a passed reset means the reading is stale, not that the window is empty).
- `full`: any window is `reached` or above `limit_room_percent`. A partial Claude `get_usage` reading is `unknown` even when it includes a reached window.
- A Claude gateway spend percentage above 100 is stored as 100 with `reached: true` and a `full` verdict.
- `unknown`: anything else: no reading, a reading with no windows or fewer than the source reports, a failed or unparsable read, a window without `used_percent`, a reading older than `limit_fresh_ms` (config, default 300,000) when a move needs it.

Unknown counts as full: an empty or partial reading never qualifies a move target, an account whose limits cannot be read is never a move target, and the UI shows "unknown", never a guessed number.

One stated exception, for a move by hand to a Qwen Code account (an accepted exception of card S10-o): The Qwen console reading is for display (4.1), so a Qwen target with no stored CLI reading counts as `room`. The reason is that nothing else could qualify any Qwen target, and that no money is at stake, since a target is a subscription without overage (5.3 check 4): a wrong guess costs one more limit stop, which the departure rule (5.3 check 2) keeps from bouncing the role back. A stored `qwen_quota_error` reading is `full`, whatever its age, until a successful subscription turn clears it (4.1) or a reset time in one of its windows has passed, when it counts as `room`. The exception does not cover automatic moves (S4), which take no target on a guess.

### 4.3 When ADE reads

- Continuously for running Claude sessions through the status line. Without a running ADE session, Claude uses the `get_usage` control request and the qualified `/usage` fallback on demand (4.1). Codex accounts are read only by the probe of 1.5; ADE keeps no app-server open, so it does not receive `account/rateLimits/updated`.
- On `account.read_limits` and when the accounts screen or the project's limits block opens, at most once per `reading_min_interval_ms` (config, default 60,000) per account.
- For a move: the source account's reading when the limit prompt is seen (5.2) and every candidate target's reading right before choosing it (5.3), each fresh within `limit_fresh_ms`.
- At the end of each Codex role turn (4.4), when a ceiling or a project share applies to the generation's account, by the same path and with the same minimum interval.
- At each periodic gate check (4.4) of an account where a ceiling or a project share applies to a running role, by the same path and with the same minimum interval.

Each changed reading or idle Claude failure reason is stored (section 7) and published with `account.updated`. Every attempted read, including a failure before the quota command, observes the same minimum interval per account. «Обновить» within that interval keeps the last result and the reason shown in «Лимиты». A failed Antigravity read uses the timestamp of its combined sign-in and limits check. Readings are per account, and «Лимиты» shows them for the project's accounts.


The desktop samples an open Qwen console as soon as its Token Plan page is ready and refreshes a successful reading hourly. After a failed sample, opening Limits, clicking «Открыть окно Qwen» or reloading the page wakes the scheduler for an immediate retry. Consecutive failures move the automatic retry interval through 1, 5, 15 and 60 minutes. A successful reading resets that backoff. When the console returns to Token Plan after showing a sign-in page, ADE samples it again. The helper import and each request have a 3.5-second deadline. A sample can retry once after the vendor renews the page's security context, and only one sample runs in the page at a time.

The window's own persistent browser profile holds the sign-in. The desktop accepts Alibaba Cloud's HTTPS login hosts and allows `github.com` during a ten-minute window after it sees Alibaba sign-in. When the flow lands on an Alibaba console page outside Token Plan, ADE opens the Token Plan page again and samples it. Google blocks OAuth in embedded WebViews ([Google OAuth policy](https://developers.google.com/identity/protocols/oauth2/policies)). The desktop leaves embedded Alibaba sign-in and CAPTCHA frames to the WebView and returns other off-site top-level pages to Token Plan. Removing the account closes its window and removes its browser profile. The desktop checks registered accounts while profiles exist, including after restarting, and retries profile removal while the WebView releases its files.

After the first successful reading, ADE asks Plasma 6 to move that window to the `ADE Qwen` virtual desktop using KWin's D-Bus scripting API. If the compositor cannot move it, ADE hides the window and keeps the WebView and sampler running. Other desktops use the same hide behavior. ADE brings the window back when it detects sign-out. «Открыть окно Qwen» also restores it and keeps it visible until another sign-in. A compositor may refuse focus. The phone shows the same usage and tells the user to open the window on the computer.

The local desktop reports the console result with `account.qwen_console_report` (the `accounts` feature). Paired devices cannot submit a report. The core retains the result in memory while the desktop renews its 90-second lease. On close or sign-out, the monthly reading disappears. The row explains how to resume reading and keeps any existing CLI quota error visible alongside that explanation.

A reading belongs to the sign-in of the home when it was taken. When a sign-in check (1.5) finds the home's sign-in changed (its state, such as signed out, signed in or expired, or its identity), the core deletes the account's stored reading, so its gates (4.4) are `unknown` until a new reading. A check that cannot tell (`unknown`) is such a change too. A read that started under the previous sign-in is not stored.

### 4.4 Ceilings and project shares (ADE-75)

The owner sets how far ADE may use each subscription (`limit_ceiling_percent`, 3.4) and how much of a subscription each project may take (`limit_share_percent`, 3.4). The core enforces both in code: it refuses starts and stops running sessions. No agent decides it. Each limit is a gate, and a gate has one of four states:

- `none`: no limit set (ceiling `null`, share `null` for all limits).
- `under`: the reading shows use below the limit.
- `at`: use reached the limit.
- `unknown`: the reading cannot show which.

`AccountLimitGate` carries the state, `percent` (the use the gate compares, rounded down to a whole percent, or null), `window` (the window that decides, or null) and `resets_at` (when an `at` gate lifts, or null when no reset time is known).

A managed plan applies each primary entry's weekly and optional five-hour share and each overflow entry's configured maximum. A reached gate or removal from the plan stops a running role at its established turn boundary. With switching enabled, the core considers a successor using the managed order in 5.3.

Windows of a reading. The gate reads the account's stored reading (4.1). A window's length is its `window_minutes`. Without one, `five_hour` has 300 minutes and `seven_day` and `seven_day_scoped.<n>` have 10,080. Other windows have no known length. A window ends at its `resets_at`. Without one, it ends at the reading's `read_at` plus its length when that length is known. Otherwise it has no known end. A window whose end has passed has reset: the vendor restarts that window's use at its reset time, so the gate counts it as 0% used until a later reading says more. This differs from 4.2 on purpose. A move needs proof of room on a target now, while a gate holds a cap, and a vendor's own reset time lifts a cap. A window that has not ended is current.

The subscription ceiling C of account X:

1. `none` without a ceiling. A ceiling of 0 is `at` with no window and no reset: ADE does not use the account.
2. `at` when a current window is `reached` or its `used_percent` is at or above C. The gate names the window that lifts last. Its `resets_at` is the latest end of those windows, or null when one of them has no known end, in which case only a later reading or a higher ceiling lifts it.
3. `unknown` when nothing is `at` and any of these holds: X has no reading or a reading without windows; a current window has no `used_percent`; or the reading's stored verdict is `unknown`. A reading that left out a window the vendor reported is stored with verdict `unknown` (4.2).
4. `under` otherwise, with the most used current window.

The share S of project P on subscription X. One formula, stateless, computed when it is needed from ADE's own usage records (adapters.md 7) and X's reading:

1. `none` when S is null («все лимиты»): P is never refused or stopped for its share. The core still computes P's share for display. A share of 0 is `at` with no window.
2. For each current window w with used percent U (100 when the window is `reached` without a percent), take the window's start: its `resets_at` minus its length when both are known, otherwise `read_at` minus its length. A window without a known length has no start.
3. Sum the weighted tokens of `usage_buckets` on account X: Pw for project P from the start of the UTC hour that contains the window's start, and Ow for every other project from the first bucket hour that starts inside the window (the same hour when the window starts on the hour). Aw = Pw + Ow. A bucket cannot tell use before the window's start from use after it, so the boundary hour counts whole for P and not at all for the others. P's share then errs high: a project that used X in that hour only before the window started can stop early, and no project stops late. Weighted tokens are `input_tokens + 1.25 × cache_write_tokens + 0.1 × cache_read_tokens + k × output_tokens`, where k is 5 for Claude Code and 8 for Codex and other clients. These ratios follow the vendors' list prices per token kind and are the same for every model. Only the ratio of weighted tokens within one account matters, because one account has one client.
4. P's share of w is U × Pw / Aw. When Aw is 0, ADE recorded no use on X in the window: all of U was used outside ADE, and every project on X carries the whole of it, so P's share is U. The comparison is exact: the share is `at` when U × Pw ≥ S × Aw, or U ≥ S when Aw is 0. `percent` shows the largest share over the windows, rounded down.
5. `at` when any window is `at`, with the same rule for `window` and `resets_at` as the ceiling. Otherwise `unknown` under the ceiling's `unknown` conditions, or when a current window has no start. Otherwise `under`.

Use that ADE did not see counts against ADE's projects. U includes everything the vendor counted on the account: ADE's sessions in every project, a `claude` or `codex` typed outside ADE, the vendor's own chat apps and other machines. ADE charges that use to projects in proportion to their ledger records, including Codex's verified per-response records. A project alone on an account carries the whole reading. If the ledger has no recorded activity and no known ingestion gap, each project carries the full reading. A share can change when another project uses the same account. Observed usage can overshoot the share during a turn or between vendor readings.

Managed entries use separate weekly and five-hour shares, with the same allocation formula and inclusive comparison. The core recognizes window durations and normalized Claude Code names. A missing required window, a stale vendor reading, or a known unreadable generation overlapping that window makes the configured share unknown. A zero share holds independently of observations. An unlimited share still shows an estimate when available. The managed projection returns the vendor total, estimate and reset from the same window. The subscription ceiling and real vendor limit apply independently across windows. Overflow compares total vendor usage in the named window and holds only when it exceeds the maximum. A missing current observation makes a configured maximum unknown.

New starts. After 3.1 picks account X for a role start or restart in project P (`agent.start`, `agent.relaunch`, and `account.resolve`, which shows what a start would do), the core checks the ceiling of X and then the share of P on X. Neither check applies to accounts other than `subscription` or to sandbox projects. When either gate is `unknown`, the core first reads X's limits once by 4.3's `account.read_limits` path (its minimum interval applies) and checks again. Then the start is refused with `account_unusable` and no fall-through to a later rule (3.1):

| Gate state | `reason` | Extra `details` |
| --- | --- | --- |
| ceiling `at` | `ceiling_reached` | `limit_percent` (C), `window`, `resets_at` |
| ceiling `unknown` | `ceiling_unknown` | `limit_percent` |
| share `at` | `share_reached` | `limit_percent` (S), `percent`, `window`, `resets_at` |
| share `unknown` | `share_unknown` | `limit_percent` |

Unknown is not free: an unknown gate never admits a new start. ADE's shell tabs (3.3) start no agent and are not gated.

Running sessions. A role generation bound to X in project P whose ceiling or share gate is `at` is stopped at the end of its current turn. Neither Claude Code nor Codex documents a pause, so ADE stops the session. An `unknown` gate never stops a running session. The end of a turn is:

- Claude Code: confirmed idle (adapters.md 6.1).
- Codex: an `agent-turn-complete` notification from the generation that came after the tab's latest input. ADE does not count keystrokes to match a completion to a prompt, so a completion that arrives after a follow-up was typed or queued ends the turn by this rule, and the quiet tab below holds the stop while the next turn runs. Codex has no confirmed idle (adapters.md 6.1), so this rule serves only the gate.

While a role runs on X and a ceiling or a share applies, the core re-checks X's gates every `reading_min_interval_ms`, reading X's limits first by 4.3's path, and at once whenever usage on X is committed: a usage batch, or the drain at a session change or at the end of a generation (adapters.md 7). A role counts as idle when its latest end of a turn came after its latest input and its tab has had no input and no output for 2 seconds. A gate stops only an idle role, and a check that finds the turn ended on a busy tab checks again when that period ends. At a reached gate, a Codex turn that waits quietly at an approval dialog after such a completion, such as a follow-up queued with Tab, may be stopped there: nothing is being written, the notification says why, and the owner raises the limit to go on. The core also checks the gates of a running generation when a new reading of X is stored (4.3), when the owner changes a ceiling (`account.update`) or the project's settings (`account.project.set`), and when the generation's turn ends. At the end of a Codex turn the core first reads X's limits (4.3) when a ceiling or a share applies to the generation, and checks the new reading. A generation already at the end of its turn stops as soon as its tab is quiet. The check that stops runs under the tab's lifecycle lock, and it keeps the store locked from reading the gates until the tab's input is held (the same fence as `agent.relaunch` with `wait_ms`, adapters.md 8). A limit, a project setting or a reading saved meanwhile therefore lands before the check or after the stop. A window that reset, or a limit the owner raised before the check, cancels the stop. A start checks the gates again right before the spawn, under the tab's lifecycle lock and without a new read. A relaunch that waited for the end of a turn spawns nothing when a gate became `at` or `unknown` while it waited: it has stopped the running generation as asked, and it returns the refusal. The stop is the orderly exit of adapters.md 5.3: hangup, the grace, then a kill of what is left. The generation ends, the tab shows `exited`, and the role keeps its vendor session for a resume. ADE does not restart the session after the window resets: the owner restarts it, and the start passes the gates again.

Each stop sends the owner a notification on the channels they chose (desktop, Telegram). It names the project, the role and the gate, for example "Stopped at the end of its turn: Work account reached its 90% ceiling". The core records the stop on the generation's binding before it stops it: `AdapterBinding.gate_stop` (`AccountGateStop`: `gate` `ceiling` or `project_share`, `limit_percent`, `percent`, `window`, `resets_at`). The role header shows that recorded reason, «Потолок 90% достигнут, сброс в 14:00» or «Доля проекта 50% достигнута, сброс в 14:00», until its `resets_at` passes. Before a stop, and after the recorded reset, the header shows the live gates in the core's order: the first `at` gate, ceiling before share, and otherwise an `unknown` one. An `at` gate whose `resets_at` has passed shows nothing. At the earliest reset time it shows, the header reads the gates again. The core traces `account.gate_stop` with the account, the terminal and the reason only, and each check that stops nothing the same way: `account.gate_pending` for a stop that waits for the end of the turn or a quiet tab, `account.gate_unknown` for an unknown gate, `account.gate_clear` when no gate holds.

The owner lifts a ceiling or a share by editing it: raising it or setting it to null. The next check uses the new value, so a pending stop is cancelled and new starts are admitted.

Where the gates are shown:

- `Account.ceiling` (`AccountLimitGate`, omitted without a ceiling) on every account the core returns.
- `account.project.get` returns `shares`: one `AccountProjectShare` (`account_id` and the `AccountLimitGate` fields) for each live subscription account. `account.project.set` returns no shares.
- Gates are computed when read, so a view refreshes them on `account.updated` and when the project settings open.

Team shares (vision 35) use the same mechanism. A team share is a third gate in the list each start and each running generation checks, after the ceiling and the project share. It uses the share formula with the usage of the shared project's members on the member's account. Team shares are not in ADE-75.

### 4.5 The Qwen quota reading on the accounts screen

A Qwen account whose stored reading has `source: qwen_quota_error` (4.1) shows two things on the accounts screen:

- under the account's line, in plain words and not only in its details: the subscription's quota is used up, Qwen Code reported it, adehq does not see when it renews, and the note goes away after the next successful request on the account;
- in the account's details, a "Quota" fact with the same explanation in the same words, and the time of the reading (`read_at`).

The reading has no percentage and no reset time, so the screen shows none. An account with no reading shows no line and no fact: an unknown quota is not drawn as empty or as full. The other clients' rows show nothing new. A removed or lifted reading (a successful turn, 4.1; a changed sign-in, 1.5) takes the line away on the next `account.updated`.

## 5. Moving a session to another account

### 5.1 By hand and automatically

A move ends the agent process in a tab and resumes the same vendor session, in the same tab, under another account of the same client. The triggers share one target admission rule (5.3) and one procedure (5.4):

- By hand: `account.move` (`op_id`) from the tab's menu, with the target the owner picks.
- Automatically: the adapter reports a verified limit prompt (5.2) for a tab whose project has `auto_move` on, and the core creates the move itself with `trigger: limit_prompt` and the evidence. A move on this route requires a non-metered target whose subscription billing route is verified. These moves can run before S4 enforces spend caps.
- From a handover: `agent.relaunch` with `session: "resume"` and another account of the same client creates the move with `trigger: relaunch` (`docs/contracts/handover.md` 1.3, ADE-107, card S3-H4). It is a move by hand in every rule of this section and 5.3 to 5.5 except these. It is admitted after the relaunch's own wait (confirmed idle with `wait_ms` above 0, or no wait when the owner chose to stop now) instead of from a verified limit prompt, and that wait, which ends with the writer's input hold, replaces `waiting_turn_end`; the relaunch's receipt is admitted before the wait and the move row only after it, so a wait that times out leaves no move row, and a target refused by 5.3 after the wait fails the relaunch with nothing stopped (handover.md 1.3). Its `evidence` is the 5.2 evidence when the session is idle at a verified limit prompt at its admission, and null otherwise, and only a move with evidence writes a departure. Its rollback starts the source with the outgoing generation's own model and effort, since the relaunch may have asked for others. The relaunch's result carries the move. Its failure carries the move's error, with `details.move_id` only once the move row exists and `details.outcome` and `details.lost` only when the move recorded an outcome; a refusal by 5.3 after the wait has the refusal's own details and no move fields (handover.md 1.3).

Supported moves (S10-g and S10-h):

- Claude Code, Qwen Code and Codex sessions, by hand and automatically (S10-g, S10-o, ADE-137, S10-h).
- For automatic moves, the Qwen Code exception for missing quota readings does not apply (4.3). A verified Qwen prompt still offers a move by hand.
- Only from a session idle at the limit (5.2): the turn ended at a usage limit and, for Claude Code, no automatic continue is waiting. There is no move with `evidence: null`, except one with `trigger: relaunch` (above).
- Codex moves require ADE-created homes linked to the shared store (2.4, 5.5). Adopted homes and homes created before the store yield `plain_home`. Antigravity has no second account.
- Other requests are refused with `move_not_supported` and a reason (6.4).

Rules for both triggers:

- One move per role at a time, by hand or automatic, under one per-role lock (the unique index of section 7). A tab with no role counts as its own role. A second request gets `move_in_progress` with the running `move_id`.
- Same client only.
- One admission rule (5.3). A move by hand passes the same checks as an automatic one, with one difference: the owner names the target instead of the project's list supplying it.
- Metered targets (1.4), including `overage: unknown`, are always skipped by automatic moves. A manual move onto one before S4 is refused with `metered_target` (`missing` includes `enforced_cap`).
- Automatic moves additionally verify the resumed session's billing route using bounded settings reads and the prepared launch environment. Codex must have a verified ChatGPT sign-in and use the built-in `openai` provider in the resume and target config. Claude Code must have a verified subscription sign-in, with no configured provider or credential override. Qwen Code must use subscription authentication, with no API-key auth type selected in its settings. A target whose route cannot be verified is skipped with `billing_route_unknown`. The core checks again before spawn. The manual preview shows the same finding as a warning.
- After S4, a move onto a metered target needs both: an enforced cap for that account in the project's allowed list, and the owner's confirmation for that one move. The UI warns each time, in plain words, that this account may spend money and that the owner pays for what the session uses there, up to the cap. It sends `confirm_spend: true` only after the owner confirms; a request missing either is refused with `metered_target` and `missing` naming what is absent. An automatic move cannot carry the owner's confirmation, so automatic moves never land on metered targets.
- Never back to an account the role left on a verified limit before that limit's window resets (5.3), by hand or automatically.

### 5.2 Verified limit prompt, per client

A prompt is verified when the client's own signal and a second piece of evidence agree. The adapter (ADE-15) detects the signal; the core checks the evidence. A move by hand from a session at a limit prompt carries the same evidence, so a successful one writes a departure too (5.3).

| Client | Client's signal | Second evidence |
| --- | --- | --- |
| `claude_code` | The status line of a waiting session, "Usage limit reached · limit resets 3:45pm" ([interactive mode, wait for a usage limit to reset](https://code.claude.com/docs/en/interactive-mode#wait-for-a-usage-limit-to-reset)); or a `StopFailure` hook with `error: "rate_limit"` ([hooks, StopFailure](https://code.claude.com/docs/en/hooks)) supplied by the adapter's launch settings | A status-line reading from the same session with a window at 100% whose `resets_at` is in the future. `StopFailure` `rate_limit` alone is not enough: its own example carries `"error_details": "429 Too Many Requests"`, a short rate limit rather than a plan limit |
| `codex` | The bound rollout's `task_complete.error.codex_error_info: "usage_limit_exceeded"` ([turn completion](https://github.com/openai/codex/blob/rust-v0.177.0/codex-rs/core/src/tasks/mod.rs#L1119-L1144), [protocol](https://github.com/openai/codex/blob/rust-v0.177.0/codex-rs/protocol/src/protocol.rs#L2373-L2379), [rollout persistence](https://github.com/openai/codex/blob/rust-v0.177.0/codex-rs/rollout/src/policy.rs#L143-L178)). | A fresh source-account `account/rateLimits/read` with a reached bucket or a window at 100%, whose reset, if supplied, is still in the future ([app-server, account rate limits](https://learn.chatgpt.com/docs/app-server)). |
| `qwen_code` | The 402 `insufficient_quota` message of 4.1 | The message comes from the server's reply, so it stands alone; its `reset_at` is the window end, and without one the source counts as full until a later session succeeds on it |
| `antigravity` | not used: one account (1.2) |  |

Idle at the limit prompt (Claude Code). What Claude Code does at a limit ([interactive mode, wait for a usage limit to reset](https://code.claude.com/docs/en/interactive-mode#wait-for-a-usage-limit-to-reset)):

- It "waits in the open session and continues the task on its own after the limit resets", showing `Usage limit reached · limit resets 3:45pm` and `Continuing automatically at 3:45pm · Esc to cancel`.
- "Automatic continue is on by default in interactive sessions signed in with a claude.ai subscription".
- If "You exit Claude Code: the wait doesn't restart when you resume the session".

A move ends the process, so it would drop that pending continuation. A move is therefore admitted only when the adapter reports the session idle at the limit prompt: the limit line shows and no wait runs. The documented cases are:

- after `Automatic continue cancelled`;
- after `Automatic continue stopped after repeated usage-limit hits`;
- at the usage-limit options menu, which Claude Code opens "whenever automatic continue is off" (same section).

While a wait runs, `account.move` is refused with `move_not_supported` (`reason: "continuation_pending"`). The UI tells the owner that cancelling the wait (Esc) is their choice and drops the continuation. ADE never cancels the wait and never changes `autoContinueAtUsageLimit` itself.

What the core reads to say "idle at the limit prompt" (S10-g). The adapter's states are in adapters.md 5.3 and 6.1. A Claude generation is idle at the limit prompt when all of these hold, read from the stored state of the tab's current generation at the moment of the request:

- the tab is a role tab whose generation runs, and its binding is verified (adapters.md 5.2);
- its state is `at_limit` and its `limit` has kind `usage_limit` with a `resets_at` in the future: the status-line evidence of the table above, since `StopFailure` `rate_limit` alone gives only the kind `rate_limit`;
- confirmed idle has been seen and no input or hook report has cleared it since (adapters.md 6.1).

The refusals follow the first condition that fails, as `move_not_supported` (6.4):

| Reading | `reason` |
| --- | --- |
| a turn runs or waits for the owner (`running`, `waiting_approval`, `starting`) | `not_idle` |
| `at_limit` with a `usage_limit` and no confirmed idle: a wait may run | `continuation_pending` |
| any other state, a `rate_limit` without status-line evidence, or a generation that is not running | `not_at_limit` |
| no verified binding, or no session id | `no_session_id` |

The evidence a move by hand stores is `AccountMoveEvidence` with `signal: claude_stop_failure_rate_limit`, a `detail` that names the status-line window, and `reading` set to the source account's stored reading at that moment (null when it has none). `claude_usage_limit_line` is not used: ADE does not read the screen for it (adapters.md 6.2).

Near a limit Claude may also "keep working briefly to reach a stopping point" on a wrap-up allowance, shown as "Usage limit reached · wrapping up" (same page). That session is not idle until the turn ends.

Idle at the limit (Qwen Code, S10-o). Qwen Code has no automatic continue and nothing waits for a reset: after the subscription's 402 the session sits at its prompt and the next thing that happens is the owner's input. Qwen Code has no confirmed idle either (adapters.md 6.4), so "idle" for Qwen is read from what has not happened since the failure. A Qwen generation is idle at the limit when all of these hold, read from the stored state of the tab's current generation at the moment of the request:

- the tab is a role tab whose generation runs, and its binding is verified (adapters.md 5.2);
- its state is `at_limit` and its `limit` has kind `usage_limit`: the subscription's 402 `insufficient_quota` (4.1, adapters.md 6.4). A `credits_depleted` limit, any other provider's own 402, is not an account's quota and does not qualify. The 402 stands alone as the signal (table above), so there is no second piece of evidence and no `resets_at`;
- the limit is the one that a `StopFailure` proved: the `billing_error` failure whose own session record (the `prompt_id` of that failure) shows the subscription's 402. The quiet is that failure's and nobody else's: after it, the adapter saw no input to the tab (the writer's last write is the one the adapter noted at that failure), and no report of any kind but a `Notification`: not `UserPromptSubmit`, `PermissionRequest`, `PostToolUse`, `PostToolUseFailure`, `Stop`, `SessionStart` or another `StopFailure`, whether or not that other failure's record proves anything. Any such report ends the quiet for good, and a later 402 that is proved only by a failure after it takes the mark of that failure, not the earlier one. Activity that arrives before a late session record is found counts as well: the mark of a failure whose record is not found yet is dropped by any report that comes first, so a record found afterwards does not bring the quiet back. A `Notification` of any kind leaves the mark as it is: `idle_prompt` and `auth_success` say nothing about a turn.

The refusals follow the first condition that fails, as `move_not_supported` (6.4):

| Reading | `reason` |
| --- | --- |
| a turn runs or waits for the owner (`running`, `waiting_approval`, `starting`) | `not_idle` |
| `at_limit` with a `usage_limit` and input or activity since the failure | `not_idle` |
| any other state, a `credits_depleted` limit, or a generation that is not running | `not_at_limit` |
| no verified binding, or no session id | `no_session_id` |

`continuation_pending` is never given for Qwen. The evidence a move by hand stores is `AccountMoveEvidence` with `signal: qwen_quota_exhausted`, a `detail` that says the subscription's quota error (402) stopped the session and nothing happened since, and `reading` set to the source account's stored reading at that moment: the `qwen_quota_error` reading of 4.1 (null when the reading was not written). The departure that a successful move records (5.3) has no `until`, since the 402 carries no reset time: it holds, for every role, until a successful subscription turn on S (adapters.md 6.4, the successful turn of the subscription) ends it. A change of S's sign-in, which clears S's reading, does not.

Idle at the limit (Codex, ADE-137). The current generation runs with a verified binding. Its latest turn record is the completion above, written since that binding was verified. A later turn start, abort, completion, approval request, or PTY write clears eligibility. The core rechecks the rollout and the writer before holding input. Missing limit evidence yields `not_at_limit`, an active turn or input after the completion yields `not_idle`, and a missing or unverified binding yields `no_session_id`. The move stores `codex_usage_limit_exceeded` and the corroborating source-account reading. The departure lasts until the latest reset in the reached windows, or until a later reading shows room when none has a reset. The same evidence applies when a future relaunch move records a verified limit prompt.

### 5.3 The admission rule and choosing the target

One rule admits a target, for moves by hand and automatic moves alike. A target T for a session of role R on account S must pass all four checks; the `AccountMoveSkip` reason for each failure is in brackets:

1. T is a live account of the same client and not S. Its home is `ok` (`home`) and its sign-in is not `signed_out` or `expired` (`signed_out`).
2. R has no departure from T whose window has not reset (`left_on_limit`). Every successful move that carries evidence of a verified limit prompt (5.2), by hand or automatic, records `{role R, account S, until}` in its `done` transaction (5.4). `until` is the latest future `resets_at` of the evidence; when unknown, the departure lasts until a later reading of S shows room. A Qwen Code account has no reading that can show room (4.2), so there an undated departure lasts until a successful subscription turn on S ends it (5.2), and a change of S's sign-in does not.
3. A reading of T taken now (4.3), within `limit_fresh_ms`, has `verdict: room` (`reading_full`, `reading_unknown`). An empty or partial reading never qualifies (4.2).
4. T is non-metered (1.4): `kind: subscription`, `overage: none`, and the sign-in the client reports now is the subscription one. ADE checks it with T's environment in the tab's working directory (1.5): Claude Code must report `authMethod: "claude.ai"`, so no `apiKeyHelper`, profile, federation or provider credential from a settings file or the environment has taken over; Codex must report `account.type: "chatgpt"`. Otherwise T is metered (`metered`), and the move is refused (5.1): an automatic move skips it, and a move by hand gets `metered_target`. After S4 a move by hand passes this check with an enforced cap plus `confirm_spend`.

Qwen Code targets (S10-o). Qwen Code exposes no reading and no status command (4.1, 1.5), so two of the four checks read differently, and only for Qwen. Check 3: a stored reading of source `qwen_quota_error` is `full` (`reading_full`) whatever its age, unless a reset time in it has passed, when it is `room`; and the lack of any reading is `room`, the stated exception of 4.2, since "unknown counts as full" would otherwise refuse every Qwen target for ever. A target that is out of quota but has no 402 recorded is found out by the session itself, which stops at its limit again; the departure rule (check 2) stops the role from coming straight back. Check 4: there is no sign-in to ask the client for, so a Qwen target is non-metered when it is a `subscription` with `overage: none` and the stored sign-in of check 1 is not `signed_out` or `expired`. The stored sign-in proves only that a credential exists, so the launch carries the guarantee the check cannot: every Qwen subscription launch, the resumed one of a move included, passes `--auth-type qwen-subscription` (adapters.md 4.4) unless the home's `settings.json` already selects it, and the flag outranks the provider that the home's `settings.json` selected, so a home switched to another provider is not used under the subscription's label and no check of that file is needed. The same launch is the one right before the spawn. No Qwen program runs for the check. The other clients keep the rule as written.

A move from or to a plain home is refused before any check (5.5, `plain_home`): the same refusal for the source and for the target, from one function, at admission and again right before the spawn. A Codex target also needs approval for ADE's SessionStart hook in the target home's `config.toml`. A bounded read checks for a `trusted_hash` string at `hooks.state."<canonical home>/hooks.json:session_start:0:0"`. An entry with `enabled = false` fails the check. Codex saves this approval when the owner uses `/hooks`. Otherwise the core refuses it with `codex_trust_pending` before stopping the source, and asks the owner to open Codex on the target account and approve the hooks with `/hooks`. The same check runs before the spawn.

An automatic move takes candidates only from the project's allowed list (3.4), in its order, never the client default or any other account. The first candidate that passes is the target. If none passes, no move starts and the session stays as the client left it. The core then stores an `AccountMoveBlocked` record and publishes `account.move.blocked` (6.3) with the evidence and every skipped candidate with its reason. The record has no target account. The UI lists it with the items waiting for the owner («Ждёт вас») until the tab's session ends or a later move of that role succeeds.

A move by hand checks the owner's target against the same four checks, in the order 1, 2, 4, 3: check 4 needs no reading, and an `api_key` or `prepaid` account, which has none, must be told it is metered and not that its reading is unknown. A failing check is refused with `no_move_target`, whose `skipped` holds that one target and its reason. The exception is a metered target, which gets `metered_target` (5.1). Before the checks, the target must exist (`not_found`), be of the tab's client (`invalid_argument`, `reason: "client_mismatch"`) and not be the source account (`invalid_argument`, `reason: "same_account"`).

"A reading of T taken now" (check 3) means the core reads T's limits by the path of 4.3 (`account.read_limits`, with its minimum interval) and then rechecks the stored reading with the move's freshness, `limit_fresh_ms` (`refresh_verdict` with the move limit): a reading older than that, or one whose reset time has passed, is `unknown`. So a reading that was too old when the move was asked is read again first, and one that the read could not refresh (a Claude account with a running session keeps only its status-line reading) refuses the move with `reading_unknown`.

The target must also pass the gates of 4.4 for the tab's project: its subscription ceiling and the project's share on it, with the one fresh read for an unknown gate that a start has. This comes after the four checks, so the admission order is the four checks, then the gates. A gate that is reached or unknown refuses the move with `account_unusable` and the reasons and `details` of 4.4 (`ceiling_reached`, `ceiling_unknown`, `share_reached`, `share_unknown`), which say why. The whole rule of this section runs again right before the target's spawn (`starting`, 5.4), whatever the age of the move: the four checks with the sign-in the client reports then, a reading taken then, and the gates, as every start checks its gates. A change in between, such as the owner making T metered or T's reading reaching its limit, refuses the move with the reason above and spawns nothing. Sandbox projects and accounts that are not subscriptions are not gated (4.4).

For managed selection, the [account plan](account-plan.md#selection-and-lifecycle) supplies the ordering and handover rules. The lifecycle slice composes the per-kind ranking from ADE-275 with the shared gates, exhausts primary before checking overflow, and routes an eligible target to a same-client resume or fresh handover. The existing live billing and sign-in checks still govern unattended admission.

### 5.4 Steps and rollback

Admission records the move row (`AccountMove`) under the per-role lock, with:

- its trigger and evidence. A move by hand is admitted only from a verified limit (5.1, 5.2) and stores that evidence; no move of this stage has `evidence: null` except one with `trigger: relaunch` (5.1), and every successful one with evidence writes a departure.
- source and target;
- the tab's current generation;
- the vendor session id the adapter reports for the tab. A move needs that id; a tab without one gets `move_not_supported` (`reason: "no_session_id"`).

Every step runs in the terminal's serial order (core-ipc 4.5.9): a step holds the tab's lifecycle lock while it works and releases it between steps and while it waits for the target's confirmation, so a request can act between two steps. While a move runs, a view's `terminal.respawn` for the tab is refused with `conflict` (`details.state: "moving"`), and so are `agent.relaunch` and `agent.start` for its role, input to the tab (`terminal.input`, answered `conflict` with `details.state: "moving"` in every phase, before the stream's mode and the generation are looked at, so it also holds while the source has ended and the target has not started), and a second `account.move` (`move_in_progress`). Input is refused rather than listed as lost because no text can be kept after a rollback that stopped the generation it was typed into: a refusal is the smaller loss, and the tab's header shows that a move is running. A close still wins: for a role tab that is `role.remove`, and `agent.stop` ends the generation as well. Either one marks the move, waits for the step in progress, and the move then ends `failed` with `interrupted`, starts nothing and does not roll back; the role request goes on with whatever generation exists at that point. The mark is checked again under the project's role lock right before the target's spawn, so a close that came between two steps cannot be followed by a spawn. A move ends only the generation it started itself, by that generation's number, never another one, such as a session the owner started after the close. A move's own steps never call `terminal.close`.

| State | Step |
| --- | --- |
| `waiting_turn_end` | Wait until the adapter reports the end of the current turn, at most `move_turn_wait_ms` (config, default 600,000). A Claude session idle at the limit prompt (5.2) has already ended its turn, so this state passes at once; if the confirmation was cleared between the request and this step, the wait is for the adapter to confirm idle again with the session still at the limit prompt, and the same bound applies. The step ends by holding the tab's input, so the owner cannot type between the check and the stop (the fence of 4.4's stop). Timeout: `failed` with `timeout` (`what: "turn_end"`) and no `outcome`; nothing changed and the old binding stays. |
| `stopping` | The adapter's orderly exit for the client (ADE-15). If the process still runs after the grace, the core runs steps 1 to 3 of the close procedure of core-ipc 4.5.9, as 4.5.10 does after a root exit; it does not call `terminal.close`, which would mark the tab `closed`, and `terminal.respawn` refuses closed tabs. One transaction then ends the generation (`reason: exited`) with 4.5.10's survivor evidence and marks the tab `exited`, never `closed`. If the stop timed out (`Wedged`), or the generation's survivors stay `possible` after it (adapters.md 5.3), the old process may still write the session, and the lease of adapters.md I4 would refuse the target's spawn and the rollback's, so the move ends `failed` with `timeout` (`what: "stop"`) and no `outcome`. The tab stays `exited` with the old binding, and nothing is started. |
| `preparing` | Claude Code: carry the session's history into the target home (5.5) and record what was carried: the path, the byte length and the SHA-256 of the carried transcript. Qwen Code: nothing to carry, since every created home uses the one runtime directory (5.5); the step checks that the session's record is in that directory and records no `carried` file. The Claude text that follows applies to Claude Code only. The same-id check of 5.5 is also made at admission, read-only, so a move that would end in `history_conflict` is refused before the session is stopped; this step makes it again. Codex also carries nothing. Both homes must use the shared store, and the bound id must have a rollout in its shared `sessions/` at admission and in this step. For Qwen the admission check is that the session's file is in the shared runtime directory (`not_resumable`, `reason: "missing"` otherwise). The admission rule of 5.3 is not run here but in `starting`, right before the spawn. |
| `starting` | The move itself starts generation n+1 in the same tab, in the order of core-ipc 4.5.11: queue for a cwd in a worktree, admission with a `spawning` generation, spawn, record. It uses T's environment (3.2) and the adapter's resume command for the same vendor session id. Right before the spawn the whole rule of 5.3 runs again, with a reading taken then; if it fails, nothing is spawned and the move rolls back with that refusal as its failure. The account's kind and overage are read once more in the store's lock section that commits the spawn, because the launch planning before it runs without that lock: an edit that lands during the planning refuses the move with `metered_target`. The close mark is read again under the project's role lock, which the spawn then holds. |
| `verifying` | The adapter confirms three things. First, the same vendor session id (ADE-15's identity check). Second, the transcript the resumed generation actually uses: the adapter reports the `transcript_path` that Claude Code passes to the generation's `SessionStart` hook (source `resume`); `transcript_path` is a common hook input field, "Path to conversation JSON" ([hooks, common input fields](https://code.claude.com/docs/en/hooks#common-input-fields)). Its canonical path must equal the canonical path of the file ADE carried into the target home. `claude --resume <session-id>` looks first in "The current project directory and its git worktrees" ([sessions, resume by session ID or name](https://code.claude.com/docs/en/sessions)), so a same-id transcript of a worktree's project could win over the carried copy. Third, that file still begins with the carried bytes (the same length prefix and SHA-256). Any mismatch rolls back. For Qwen Code, with no carried file, the second and third points are one: the core resolves the session's record in the shared runtime directory (2.4) the way the usage reader does, the one regular file `<runtime>/projects/<project>/chats/<session id>.jsonl` for the moved session id, and the `SessionStart` hook (source `resume`) must report a `transcript_path` whose canonical path is that very file and lies under the canonical shared runtime directory, so a `projects` folder that was moved elsewhere and linked back does not count. A directory with the file's name, a same-named file under a nested `projects` folder, a path outside the shared directory, a missing file and a path the hook did not report all fail the check. Qwen Code's hook does carry the field (recorded, adapters.md 6.4); a `Confirmed` without it, or with another path, rolls back. Codex uses the live native process of this generation's `codex resume <id>` launch and the rollout for that id in the shared store. Codex queues `SessionStart` on resume and runs it inside the first turn ([queue](https://github.com/openai/codex/blob/rust-v0.177.0/codex-rs/core/src/session/session.rs#L2367-L2403), [first turn](https://github.com/openai/codex/blob/rust-v0.177.0/codex-rs/core/src/session/turn.rs#L382-L399)). The binding can therefore still be `pending` for the expected id. If a trusted hook has already reported a mismatch, verification fails. ADE submits no prompt. The root process must still be alive by the platform's exit state. For Claude and Qwen, a hook confirmation counts only while the current binding is verified for the moved session id. For Codex, a recorded native process must still be alive and the binding must be pending or verified for that id. The verification wait is bounded by `move_confirm_ms` (config, default 120,000, adapters.md 5.3); `Mismatch`, `Confirmed` without a required `transcript_path`, `Ended` and the bound's expiry all roll back; the failure the move records for an expiry is `timeout` with `what: "confirm"`. |
| `done` | Only while the target's generation is still running with the moved session id. Claude Code and Qwen Code require a verified binding. Codex repeats the live native-process and shared-rollout check of `verifying` and accepts a pending binding for that id. Its first turn's trusted `SessionStart` verifies the binding or marks it unverified (adapters.md 5.2). If the check in `done` fails, the move rolls back. One transaction: the tab's binding for the client, R's saved account (3.4), and the departure record (5.3) when the move carries evidence. The departure's `until` is the latest of the reset time the adapter reported at admission, which the move keeps, and the reached windows of the source's reading. `outcome: moved`, `lost` empty. The tab's binding is its `terminal_accounts` row (section 7), and R's saved account is its `role_accounts` row. Neither is written before this transaction, not even by the target generation's own launch, which is started as an explicit launch that leaves the role's saved account alone. A running generation shows the account of its own launch, so the tab header shows T from `starting` on and S again after a rollback; a tab that a crash left `lost` has S pinned by the recovery (below). |
| `rolling_back` | Entered from `preparing`, `starting` or `verifying` on any failure. End the target generation if one started (as in `stopping`). Then start a generation with S's environment and the same session id, and verify it the same way against the source history. Codex again accepts the pending binding with the live native resume and shared rollout. Only the generation the move started is ended, by its number. Success: `failed` with `outcome: rolled_back` and `lost` naming what the restart could not bring back: `pending_continuation` if the adapter saw a scheduled continuation when the move began (5.2 admits none, so this marks a defect), and `prompt_input` if text was typed and not sent. Failure: `failed` with `outcome: old_lost` and the same `lost`; the tab stays `exited` with the old binding, and «Ждёт вас» names it. A rollback is never reported as success. The failure that started the rollback stays in `failure` whatever the outcome. A move that ends by `interrupted` (a close, or a crash) does not enter this state. |

The binding changes only in the `done` transaction, so a crash at any step leaves the old binding. At start-up a move left running ends `failed` with `interrupted`, with no `outcome` (the core's crash ended every terminal anyway, core-ipc 1.6), and the same transaction changes nothing else. Its tab is `lost`, and the same transaction saves S as R's account, explicit, so that a later resume of the role runs on S whatever the default account or the project's preference is at that time (3.1 rule 2); the session was never moved, and T holds only a copy of its history. History the move carried stays where it is; the prefix rule of 5.5 makes that harmless. If the target's generation had started, it is ended by the same recovery as any generation and its survivors are recorded as for any crash (core-ipc 4.5.10). The S10-g card tests rollback and a crash in each state.

### 5.5 History per client: what a move carries, and the sharing research

A move needs the session's history to be findable from the target home. Card S10-i researched the sharing per client (reports ADE-87 and ADE-89) and the lead settled it (A2): Claude Code keeps the one-file carry; Codex and Qwen Code share one store among all ADE-created homes and carry nothing; for Codex and Qwen Code a home ADE did not create, or a Codex home made before the shared store (2.4), is a plain home, whose moves are refused with `plain_home`. [Continuing a past session](past-sessions.md) on its own account needs no move. A Claude Code source can be adopted, including the default home where hand-started sessions live. Refusing it would prevent continuing those sessions on another account. ADE only reads the one file there, as `claude --resume` would. An adopted Claude Code home can also be the target, including the default home. After the target checks pass, ADE may add that one transcript there or extend an earlier byte prefix of it (the rule below). It never overwrites divergent history. A Claude move carries only the one session it resumes, copied into the place where the target home's client looks for it, never the account's whole history. A Codex or Qwen move resumes the session by its id in the target, since the store is the same:

| Client | Where history lives | What the vendor documents for using it from elsewhere | Carry or sharing in S10 | What is left open |
| --- | --- | --- | --- | --- |
| `claude_code` | `<home>/projects/<project>/<session-id>.jsonl`, `<project>` derived from the working directory ([sessions, where transcripts are stored](https://code.claude.com/docs/en/sessions#where-transcripts-are-stored)) | "Move the session file. Persist `~/.claude/projects/<encoded-cwd>/<session-id>.jsonl` ... and restore it inside any directory under `~/.claude/projects/`" ([Agent SDK sessions, resume across hosts](https://code.claude.com/docs/en/agent-sdk/sessions)); `claude --resume <session-id>` searches "The current project directory and its git worktrees" then "Every other project on this machine", and "a hand-copied duplicate makes Claude Code report not-found" ([sessions](https://code.claude.com/docs/en/sessions)); `claude --resume <transcript-path>` "Resumes the session stored in the `.jsonl` transcript file at that absolute path" (same page), with no statement of where the continued session is written | Copy the transcript to the same relative path under the target home. A file already there is replaced only if it is a byte prefix of the source (the same session's earlier state, from an earlier move back and forth); anything else stops the move with `move_not_supported` (`reason: "history_conflict"`), because two different files with one id make the lookup fail. The carried length and SHA-256 are checked in `verifying` (5.4) | One transcript store all Claude homes point to (for example `projects/` as a link to an ADE folder). Not documented by Anthropic; auto memory lives under the same `projects/<project>/memory/` ([sessions](https://code.claude.com/docs/en/sessions#name-the-project-directory-yourself)) and would be shared too. Also qualify `--resume <transcript-path>`: whether it appends to the old home's file, which would make a carry unnecessary |
| `codex` | Rollouts under `$CODEX_HOME/sessions` (`SESSIONS_SUBDIR`, [rollout lib.rs at rust-v0.175.0](https://github.com/openai/codex/blob/rust-v0.175.0/codex-rs/rollout/src/lib.rs)); lookup by id prefers the SQLite state database, then falls back to searching rollout file names ("Prefer DB lookup, then fall back to rollout file search", [list.rs](https://github.com/openai/codex/blob/rust-v0.175.0/codex-rs/rollout/src/list.rs)); `codex resume [SESSION_ID]` ([developer commands](https://learn.chatgpt.com/docs/developer-commands)) | `CODEX_SQLITE_HOME` "Sets where SQLite-backed state is stored" ([environment variables](https://learn.chatgpt.com/docs/config-file/environment-variables)); nothing on sharing sessions between homes | No carry, by A2. ADE-created Codex homes share one `sessions/`, one `archived_sessions/` and one `CODEX_SQLITE_HOME` (2.4, 3.2), built at `account.create`, so a thread has one rollout set and one database row however many homes resume it. A carry is unsafe: the database row that exists beats a carried file, and a thread reverted or forked has several rollout files that refer to each other by rollout id, which the reader accepts only under the home's own folders (ADE-87, X1, X5, X6). The thread-revert path of `recorder.rs` gives a thread a new rollout file with the same thread id; one database and one folder make the row point at the current one for every home. ADE runs `codex resume <id>` in the target home. A home ADE did not create, and a Codex home made before the store, is a plain home. The core refuses a move from or to one with `plain_home` | CI evidence (ADE-89, run 48696045909): shared sessions plus one `CODEX_SQLITE_HOME` resume on the reverted history. Open: a ChatGPT-account resume check (`cli_resume_account_check`, off in 0.177.0, ADE-87 X7) would end every Codex move in the existing `not_resumable` rollback; map it when a release turns it on. The shared database mixes the threads, goals and memories of every created Codex account in the vendor's own pickers (ADE-87 X10); ADE resumes by id and never by `--last` |
| `qwen_code` | Session records in the runtime directory, `QWEN_HOME` unless `QWEN_RUNTIME_DIR` is set ([settings.md](https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/configuration/settings.md)) | `QWEN_RUNTIME_DIR` "Overrides the runtime output directory (session records, logs, todos)" (same page) | No carry. ADE-created Qwen homes all get one `QWEN_RUNTIME_DIR` (`<data>/accounts/qwen_code-runtime/`) from the start, set in the launch environment by 3.2, so a session's record is the same file for every created home and a move resumes it by id: `qwen --resume <id>` finds `projects/<project>/chats/<id>.jsonl` there, for the same working directory, and appends to it (ADE-87, section 4; CI run 48696045909). A Qwen account whose `home.origin` is `adopted` is a plain home, since its sessions stay wherever the owner's own environment and the client's rules put them, and ADE does not set its runtime directory. The mark is that stored origin, kept across removal and restoration (2.3), read by one core function (`plain_home`) that the admission of 5.3 calls, so a move from or to a plain home is refused `move_not_supported` (`reason: "plain_home"`) from one place; the function names the Codex homes without the shared store as well (see its row). The accounts screen says it in the account's details ("History: in the folder itself" against "History: in adehq's shared Qwen folder"). `verifying` checks the shared directory (5.4). A move leaves the other account's credentials where they are: they are in each `QWEN_HOME` | A plain home's session could move by one file copy into the shared directory, or the owner's own `QWEN_RUNTIME_DIR` could be set, which changes where a plain `qwen` writes, so only with the owner's consent. Neither is built: a plain home stays refused. The shared directory also shares todos, logs and temporary files, and `--continue` can pick the other account's session; ADE resumes by id (ADE-87 Q5) |
| `antigravity` | Conversation databases under the CLI's folder, scoped to the working directory ([conversations](https://antigravity.google/docs/cli/conversations)) | none | no move (1.2) | none until a second account is possible |

## 6. Wire additions

### 6.1 Feature and where things live

A paired phone that negotiates `accounts` gets all implemented account operations in `welcome.grants`, including writes. Role principals cannot negotiate `accounts` and receive none of its grants.

The accounts operations, events and error codes form the protocol-1 feature `accounts` (core-ipc 2.7): a core sends them only on a connection whose `hello.features` named `accounts`. Following the lead's schema rule for this card, the value types, event data and operation `*_args` and `*_result` definitions are in `common.schema.json`, in one block at the end of `$defs`, every name starting with `Account` or `account_`. The request and response wrappers, the conformance examples and the Rust types come with the S10 core card (S10-a), in a new family file `accounts.schema.json` with `accounts.valid.json` and `accounts.invalid.json`; that card names `crates/ade-core/tests/conformance.rs` and `crates/ade-core/src/wire/requests.rs` as files it changes. The optional `Terminal.accounts` and the `terminal.create` and `terminal.respawn` binding fields follow 3.3.

### 6.2 Operations

Conventions are core-ipc 4.1's (class, target, idempotency). Op names follow core-ipc's syntax; definitions are `account_<name with . as _>_args` and `_result`.

| Operation | Class | Target | Idempotency | Section |
| --- | --- | --- | --- | --- |
| `account.detect` | read | none | none needed | 2.1, 2.2 (`rescan?`) |
| `account.probe_home` | read | none | none needed | 2.2 |
| `account.list` | read | none | none needed | 1.3 |
| `account.register` | write | none | `op_id` | 2.3 |
| `account.create` | write | none | `op_id` | 2.4 |
| `account.update` | write | account | by value | 1.3, 1.4, 2.5 |
| `account.set_default` | write | account | by value | 1.6 |
| `account.remove` | write | account | `op_id` | 2.6 |
| `account.check_sign_in` | write (stores the result) | account | by value | 1.5 |
| `account.sign_in` | write | account | `op_id` | 1.8 |
| `account.read_limits` | write (stores the reading) | account | by value | 4.3 |
| `account.resolve` | read | project or none | none needed | 3.1 |
| `account.model_options` | read | project or none | none needed | core-ipc 14.3 |
| `account.model_options_refresh` | write (stores the catalogue) | account | by value | core-ipc 14.3, proposed with `account_model_catalog` |
| `account.profile.review` | read | account | replaces prior review | 2.3 |
| `account.profile.cancel` | release review | review | by value | 2.3 |
| `account.profile.confirm` | write | review | `op_id` | 2.3 |
| `account.project.get` | read | project | none needed | 3.4 |
| `account.project.set` | write | project | by value | 3.4 |
| `account.move` | write | terminal | `op_id` | 5.1, 5.4 |
| `account.move.get` | read | move | none needed | 5.4 |
| `account.install` | write | none | `op_id` | 2.7 |
| `account.install.get` | read | none | none needed | 2.7 |
| `account.client_icons` | read | none | none needed | core-ipc 14 |
| `account.own_skills.get` | read | none | none needed | 2.8 |
| `account.own_skills.preview` | read | none | none needed | 2.8 |
| `account.own_skills.set` | write | none | by value; `back` swaps the two versions, so it is never repeated by itself | 2.8 |

`account.move` returns at admission with the move in `waiting_turn_end`; progress comes as `account.move.updated` events and `account.move.get`. Its `op_id` receipt is the admission; the move's own outcome is in the move record, which outlives the receipt (section 7).

### 6.3 Events

Topic `accounts` (`AccountTopic`), added to `events.subscribe`'s topics by S10-a.

| Event | `data` def | When |
| --- | --- | --- |
| `account.added`, `account.updated` | `account_data` | register, create, update, default change (both accounts), sign-in check, new reading, home state change |
| `account.removed` | `account_removed_data` | remove |
| `account.client_version.updated` | client, program, version | version probe reported a different result (2.1) |
| `account.project.updated` | `account_project_data` | project settings set or changed by a removal |
| `account.move.updated` | `account_move_data` | every state change of a move |
| `account.install.updated` | `account_install_data` | every state change of an install, and its output at most four times a second (2.7) |
| `account.move.blocked` | `account_move_blocked_data` | an automatic move found no target (5.3); no move exists, so there is no target account and no `AccountMove` |

A tab whose bindings change publishes `terminal.updated` as usual.

### 6.4 Errors

`AccountErrorCode` lists the codes the feature adds; core-ipc's codes keep their meaning (`not_found`, `already_exists`, `conflict`, `invalid_argument`, `timeout`, the path codes). Details, which S10-a adds to `DetailsByCode`:

| Code | Retryable | Meaning; `details` |
| --- | --- | --- |
| `no_account` | no | No rule of 3.1 names an account. `client`. |
| `account_unusable` | no | The account a rule named cannot start. `account_id`, `reason`: `home_missing`, `signed_out`, `expired`, `client_not_installed`, `runtime_unavailable` (a created Qwen home whose shared runtime directory cannot be made, 3.2), and the gate reasons of 4.4: `ceiling_reached`, `ceiling_unknown`, `share_reached`, `share_unknown`, with `limit_percent` and, when known, `percent`, `window` and `resets_at`. |
| `home_not_a_directory` | no | `path`. |
| `home_taken` | no | A live account of another client has this home (2.3). `account_id`. |
| `client_not_installed` | no | `client`. |
| `single_account_client` | no | A second Antigravity account. `account_id` of the existing one. |
| `move_in_progress` | yes | `move_id`. |
| `no_move_target` | yes | The owner's target fails the admission rule (5.3). `skipped`: the one `AccountMoveSkip`. |
| `metered_target` | no | The target is metered or its overage is unknown (5.1, 5.3). `account_id`, `missing`: a list of `enforced_cap` (always before S4; after S4 when the project has no cap for the account) and `confirm_spend`. |
| `move_not_supported` | no | `reason`: `single_account`, `continuation_pending` (5.2, Claude Code only), `no_session_id`, `no_resume`, `history_conflict` (Claude Code only), `plain_home` (5.5: a Qwen or Codex home without the respective shared store, as source or as target. An adopted Claude Code source is allowed), `codex_trust_pending` (5.3, the target's Codex config lacks approval for an enabled ADE SessionStart hook), and for the limit prompt (5.2) `not_idle`, `not_at_limit`. |
| `projection_needs_confirm` | no | `projection: ade` on an adopted home without `confirm_sole_writer` (2.5). `account_id` or `path`. |

New `invalid_argument` reasons: `account_variable` (3.2), `owner_setup` (1.8), `home_fixed` (2.4), `auto_move_unavailable` (3.4), `not_a_candidate` (2.2), `same_account` (5.3, the target is the source).

- `subscription_required`: `account.update` sets a ceiling on a non-subscription account (`/args/limit_ceiling_percent`, 3.4).
- `duplicate_account`: `account.project.set` lists the same account more than once (`/args/allowed/{index}/account_id`, 3.4).
- `conflict` with `details.state`: `client_installed` (`account.install` for a client detection already finds: `program`) `install_running` (`install_id`) and `install_elevated` (the core runs as root), 2.7; and `unsupported` (`details.what: "account.install"`) where the offer is not made.
- `client_mismatch`: `account.project.set` supplies a client that differs from the account's client (`/args/allowed/{index}/client`, 3.4).

## 7. Store additions

S10-a introduces these tables in schema version 3. S2 adds the role foreign key in version 4. S10-f adds nullable `accounts.limit_ceiling_percent` and `project_account_settings.limit_share_percent` in version 6. Existing rows keep their settings and start with no subscription ceiling and a project share of all limits.

```sql
CREATE TABLE accounts (
  id TEXT PRIMARY KEY,
  client TEXT NOT NULL CHECK (client IN ('claude_code','codex','qwen_code','antigravity')),
  label TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('subscription','api_key','prepaid')),
  limit_ceiling_percent INTEGER CHECK (limit_ceiling_percent IS NULL OR (limit_ceiling_percent BETWEEN 0 AND 100 AND kind = 'subscription')),
  overage TEXT NOT NULL DEFAULT 'unknown' CHECK (overage IN ('none','possible','unknown')),
  home_path TEXT NOT NULL,              -- display path
  home_canonical TEXT NOT NULL,
  home_file_id TEXT NOT NULL,           -- Paths::file_id, text form
  home_location TEXT NOT NULL CHECK (home_location IN ('client_default','ade','elsewhere')),
  home_origin TEXT NOT NULL CHECK (home_origin IN ('adopted','created')),
  is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0,1)),
  projection TEXT NOT NULL CHECK (projection IN ('ade','external','none')),
  sole_writer_confirmed_at INTEGER,     -- when the owner confirmed no other writer of the targets handed over (2.5); NULL for created homes
  sign_in TEXT NOT NULL,                -- JSON AccountSignIn; holds no secret
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  removed_at INTEGER                    -- soft delete; the folder is never touched
) STRICT;
CREATE UNIQUE INDEX accounts_live_home ON accounts(client, home_canonical) WHERE removed_at IS NULL;
CREATE UNIQUE INDEX accounts_one_default ON accounts(client) WHERE is_default = 1 AND removed_at IS NULL;
CREATE TABLE account_readings (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id),
  reading TEXT NOT NULL,                -- Latest reading or an empty reading with a failure code
  read_at INTEGER NOT NULL
) STRICT;
CREATE TABLE project_account_settings (
  project_id TEXT PRIMARY KEY REFERENCES projects(id),
  auto_move INTEGER NOT NULL DEFAULT 0 CHECK (auto_move IN (0,1)),  -- stays 0 until S4 (3.4)
  limit_share_percent INTEGER CHECK (limit_share_percent BETWEEN 0 AND 100)
) STRICT;
CREATE TABLE project_accounts (
  project_id TEXT NOT NULL REFERENCES projects(id),
  account_id TEXT NOT NULL REFERENCES accounts(id),
  position INTEGER NOT NULL,
  spend_cap TEXT,                       -- JSON AccountSpendCap or NULL
  PRIMARY KEY (project_id, account_id)
) STRICT;
CREATE TABLE terminal_accounts (        -- a tab's bindings (3.3) for its current generation
  terminal_id TEXT NOT NULL REFERENCES terminals(id) ON DELETE CASCADE,
  client TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  resolved_by TEXT NOT NULL CHECK (resolved_by IN ('explicit','role','project','client_default')),
  PRIMARY KEY (terminal_id, client)
) STRICT;
CREATE TABLE role_accounts (            -- S2 adds the foreign key to its roles table
  role_id TEXT NOT NULL,
  client TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  PRIMARY KEY (role_id, client)
) STRICT;
CREATE TABLE account_moves (
  move_id TEXT PRIMARY KEY,
  op_id TEXT REFERENCES operations(op_id) ON DELETE SET NULL,
  terminal_id TEXT NOT NULL REFERENCES terminals(id) ON DELETE CASCADE,
  role_key TEXT NOT NULL,               -- role id, or the terminal id for a tab without a role
  generation INTEGER NOT NULL,          -- the tab's generation at admission
  client TEXT NOT NULL,
  from_account_id TEXT NOT NULL REFERENCES accounts(id),
  to_account_id TEXT NOT NULL REFERENCES accounts(id),
  trigger TEXT NOT NULL CHECK (trigger IN ('manual','limit_prompt','relaunch')),
  evidence TEXT,                        -- JSON AccountMoveEvidence
  vendor_session_id TEXT NOT NULL,
  state TEXT NOT NULL,
  outcome TEXT CHECK (outcome IN ('moved','rolled_back','old_lost')),
  lost TEXT NOT NULL DEFAULT '[]',      -- JSON list: pending_continuation, prompt_input (5.4)
  carried TEXT,                         -- JSON: path, byte length and SHA-256 of each file copied (5.5), checked in verifying
  failure TEXT,                         -- JSON Error
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  finished_at INTEGER
) STRICT;
CREATE UNIQUE INDEX account_moves_one_per_role ON account_moves(role_key) WHERE finished_at IS NULL;
CREATE TABLE account_departures (       -- never back before the window resets (5.3)
  role_key TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  until INTEGER,                        -- NULL: until a later reading shows room
  PRIMARY KEY (role_key, account_id)
) STRICT;
CREATE TABLE account_move_blocks (      -- an automatic move with no target (5.3); no target account
  block_id TEXT PRIMARY KEY,
  terminal_id TEXT NOT NULL REFERENCES terminals(id) ON DELETE CASCADE,
  role_key TEXT NOT NULL,
  client TEXT NOT NULL,
  from_account_id TEXT NOT NULL REFERENCES accounts(id),
  evidence TEXT NOT NULL,               -- JSON AccountMoveEvidence
  skipped TEXT NOT NULL,                -- JSON list of AccountMoveSkip
  created_at INTEGER NOT NULL,
  cleared_at INTEGER                    -- the session ended or a later move of the role succeeded
) STRICT;
PRAGMA user_version = 3;
```

The partial unique indexes enforce "one live account per home" (1.3), "at most one default per client" (1.6) and "one move per role" (5.1) in the store itself. Retention follows the terminal (core-ipc 6.6). Moves are deleted 90 days after they finish, and blocked-move rows 90 days after `cleared_at`; a row still running or uncleared is kept. When core-ipc 6.6 deletes a closed terminal 90 days after closing, its move and blocked-move rows go with it (`ON DELETE CASCADE`), so the terminal purge never waits on them. A blocked-move row is also cleared, with `cleared_at` set, when its terminal closes. Migration from schema 2 follows core-ipc 6.4 (backup, one transaction). New `config.toml` keys: `limit_room_percent` (90), `limit_fresh_ms` (300,000), `reading_min_interval_ms` (60,000), `move_turn_wait_ms` (600,000), `move_confirm_ms` (120,000), `vendor_command_timeout_ms` (15,000).

ADE-63 adds `claude_usage_probe_blocks` in schema version 5 under the same migration rules. Each row holds an account ID referencing `accounts` and a CLI version. The pair is the primary key. Rows persist until explicitly cleared or the account row is deleted.

Schema version 30 (ADE-349) keeps a registration whose home now holds another profile:

```sql
ALTER TABLE accounts
  ADD COLUMN profile_retired INTEGER NOT NULL DEFAULT 0 CHECK (profile_retired IN (0,1));

DROP INDEX accounts_live_home;
CREATE UNIQUE INDEX accounts_live_home ON accounts(client, home_canonical)
  WHERE removed_at IS NULL AND profile_retired = 0;
```

"One live account per home" now counts accounts that are neither removed nor retired. A retired row keeps its ID, settings and every reference to it. Retiring it and adding the new account on the same home is one transaction, so a refused insert leaves the old account as it was. Every existing account starts as not retired. A store that already holds two live accounts of the same client on one home, which the index of version 3 prevents, fails this step under core-ipc 6.4: the store stays at version 29 with all its rows, `store.last_backup` names the copy made before the step, and the core merges or removes neither account.

S10-l (ADE-90) adds no table and no config key: an install record lives in the core's memory (2.7), and its bounds are constants of 2.7.


## 8. The S10 task list after this contract

Kind is the card kind (critical, implementation, routine, research, design). Size is an estimate: S up to about 300 changed lines, M about 300 to 800, L about 800 to 1,500; a research card's size is its effort. The order lets the owner see their accounts and start Claude in a project after the first three cards and ADE-15's Claude adapter; everything after that adds clients, limits and moves.

| # | Card | Kind, size | Needs | Delivers |
| --- | --- | --- | --- | --- |
| S10-a | Core accounts registry: store schema 3 (section 7), detection (2.1, 2.2), `account.detect`, `list`, `register`, `create`, `update`, `set_default`, `remove`, `resolve`, with the overage and handover rules of 1.4 and 2.5; the `accounts` feature, topic and events, `account.move.blocked` included; `accounts.schema.json` request and response wrappers with valid and invalid examples, Rust wire types, and the conformance test's counts (names `conformance.rs` and `wire/requests.rs`) | implementation, L | this contract | accounts in the core, visible through the protocol |
| S10-b | Claude accounts: the launch environment of 3.2 and 1.7 in `terminal.create`, shell-tab bindings (3.3, `Terminal.accounts`, the respawn field), `account.check_sign_in` with `claude auth status`, `account.sign_in` tab with `claude auth login` only (never `--console`, 1.8), `owner_setup` for API-key and Console accounts | implementation, M | S10-a | a Claude account the owner can sign in and launch |
| S10-c | Accounts screen in the UI: per client with default, sign-in state, found homes to register, create, make default, remove; the plain-word texts of 1.4 (overage `none`), 1.8 (Claude Console risk) and 2.5 (other writer, `confirm_sole_writer`); vendor setup steps for API-key accounts and for a first Antigravity home; the account shown on the project page's start and on each tab; demo data first, then the core | implementation, M | S10-a (demo data can start in parallel) | **the owner sees the accounts; with ADE-15's Claude adapter, starts Claude in a project on the shown account** |
| S10-d | Codex accounts, no moves: `CODEX_HOME` homes, the app-server probe with its bounded writable stdin (1.5) for `account/read` and `account/rateLimits/read`, `codex login` tab | implementation, M | S10-b | second client |
| S10-e | Limit readers and the room verdict (4.1-4.3): Claude status line from the adapter, the reading store, `account.read_limits`, events; S4's «Лимиты» reads from it | implementation, M | S10-a, ADE-15 status-line hook | readings per account |
| S10-f | Project accounts and role bindings: `account.project.get` and `set`, the full order of 3.1, and the project settings UI (allowed list, order, caps stored for S4, `auto_move` shown off and refused until S4). Store and show subscription ceilings and project shares until the accounting card enforces them. | implementation, M | S10-a; S2 roles for rule 2 | project-preferred accounts |
| S10-g | Claude move by hand: only from a session idle at the limit prompt (5.2), the one admission rule of 5.3 with non-metered targets only (metered targets off until S4, 5.1), departures for any move with evidence, the 5.4 states without `terminal.close`, the transcript carry with its path, length and SHA-256 check against the `transcript_path` of the resumed generation's `SessionStart` hook (5.4, 5.5), rollback that reports `lost`, `account.move` and `move.get`, the tab action; tests for rollback and a crash in each state | implementation, L | S10-b, S10-e, ADE-15 resume, identity and limit-prompt states | moving a Claude session by hand |
| S10-h | After S4: automatic moves on a verified limit prompt (5.2 per client, targets from the allowed list only, non-metered only, `account.move.blocked`, the per-project switch), and moves by hand onto metered targets with the enforced cap and `confirm_spend` (5.1) | implementation, M | **S4 spend-cap enforcement**, S10-f, S10-g | moving by itself; off until S4 |
| S10-i | Research: history sharing and lookup per client (5.5): Claude shared transcript store and `--resume <path>`; Codex rollout lookup with a source-checked rule (database row against carried file, including the thread-revert path of the 5.5 table) and a shared `CODEX_SQLITE_HOME`; Qwen shared `QWEN_RUNTIME_DIR`; experiments with real clients on the test machine, never the workstation | research, S | S10-g | the rules Codex and Qwen moves need; which clients can drop the carry |
| S10-j | Qwen accounts, no moves: `QWEN_HOME` homes, the shared runtime directory, presence sign-in (1.5), `/auth` tab, the 402 quota reading | implementation, S-M | S10-b, ADE-15 Qwen adapter | third client |
| S10-k | Antigravity account: register the single plain home only (`home_fixed` for create), qualify `agy usage` exit codes and JSON on the test machine before mapping failures (1.5), the reading, `overage` evidence from `useG1Credits`; no API key held (1.7) | implementation, S | S10-b, ADE-15 Antigravity adapter | fourth client |
| S10-l | Install a missing client (`docs/product.md` item 14): offer and run each vendor's own installer, per user, with the vendor's checks only (decision 45), then detection again; flow, wire and texts in 2.7 (ADE-90) | implementation, M | S10-a | the install flow on a machine with no agent |
| S10-m | Research: vendor distribution and credential stores per OS: install channels, keyring behaviour with several homes on Linux, Windows and macOS for each client, and whether Antigravity can keep two sign-ins apart | research, S | none | inputs for S10-l, S10-k and S9 |
| S10-n | Keep, add the layer or hand over for a home with another generator (2.5, `homes.md` 1.5): the home left `external`, ADE's layer offered with S11-i, or targets handed over after the owner's confirmation, with the Rulesync source read in place and never imported | implementation, S | S10-c, S11 contract | no home written twice |
| S10-o | Codex and Qwen moves by hand: the shared Codex store at `account.create` and in every launch (2.4, 3.2); Qwen moves with no carry (5.2 to 5.5), the Qwen idle rule, the `qwen_quota_exhausted` signal of the subscription's 402, the departure that a successful subscription turn ends, the subscription auth type pinned on every Qwen subscription launch, `plain_home` from one function. ADE-137 enables Codex moves after the adapter binds sessions | implementation, M | S10-i, S10-d, S10-j, S10-g | moving Qwen sessions; Codex homes ready for the day Codex moves open |

Automatic moves (S10-h) wait for S4's spend-cap enforcement, because a move onto a metered account must not spend past a plan without a cap ADE can enforce (5.1). Count: this critical card, thirteen implementation cards, two research cards.

## 9. Open items and departures

| # | Item | Status |
| --- | --- | --- |
| A1 | Spend past a plan without an enforceable cap. | Settled by the lead: moves onto metered or unknown-overage accounts are off, by hand and automatic, until S4 enforces a project cap; after that a move by hand needs both the cap and the per-move confirmation, and automatic moves stay on non-metered targets. Non-metered needs `subscription`, the owner's `overage: none` and the client's subscription sign-in at move time (1.4, 5.1, 5.3). |
| A2 | A move carries one session file (5.5), while each Codex history is meant to exist once and not as a copy per home. | Settled by the lead (ADE-87, ADE-95): option O2. Claude Code keeps its one-file carry; ADE-created Codex homes share one store and ADE-created Qwen homes share one runtime directory, so those moves carry nothing (5.5); plain homes are refused. |
| A3 | Claude Team and Enterprise accounts get no `rate_limits` in the status line. | ADE-63 qualified the Linux 2.1.341 idle `/usage` reader (4.1). The version minimums and platform requirements for idle accounts are in 4.1. |
| A4 | Antigravity stays at one account per OS user (1.2), registered on the plain home only (2.4). | Revisit when Google documents a home or keyring separation (S10-m). |
| A5 | `limit_room_percent` 90 and `limit_fresh_ms` 5 minutes are starting values, not measurements. | Config keys; S10-g and S10-h tune them with real sessions. |
| A6 | platform 6.2 plans ADE-held API keys for some accounts (`${VAR}` references filled at launch). | Settled by the lead: ADE holds no API key for any client; that platform 6.2 case is unused by S10 (1.7). platform.md is not changed in this card. |
| A7 | Two rules stated on purpose: moves never fall through the launch order (3.1); the default home launches with the variable removed rather than exported (3.2), since setting `CLAUDE_CONFIG_DIR` to `~/.claude` is a different account for Claude Code. | The lead confirms. |
| A8 | The Codex probe needs a writable stdin (1.5). | Uses `PipedStdio { stdin: true }`, which platform 1.5 already offers (platform.md line 519); the exception is to this contract's own probe rule, so platform.md needs no amendment. |
| A9 | A project share needs the project's part of a reading that also counts use outside ADE (4.4). | Settled by the lead: the stateless formula of 4.4. Use ADE did not see is charged to ADE's projects pro rata, so a share may stop a project early, never late. The token weights hold only within one account. Comparisons are exact, and the display rounds down. |
| A10 | The vendors' scripts are served unversioned and none publishes a hash of the script (ADE-88 section 10), so the logged SHA-256 of 2.7 proves nothing by itself. | Accepted under decision 45: the run is the vendor's own, its exit code is the verdict, and the log lets the owner tell which script ran. CI runs each real script in file form once per OS on a throwaway branch (E1 of ADE-88) and records what it wrote; the gate downloads nothing from a vendor. |
| A11 | Antigravity's docs say `--skip-path` and `--skip-aliases` can be appended to its installer, its script rejects them (ADE-88 E2). | S10-l does not offer "do not edit my profile" for `agy`; 2.7 says the profile is edited. Revisit when E2 shows otherwise. |
| A12 | Codex's installer puts its runtime under `CODEX_HOME`. | The run has `CODEX_HOME` removed (2.7), so the runtime lands in the default `~/.codex`, which can be an account home. The plan says so; ADE does not move it. |
| A13 | The install is offered on Linux only (ADE-90 review B2): macOS and Windows have no shell and no piped spawn in the platform layer yet, although the E1 runs show every vendor script working there in file form. | The offer is absent there and the row keeps «Как установить»; the recipes for both stay in 2.7 with the E1 facts, and enabling them needs `Shells` and `ProcessSupervisor::spawn_piped` in `crates/ade-platform/src/macos` and `windows`, plus a Windows elevation check (the core's elevation is read from `UserId::Uid(0)`, which Windows has no counterpart for). |

## 10. Sources read on 2026-12-09

Read from the vendors' current pages (Markdown versions where the site offers them) and from source at the release tagged that day or the day before.

- Claude Code (pages current on 2026-12-09; installed CLI 2.1.340): [env-vars](https://code.claude.com/docs/en/env-vars), [authentication](https://code.claude.com/docs/en/authentication) (multiple accounts, credential management, `auth status --text`, precedence), [claude-directory](https://code.claude.com/docs/en/claude-directory) (`.claude.json` placement), [settings](https://code.claude.com/docs/en/settings) (Windows path, lists merge), [cli-reference](https://code.claude.com/docs/en/cli-reference) (`auth login`, `auth status` JSON, `--settings`, `--resume`), [statusline](https://code.claude.com/docs/en/statusline) (`rate_limits`), [costs](https://code.claude.com/docs/en/costs) (`/usage`, usage credits), [commands](https://code.claude.com/docs/en/commands), [interactive-mode](https://code.claude.com/docs/en/interactive-mode) (usage-limit wait and wrap-up), [hooks](https://code.claude.com/docs/en/hooks) (`StopFailure`, quota notifications), [sessions](https://code.claude.com/docs/en/sessions) (transcript location, resume lookup), [Agent SDK sessions](https://code.claude.com/docs/en/agent-sdk/sessions) (moving a session file), [Agent SDK TypeScript](https://code.claude.com/docs/en/agent-sdk/typescript) (`SDKRateLimitEvent`, `/usage` as a prompt).
- Codex (docs at learn.chatgpt.com, source at `rust-v0.175.0`, published 2026-12-09 01:53 UTC; installed CLI 0.175.0, whose `--help` marks `app-server` experimental): [environment variables](https://learn.chatgpt.com/docs/config-file/environment-variables), [authentication](https://learn.chatgpt.com/docs/auth), [advanced configuration](https://learn.chatgpt.com/docs/config-file/config-advanced) (state locations), [app-server](https://learn.chatgpt.com/docs/app-server) (`account/read`, `account/rateLimits/read`, `usageLimitExceeded`), [developer commands](https://learn.chatgpt.com/docs/developer-commands) (`codex resume`); source [login/src/auth/storage.rs](https://github.com/openai/codex/blob/rust-v0.175.0/codex-rs/login/src/auth/storage.rs), [rollout/src/lib.rs](https://github.com/openai/codex/blob/rust-v0.175.0/codex-rs/rollout/src/lib.rs), [rollout/src/list.rs](https://github.com/openai/codex/blob/rust-v0.175.0/codex-rs/rollout/src/list.rs), [protocol/src/error.rs](https://github.com/openai/codex/blob/rust-v0.175.0/codex-rs/protocol/src/error.rs).
- Qwen Code (tag `v0.29.7`, published 2026-12-08 16:49 UTC; installed CLI 0.29.7): [settings.md](https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/configuration/settings.md) (`QWEN_HOME`, `QWEN_RUNTIME_DIR`, `general.chatRecording`), [auth.md](https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/configuration/auth.md), [commands.md](https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/features/commands.md), [config/storage.ts](https://github.com/QwenLM/qwen-code/blob/v0.29.7/packages/core/src/config/storage.ts), [qwen/subscription-errors.ts](https://github.com/QwenLM/qwen-code/blob/v0.29.7/packages/core/src/qwen/subscription-errors.ts), [utils/subscription-quota.ts](https://github.com/QwenLM/qwen-code/blob/v0.29.7/packages/core/src/utils/subscription-quota.ts).
- Antigravity CLI (pages current on 2026-12-09, Markdown versions; installed CLI 1.5.27): [CLI settings and tips](https://antigravity.google/docs/cli/using), [CLI reference](https://antigravity.google/docs/cli/reference), [/usage](https://antigravity.google/docs/cli/commands/usage), [CLI AI credits](https://antigravity.google/docs/cli/credits), [conversations](https://antigravity.google/docs/cli/conversations), [headless](https://antigravity.google/docs/cli/headless), [troubleshooting](https://antigravity.google/docs/cli/troubleshooting), [install and authenticate](https://antigravity.google/docs/install), [Google Workspace accounts](https://antigravity.google/docs/workspace).
- Rulesync (tag `v45.0.0`, published 2026-12-09 01:39 UTC): [global mode](https://github.com/dyoshikawa/rulesync/blob/v45.0.0/docs/guide/global-mode.md), [CLI commands](https://github.com/dyoshikawa/rulesync/blob/v45.0.0/docs/reference/cli-commands.md) (tool home overrides).
- Read later the same day:
  - Claude Code: [authentication](https://code.claude.com/docs/en/authentication), the sections "Sign in without an API key", "Authentication precedence" (`apiKeyHelper`, `ANTHROPIC_PROFILE`, profiles and federation) and credential management.
  - Claude Code: [interactive mode](https://code.claude.com/docs/en/interactive-mode), the sections "Wait for a usage limit to reset", "Cancel the wait" and "Turn automatic continue off".
  - Claude Code: [cli-reference](https://code.claude.com/docs/en/cli-reference), the `auth login` flags.
  - Codex: [app-server](https://learn.chatgpt.com/docs/app-server), "Initialization", the stdio transport and `account/rateLimits/read` credits; [pricing](https://learn.chatgpt.com/docs/pricing), credits.
  - OpenAI Help Center: [using credits for flexible usage in ChatGPT personal plans](https://help.openai.com/en/articles/12642688-using-credits-for-flexible-usage-in-chatgpt-personal-plans), marked "Updated: yesterday" when read.
  - Rulesync `v45.0.0`: [global mode](https://github.com/dyoshikawa/rulesync/blob/v45.0.0/docs/guide/global-mode.md), "Keeping hand-written content in root rule files"; [CLI commands](https://github.com/dyoshikawa/rulesync/blob/v45.0.0/docs/reference/cli-commands.md), `--output-roots` and "Tool home overrides win over the output root in global scope".
  - ADE: `docs/contracts/platform.md` 1.5 (`spawn_piped`, `PipedStdio` at lines 518-519, `ProcessTree::stop`) and `docs/contracts/core-ipc.md` 4.5.9 to 4.5.11.
- Read 2026-12-11 for 2.7 (research task ADE-88, whose report keeps a copy of each file): the install scripts of Claude Code (`https://claude.ai/install.sh`, `install.ps1`), Codex (`rust-v0.177.0`, `scripts/install/install.sh` and `install.ps1`), Qwen Code (the `install-qwen-standalone` `.sh`, `.ps1` and `.bat` of the vendor's bucket) and Antigravity (`https://antigravity.google/cli/install.sh`, `install.ps1`); [Claude Code setup](https://code.claude.com/docs/en/setup), [Codex Windows deployment](https://learn.chatgpt.com/docs/enterprise/windows-deployment), [Antigravity install and authenticate](https://antigravity.google/docs/install).
- ADE's own: `docs/contracts/core-ipc.md`, `docs/contracts/platform.md` (4.2, 5.3, 6.2).
