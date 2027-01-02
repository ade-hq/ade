use super::*;
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, net::TcpListener, sync::Notify};

mod language;

#[test]
fn waiting_and_limit_notify_each_channel_once_per_episode() {
    let channels = Channels {
        desktop: true,
        telegram: true,
    };
    let mut episode = Episode::default();
    let mut delivered = Vec::new();
    for signal in [
        Signal::Ready,
        Signal::Approval,
        Signal::Quiet,
        Signal::Limit,
        Signal::Limit,
        Signal::Ready,
        Signal::Active,
        Signal::Approval,
        Signal::Quiet,
    ] {
        if let Some(reason) = episode.record(signal) {
            channels.deliver(reason, |channel, reason| delivered.push((channel, reason)));
        }
    }
    assert_eq!(
        delivered,
        [
            (Channel::Desktop, Reason::Input),
            (Channel::Telegram, Reason::Input),
            (Channel::Desktop, Reason::Limit),
            (Channel::Telegram, Reason::Limit),
            (Channel::Desktop, Reason::Approval),
            (Channel::Telegram, Reason::Approval),
        ],
    );
}

#[test]
fn what_the_owner_is_asked_is_announced_in_the_interface_language() {
    use waiting::Language;
    for (chosen, system, language) in [
        (Some("ru"), Some("en-US"), Language::Russian),
        (Some("en"), Some("ru-RU"), Language::English),
        (None, Some("ru-RU"), Language::Russian),
        (None, Some("ru"), Language::Russian),
        (None, Some("de-DE"), Language::English),
        (None, None, Language::English),
    ] {
        assert_eq!(
            Language::of(chosen, system),
            language,
            "{chosen:?} {system:?}"
        );
    }
    assert_eq!(
        Asks::Question.words(Language::Russian),
        ("Задаёт вам вопрос", "Открыть вопрос")
    );
    assert_eq!(
        Asks::Proposal.words(Language::Russian),
        ("Ждёт вашего решения по предложению", "Открыть предложение")
    );
    assert_eq!(
        Asks::Permission.words(Language::Russian),
        ("Нужно ваше разрешение", "Открыть запрос")
    );
    assert_eq!(
        Asks::Proposal.words(Language::English),
        ("Waits for your decision on a proposal", "Open the proposal")
    );
}

#[test]
fn each_wait_and_a_finished_turn_have_words_in_both_languages() {
    use crate::wire::terminals::WaitReason;
    use waiting::Language::{English, Russian};
    for (reason, english, russian) in [
        (
            WaitReason::Permission,
            "Needs your permission",
            "Нужно ваше разрешение",
        ),
        (
            WaitReason::Question,
            "Asks you a question",
            "Задаёт вам вопрос",
        ),
        (
            WaitReason::HooksQuestion,
            "Codex asks about adehq's hooks",
            "Codex спрашивает о хуках adehq",
        ),
        (
            WaitReason::Limit,
            "Usage limit reached: the agent waits for you",
            "Лимит исчерпан, агент ждёт вас",
        ),
        (
            WaitReason::MoveBlocked,
            "Usage limit reached: no account to move to",
            "Лимит исчерпан: нет аккаунта для переноса",
        ),
        (
            WaitReason::StartUnconfirmed,
            "Start not confirmed: look in the terminal",
            "Запуск не подтверждён: посмотрите в терминале",
        ),
        (
            WaitReason::ResumedIdle,
            "Session resumed, but the agent did not go on: write to it",
            "Сессия возобновлена, но агент не продолжил: напишите ему",
        ),
    ] {
        let asks = Asks::from(reason);
        assert_eq!(asks.words(English).0, english);
        assert_eq!(asks.words(Russian).0, russian);
    }
    assert_eq!(
        Asks::TurnEnded.words(English),
        ("Turn finished: look at the answer", "Open terminal")
    );
    assert_eq!(
        Asks::TurnEnded.words(Russian),
        ("Ход закончен: посмотрите ответ", "Открыть терминал")
    );
}

