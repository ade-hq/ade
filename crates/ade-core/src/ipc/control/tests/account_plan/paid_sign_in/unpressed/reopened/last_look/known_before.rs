//! A key that is known before the last look ends a recovery too. The tab and the notice name it as they do
//! after that look, and only where the client has named one (docs/contracts/accounts.md 4.4).

use super::*;

const BY_A_KEY: [&str; 2] = [
    "Not recovered: the program reported an API key. A start may be billed to this key.",
    "Не восстановлен: программа сообщила о ключе API. Запуск может оплачиваться по этому ключу.",
];
const BY_NOBODY: [&str; 2] = [
    "Not recovered: subscription billing could not be verified. Resume it when ready.",
    "Не восстановлен: не удалось подтвердить оплату по подписке. Возобновите его, когда нужно.",
];

impl Case {
    /// An agent whose recovery is to follow the restart of the computer.
    async fn to_come_back(client: AccountClient, moves: bool) -> (Self, Working) {
        let mut case = Self::configured(client, "recovery_retry_ms = 10\n").await;
        let role = case.working().await;
        reboot_policy(&mut case.owner, &role.started).await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], moves);
        (case, role)
    }

    /// The computer restarts, and the recovery ends since no plan pays. The tab as the windows get it
    /// then, after the notice in both languages.
    async fn is_not_brought_back(&mut self, role: Working) -> (Value, [String; 2]) {
        let Working { started, peer, .. } = role;
        drop(peer);
        self.core.restart();
        let mut owner = self.core.owner().await;
        let last = wait_recovery(&mut owner, &self.project, &started, "failed").await;
        assert_eq!(last["reason"], "billing_route", "{last}");
        let told = told_of_the_end(&self.core).await;
        self.nobody_launched();
        let tab = self.tab(&started["terminal"]).await;
        println!("{tab}");
        assert_eq!(tab["generation"], 1, "nothing was started: {tab}");
        (tab, told)
    }
}

/// Event: a person has signed the account in with a key outside adehq, and the computer restarts. The
/// client names the key to the recovery's own question.
async fn a_key_named_to_the_recovery(client: AccountClient) {
    let (mut case, role) = Case::to_come_back(client, false).await;
    case.since_the_reading(&case.own, Now::Key);
    if client == AccountClient::ClaudeCode {
        // No plan stands behind a key, so its limits name none and it is asked who is signed in.
        *case.answer.lock().unwrap() = Some("unread api_key");
    }
    let (tab, told) = case.is_not_brought_back(role).await;
    let agent = &tab["agent"];
    assert_eq!(agent["last_error"], "payer_key", "the tab names the key");
    assert_eq!(agent["key_account_id"], case.own.id, "{tab}");
    let ago = now() - parse_time(agent["key_named_at"].as_str().expect("its time"));
    assert!((0..MINUTE).contains(&ago), "named {ago} ms ago");
    assert_eq!(told, BY_A_KEY, "the notice names the key");
    // What is stored still says the plan, so only that answer has named it.
    let stored = ("subscription", "none", Some(methods(client).0));
    assert_said(&case.core, &case.own, stored);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_named_to_the_recovery_is_told_as_its_reason_claude() {
    a_key_named_to_the_recovery(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_named_to_the_recovery_is_told_as_its_reason_codex() {
    a_key_named_to_the_recovery(AccountClient::Codex).await;
}

/// Event: the same, and the key was stored before the restart. Nobody is asked, with the automatic moves
/// or without them, and the time is that of the stored check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_stored_before_the_recovery_is_told_as_its_reason() {
    let client = AccountClient::ClaudeCode;
    for moves in [false, true] {
        let (mut case, role) = Case::to_come_back(client, moves).await;
        let row = ("subscription", "none", Some(methods(client).1[0]));
        case.without_numbers(row, None).await;
        let checked = "SELECT json_extract(sign_in, '$.checked_at') FROM accounts WHERE id = ?1";
        let checked: String = (case.core.db())
            .query_row(checked, [&case.own.id], |row| row.get(0))
            .unwrap();
        let (tab, told) = case.is_not_brought_back(role).await;
        let agent = &tab["agent"];
        assert_eq!(agent["last_error"], "payer_key", "the tab names the key");
        assert_eq!(agent["key_account_id"], case.own.id, "{tab}");
        let named = agent["key_named_at"].as_str().expect("its time");
        assert_eq!(parse_time(named), parse_time(&checked), "moves {moves}");
        assert_eq!(told, BY_A_KEY, "the notice names the key");
    }
}

/// Event: the same end, and no client has named a key: the person registered the account with one, or the
/// settings of the project name another payer. The general reason stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_without_a_key_from_the_client_keeps_the_general_reason() {
    let client = AccountClient::ClaudeCode;
    for registered in [true, false] {
        let (mut case, role) = Case::to_come_back(client, false).await;
        if registered {
            let row = ("api_key", "none", Some(methods(client).0));
            case.without_numbers(row, None).await;
        } else {
            case.since_the_reading(&case.own, Now::ProjectKey);
        }
        let (tab, told) = case.is_not_brought_back(role).await;
        let agent = &tab["agent"];
        assert_ne!(agent["last_error"], "payer_key", "the tab names no key");
        assert_eq!(agent["key_named_at"], Value::Null, "{tab}");
        assert_eq!(told, BY_NOBODY, "the notice names no key");
    }
}