#[test]
fn a_reset_the_agent_did_not_use_has_words_of_its_own() {
    use crate::wire::terminals::WaitReason;
    use waiting::Language::{English, Russian};
    let asks = Asks::from(WaitReason::LimitReset);
    assert_eq!(
        asks.words(English),
        (
            "The limit has reset, but the agent did not go on: write to it",
            "Open in Overview"
        )
    );
    assert_eq!(
        asks.words(Russian),
        (
            "Лимит сброшен, но агент не продолжил: напишите ему",
            "Открыть в «Обзоре»"
        )
    );
}

/// The role may stand, so another message would not help: the words send the person to look.
#[test]
fn a_role_that_does_not_read_has_words_of_its_own() {
    use waiting::Language::{English, Russian};
    assert_eq!(
        Asks::Unread.words(English),
        (
            "Does not read messages about its tasks: see what holds it",
            "Open in Overview"
        )
    );
    assert_eq!(
        Asks::Unread.words(Russian),
        (
            "Не читает сообщения о задачах: посмотрите, что с этой ролью",
            "Открыть в «Обзоре»"
        )
    );
}

/// Event: an agent stops at night, and its person wants to know when to start it again.
#[test]
fn a_stop_of_the_core_names_the_time_that_is_known_and_invents_none() {
    use crate::{tasks::ended::AfterStop, wire::accounts::LimitGateKind};
    use waiting::Language::{English, Russian};
    // Five hours ahead of the record, so the day here is another one than there.
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-24T01:00:00+05:00").unwrap();
    let today = Some("2026-12-23T23:30:00Z");
    let later = Some("2026-12-27T23:30:00Z");
    let ceiling = || Stopped::Gate(LimitGateKind::Ceiling, 90, "Work");
    let removed = || Stopped::Removed(Some("Work"));
    for (why, (no_account, goes_on), until, english, russian) in [
        (
            ceiling(),
            (false, false),
            today,
            "It does not go on by itself: start it again after the reset at 04:30.",
            "Сам не продолжит: запустите его снова после сброса в 04:30.",
        ),
        (
            ceiling(),
            (false, false),
            later,
            "It does not go on by itself: start it again after the reset on Dec 28, 04:30.",
            "Сам не продолжит: запустите его снова после сброса 28 дек., 04:30.",
        ),
        (
            ceiling(),
            (false, false),
            None,
            "It does not go on by itself: start it again when there is room.",
            "Сам не продолжит: запустите его снова, когда появится место.",
        ),
        (
            ceiling(),
            (false, true),
            today,
            "adehq goes on by itself after 04:30.",
            "adehq продолжит сам после 04:30.",
        ),
        (
            ceiling(),
            (false, true),
            later,
            "adehq goes on by itself after Dec 28, 04:30.",
            "adehq продолжит сам после 28 дек., 04:30.",
        ),
        (
            ceiling(),
            (false, true),
            None,
            "adehq goes on by itself when there is room.",
            "adehq продолжит сам, когда появится место.",
        ),
        (
            Stopped::NoSuccessor,
            (true, true),
            today,
            "adehq will try again after 04:30.",
            "adehq попробует снова после 04:30.",
        ),
        (
            Stopped::NoSuccessor,
            (true, true),
            later,
            "adehq will try again after Dec 28, 04:30.",
            "adehq попробует снова после 28 дек., 04:30.",
        ),
        // The end of a hold is not a reset.
        (
            Stopped::NoSuccessor,
            (true, false),
            today,
            "It does not go on by itself: start it again when there is room.",
            "Сам не продолжит: запустите его снова, когда появится место.",
        ),
        (
            removed(),
            (false, false),
            None,
            "It does not go on by itself: start it on another account.",
            "Сам не продолжит: запустите его на другом аккаунте.",
        ),
        // It waits for an overloaded model on another account.
        (
            removed(),
            (true, true),
            today,
            "adehq will try again after 04:30.",
            "adehq попробует снова после 04:30.",
        ),
    ] {
        let after = AfterStop {
            no_account,
            goes_on,
            until: until.map(str::to_owned),
            unanswered: None,
        };
        for (language, next) in [(English, english), (Russian, russian)] {
            let text = why.text(&after, &now, language);
            assert_eq!(text.split_once(". ").unwrap().1, next, "{text}");
        }
    }
}

#[test]
fn a_quiet_episode_rearms_on_output_but_an_explicit_wait_does_not() {
    let mut episode = Episode::default();
    assert_eq!(episode.record(Signal::Quiet), Some(Reason::NoOutput));
    assert_eq!(episode.record(Signal::Quiet), None);
    assert_eq!(episode.record(Signal::Output), None);
    assert_eq!(episode.record(Signal::Ready), Some(Reason::Input));
    assert_eq!(episode.record(Signal::Output), None);
    assert_eq!(episode.record(Signal::Quiet), None);
    assert_eq!(episode.record(Signal::Limit), Some(Reason::Limit));
    assert_eq!(episode.record(Signal::Output), None);
    assert_eq!(episode.record(Signal::Limit), None);
}

#[tokio::test]
async fn bot_api_sends_plain_text_and_redacts_rejected_requests() {
    // Synthetic credential assembled here, with a fake API reachable only on
    // loopback. No Telegram API request or platform secret store is used.
    let token = format!("{}:{}", 501, "fixture-canary");
    let secret = SecretValue::new(token.as_bytes().to_vec()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let expected = token.clone();
    let server = tokio::spawn(async move {
        let (mut first, _) = listener.accept().await.unwrap();
        let (head, body) = read_request(&mut first).await;
        assert!(head.starts_with(&format!("POST /bot{expected}/sendMessage HTTP/1.1\r\n")));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({
                "chat_id": 42,
                "text": "Project · Codex\nWaiting for your input",
                "link_preview_options": {"is_disabled": true},
            }),
        );
        let reply = r#"{"ok":true,"result":{"message_id":1}}"#;
        first.write_all(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        ).as_bytes()).await.unwrap();
        drop(first);

        let (mut second, _) = listener.accept().await.unwrap();
        let (head, _) = read_request(&mut second).await;
        assert!(head.starts_with(&format!("POST /bot{expected}/sendMessage HTTP/1.1\r\n")));
        let reply = serde_json::json!({"ok": false, "description": expected}).to_string();
        second.write_all(format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        ).as_bytes()).await.unwrap();
    });

    let api = telegram::Api::at(origin).unwrap();
    let text = "Project · Codex\nWaiting for your input";
    assert_eq!(api.send(&secret, 42, text).await, Ok(()));
    let failure = api.send(&secret, 42, text).await.unwrap_err();
    assert_eq!(failure, telegram::Failure::Rejected);
    server.await.unwrap();

    let dir = tempfile::tempdir().unwrap();
    let mut diagnostic = format!("{failure:?} {secret:?} {secret}");
    let sink = Arc::new(TraceCapture::default());
    let mut fake = ade_platform::fake::FakeConfig::new(dir.path());
    fake.trace_sinks.push(sink.clone());
    let (platform, _) = ade_platform::fake::platform(fake).unwrap();
    report_telegram_failure(&platform.trace);
    diagnostic.push_str(&sink.lines.lock().unwrap().join("\n"));
    assert!(diagnostic.contains("notifications.telegram_failed"));
    assert!(!diagnostic.contains(&token));
    assert!(!diagnostic.contains("fixture-canary"));
}

#[tokio::test]
async fn pairing_confirms_the_chat_and_dispatch_redacts_a_failed_send() {
    let scratch = tempfile::tempdir().unwrap();
    let sink = Arc::new(TraceCapture::default());
    let mut fake = ade_platform::fake::FakeConfig::new(scratch.path());
    fake.trace_sinks.push(sink.clone());
    let (platform, _) = ade_platform::fake::platform(fake).unwrap();
    let canary = "dispatch-fixture-canary";
    let token = format!("{}:{canary}", 501);
    platform
        .secrets
        .set(
            &SecretKey {
                account: TOKEN_ACCOUNT.into(),
            },
            "Fake bot",
            &SecretValue::new(token.as_bytes().to_vec()).unwrap(),
            Interaction::NotAllowed,
        )
        .unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let root = platform.paths.canonicalize(scratch.path()).unwrap();
    let mut service = Service::new(
        platform,
        guard,
        root,
        crate::ipc::default_limits(),
        crate::pty::Manager::new(524_288, 1000, Duration::from_secs(3)),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    service.notifications.telegram_origin =
        Some(format!("http://{}", listener.local_addr().unwrap()));
    let service = Arc::new(service);
    language::save(&service, "en");
    let notices = &service.notifications;
    notices
        .configure(
            &service,
            Channels {
                desktop: false,
                telegram: true,
            },
        )
        .unwrap();
    notices.connect(&service).unwrap();

    let identity = json!({"id": 501, "username": "fixture_bot"});
    let (stream, _) = bot_request(&listener, &token, "getMe").await;
    bot_reply(stream, &identity).await;
    let (stream, _) = bot_request(&listener, &token, "getUpdates").await;
    let Pairing::Waiting { link } = notices.status().pairing else {
        panic!("the core should publish the Start link before polling");
    };
    let (_, code) = link.split_once("?start=").unwrap();
    let update = json!({
        "update_id": 1,
        "message": {
            "chat": { "id": 42, "type": "private", "first_name": "Fixture", "last_name": "Chat" },
            "text": format!("/start {code}")
        }
    });
    bot_reply(stream, &json!([update.clone(), update])).await;
    let (stream, confirmation) = bot_request(&listener, &token, "sendMessage").await;
    assert_eq!(confirmation["chat_id"], 42);
    assert_eq!(
        confirmation["text"],
        "adehq notifications are connected to this chat."
    );
    let status = Notifications::open(&service.platform.paths.dirs().state).status();
    assert!(status.telegram_connected);
    assert_eq!(status.telegram_chat_label.as_deref(), Some("Fixture Chat"));
    bot_reply(stream, &json!({"message_id": 1})).await;

    notices.dispatch(
        &service,
        Reason::Input,
        Message {
            project: "Fixture project".into(),
            agent: "Codex".into(),
            link: None,
        },
    );
    let (stream, _) = bot_request(&listener, &token, "getMe").await;
    bot_reply(stream, &identity).await;
    let (stream, send) = bot_request(&listener, &token, "sendMessage").await;
    assert_eq!(send["chat_id"], 42);
    assert_eq!(
        send["text"],
        "Fixture project · Codex\nWaiting for your input"
    );
    drop(stream); // A transport error includes the credential URL before redaction.

    tokio::time::timeout(Duration::from_secs(5), sink.failed.notified())
        .await
        .unwrap();
    let diagnostic = sink.lines.lock().unwrap().join("\n");
    assert!(diagnostic.contains("notifications.telegram_failed"));
    assert!(!diagnostic.contains(&token));
    assert!(!diagnostic.contains(canary));
}

async fn bot_request(
    listener: &TcpListener,
    token: &str,
    method: &str,
) -> (tokio::net::TcpStream, Value) {
    let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let (head, body) = read_request(&mut stream).await;
    assert!(
        head.starts_with(&format!("POST /bot{token}/{method} HTTP/1.1\r\n")),
        "expected {method}"
    );
    (stream, serde_json::from_slice(&body).unwrap())
}

async fn bot_reply(mut stream: tokio::net::TcpStream, result: &Value) {
    let reply = json!({"ok": true, "result": result}).to_string();
    stream.write_all(format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len(),
    ).as_bytes()).await.unwrap();
}

#[derive(Default)]
struct TraceCapture {
    lines: Mutex<Vec<String>>,
    failed: Notify,
}

impl ade_platform::TraceSink for TraceCapture {
    fn event(&self, event: &ade_platform::TraceEvent) {
        self.lines.lock().unwrap().push(event.to_json_line());
        if event.stage == ade_platform::Stage::Core("notifications.telegram_failed") {
            self.failed.notify_one();
        }
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> (String, Vec<u8>) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

    tokio::time::timeout(Duration::from_secs(3), async {
        let mut stream = BufReader::new(stream);
        let mut head = String::new();
        let mut length = None;
        loop {
            let mut line = String::new();
            assert!(stream.read_line(&mut line).await.unwrap() != 0);
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = Some(value.trim().parse().unwrap());
            }
            head.push_str(&line);
        }
        let mut body = vec![0; length.unwrap()];
        stream.read_exact(&mut body).await.unwrap();
        (head, body)
    })
    .await
    .unwrap()
}
