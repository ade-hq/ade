use std::{net::Ipv4Addr, sync::Arc};

use ade_platform::fake;
use serde_json::json;
use tokio::net::TcpListener;

use super::*;

struct Fixture {
    _home: tempfile::TempDir,
    _guard: ade_platform::InstanceGuard,
    store: Arc<Mutex<Store>>,
    binding: Binding,
    slot: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(fake::FakeConfig::new(home.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let binding = Binding {
            terminal_id: Uuid::now_v7(),
            generation: 1,
            account_id: Uuid::now_v7(),
        };
        let slot = Uuid::now_v7();
        store
            .connection()
            .execute(
                "INSERT INTO accounts
             (id, client, label, kind, home_path, home_canonical, home_file_id, home_location,
              home_origin, projection, sign_in, created_at, updated_at, key_binding)
             VALUES (?1, 'codex', 'Synthetic account', 'api_key', 'home', 'home', 'home', 'ade',
              'created', 'ade', '{}', 1, 1, json_object('slot', ?2))",
                rusqlite::params![binding.account_id.to_string(), slot.to_string()],
            )
            .unwrap();
        store
            .connection()
            .execute(
                "INSERT INTO account_spending
             (account_id, revision, enabled, key_slot, limit_minor, period,
              consent_actor, consent_at, consent_revision)
             VALUES (?1, 1, 1, ?2, 2000, 'month', 'owner', 1, 1)",
                rusqlite::params![binding.account_id.to_string(), slot.to_string()],
            )
            .unwrap();
        Self {
            _home: home,
            _guard: guard,
            store: Arc::new(Mutex::new(store)),
            binding,
            slot,
        }
    }

    fn model() -> Model<'static> {
        Model {
            provider: Provider::OpenAi,
            id: "stand-in-model",
            dated_id: None,
            input_window: 922_000,
            rates: UsageMicros {
                input: 10_000_000,
                cache_read: 1_000_000,
                cache_write: 20_000_000,
                output: 40_000_000,
            },
            short_write_rate: 10_000_000,
            long: None,
            regional_price: RegionalPrice::None,
        }
    }

    async fn forward(&self, upstream: &Upstream, body: Value) -> Result<Outcome, Failure> {
        let key = format!("synthetic-{}", Uuid::now_v7());
        let model = Self::model();
        let request = Request {
            binding: self.binding,
            key_slot: self.slot,
            project_id: None,
            task_id: None,
            model: &model,
            body,
            prior: None,
            after_compaction: false,
        };
        upstream
            .forward(&self.store, request, &key, &mut tokio::io::sink())
            .await
    }
}

async fn server() -> (TcpListener, Upstream) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let upstream = Upstream::loopback(listener.local_addr().unwrap()).unwrap();
    (listener, upstream)
}

async fn receive(listener: &TcpListener) -> (tokio::net::TcpStream, String, Value) {
    use tokio::io::AsyncReadExt as _;

    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        assert!(head.len() < 16 * 1024);
        head.push(socket.read_u8().await.unwrap());
    }
    let head = String::from_utf8(head).unwrap();
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap();
    let mut body = vec![0; length];
    socket.read_exact(&mut body).await.unwrap();
    let path = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_owned();
    (socket, path, serde_json::from_slice(&body).unwrap())
}

async fn answer(mut socket: tokio::net::TcpStream, mime: &str, encoding: &str, body: &str) {
    use tokio::io::AsyncWriteExt as _;

    socket.write_all(format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Encoding: {encoding}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len(),
    ).as_bytes()).await.unwrap();
    socket.write_all(body.as_bytes()).await.unwrap();
}

fn opaque_request() -> Value {
    json!({
        "model": "stand-in-model",
        "input": [
            {"type":"reasoning", "id":"rs_synthetic", "summary":[], "encrypted_content":"synthetic"},
            {"role":"user", "content":[{"type":"input_image", "image_url":"data:image/png;base64,AA==","detail":"auto"}]}
        ],
        "tools":[{"type":"function","name":"local","parameters":{"type":"object","properties":{}}}],
        "reasoning":{"context":"all_turns"},
        "stream":true,
        "max_output_tokens":128000
    })
}

fn final_response() -> Value {
    json!({
        "object":"response", "status":"completed", "model":"stand-in-model",
        "output":[], "usage":{"input_tokens":3000,"output_tokens":30000}
    })
}

fn accounting(store: &Mutex<Store>) -> (i64, i64, i64) {
    let database = store
        .try_lock()
        .expect("gateway holds the store lock during network I/O")
        .connection()
        .path()
        .unwrap()
        .to_owned();
    let committed =
        rusqlite::Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    committed
        .query_row(
            "SELECT (SELECT coalesce(sum(amount_minor),0) FROM spending_holds),
                (SELECT coalesce(sum(amount_minor),0) FROM spending_charges),
                (SELECT count(*) FROM spending_holds WHERE unresolved_at IS NOT NULL)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
}

#[tokio::test]
async fn exact_count_keeps_rendered_input_and_commits_the_full_hold_before_egress() {
    let fixture = Fixture::new();
    let (listener, upstream) = server().await;
    let body = opaque_request();
    let expected = body.clone();
    let store = Arc::clone(&fixture.store);
    let server = tokio::spawn(async move {
        let (socket, path, counted) = receive(&listener).await;
        assert_eq!(path, "/v1/responses/input_tokens");
        for field in ["model", "input", "tools", "reasoning"] {
            assert_eq!(counted[field], expected[field]);
        }
        assert!(counted.get("max_output_tokens").is_none());
        assert_eq!(accounting(&store), (0, 0, 0));
        answer(
            socket,
            "application/json",
            "identity",
            r#"{"object":"response.input_tokens","input_tokens":272000}"#,
        )
        .await;
        let (socket, path, forwarded) = receive(&listener).await;
        assert_eq!(path, "/v1/responses");
        for field in ["model", "input", "tools", "reasoning"] {
            assert_eq!(forwarded[field], counted[field]);
        }
        assert_eq!(forwarded["max_output_tokens"], 64_000);
        // 272,000 at $20/M and 64,000 at $40/M are exactly $8.00.
        assert_eq!(accounting(&store), (800, 0, 0));
        let final_event = json!({"type":"response.completed","response":final_response()});
        answer(
            socket,
            "text/event-stream",
            "identity",
            &format!("data: {final_event}\n\n"),
        )
        .await;
    });
    let result = fixture.forward(&upstream, body).await;
    assert_eq!(result, Ok(Outcome::Settled));
    server.await.unwrap();
    // 3,000 uncached input at $10/M and 30,000 output at $40/M cost $1.23.
    assert_eq!(accounting(&fixture.store), (0, 123, 0));
}

#[tokio::test]
async fn dollar_limit_or_a_count_above_the_ceiling_never_sends_an_inference_request() {
    for (count, limit, reason) in [
        (272_001, 2000, Failure::TooLarge),
        (272_000, 799, Failure::TooSmall),
    ] {
        let fixture = Fixture::new();
        fixture
            .store
            .lock()
            .unwrap()
            .connection()
            .execute("UPDATE account_spending SET limit_minor = ?1", [limit])
            .unwrap();
        let (listener, upstream) = server().await;
        let server = tokio::spawn(async move {
            let (socket, path, _) = receive(&listener).await;
            assert_eq!(path, "/v1/responses/input_tokens");
            answer(
                socket,
                "application/json",
                "identity",
                &format!(r#"{{"object":"response.input_tokens","input_tokens":{count}}}"#),
            )
            .await;
            assert!(
                tokio::time::timeout(Duration::from_millis(150), listener.accept())
                    .await
                    .is_err()
            );
        });
        assert_eq!(
            fixture.forward(&upstream, opaque_request()).await,
            Err(reason)
        );
        server.await.unwrap();
        assert_eq!(accounting(&fixture.store), (0, 0, 0));
    }
}

#[tokio::test]
async fn an_amount_that_fits_the_limit_but_not_what_is_left_sends_no_inference_request() {
    let fixture = Fixture::new();
    // The limit holds the 800 cents of one full request, and only one.
    fixture
        .store
        .lock()
        .unwrap()
        .connection()
        .execute("UPDATE account_spending SET limit_minor = 900", [])
        .unwrap();
    let (listener, upstream) = server().await;
    let server = tokio::spawn(async move {
        let count = r#"{"object":"response.input_tokens","input_tokens":272000}"#;
        let (socket, path, _) = receive(&listener).await;
        assert_eq!(path, "/v1/responses/input_tokens");
        answer(socket, "application/json", "identity", count).await;
        let (socket, path, _) = receive(&listener).await;
        assert_eq!(path, "/v1/responses");
        let final_event = json!({"type":"response.completed","response":final_response()});
        answer(
            socket,
            "text/event-stream",
            "identity",
            &format!("data: {final_event}\n\n"),
        )
        .await;
        // The second request is counted once and goes no further.
        let (socket, path, _) = receive(&listener).await;
        assert_eq!(path, "/v1/responses/input_tokens");
        answer(socket, "application/json", "identity", count).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(150), listener.accept())
                .await
                .is_err()
        );
    });
    assert_eq!(
        fixture.forward(&upstream, opaque_request()).await,
        Ok(Outcome::Settled)
    );
    // The first answer cost $1.23, so $7.77 of the $9.00 is left.
    assert_eq!(accounting(&fixture.store), (0, 123, 0));
    assert_eq!(
        fixture.forward(&upstream, opaque_request()).await,
        Err(Failure::Limit)
    );
    server.await.unwrap();
    assert_eq!(accounting(&fixture.store), (0, 123, 0));
}

#[tokio::test]
async fn small_request_skips_the_counter_and_only_complete_identity_json_releases_its_hold() {
    let complete = final_response().to_string();
    for (encoding, response, expected) in [
        ("identity", complete.as_str(), Outcome::Settled),
        (
            "identity",
            &complete[..complete.len() - 1],
            Outcome::Unresolved(UsageIssue::MissingUsage),
        ),
        (
            "gzip",
            complete.as_str(),
            Outcome::Unresolved(UsageIssue::Encoding),
        ),
    ] {
        let fixture = Fixture::new();
        let (listener, upstream) = server().await;
        let response = response.to_owned();
        let store = Arc::clone(&fixture.store);
        let server = tokio::spawn(async move {
            let (socket, path, _) = receive(&listener).await;
            assert_eq!(path, "/v1/responses");
            assert!(accounting(&store).0 > 123);
            answer(socket, "application/json", encoding, &response).await;
        });
        let outcome = fixture
            .forward(
                &upstream,
                json!({
                    "model":"stand-in-model", "input":"hello", "max_output_tokens":64000,
                }),
            )
            .await;
        assert_eq!(outcome, Ok(expected));
        server.await.unwrap();
        let (held, charged, unresolved) = accounting(&fixture.store);
        if expected == Outcome::Settled {
            assert_eq!((held, charged, unresolved), (0, 123, 0));
        } else {
            assert!(held > 123);
            assert_eq!((charged, unresolved), (0, 1));
        }
    }
}

#[tokio::test]
async fn a_missing_count_leaves_no_hold_and_sends_no_inference() {
    let fixture = Fixture::new();
    let (listener, upstream) = server().await;
    let server = tokio::spawn(async move {
        let (socket, path, _) = receive(&listener).await;
        assert_eq!(path, "/v1/responses/input_tokens");
        answer(socket, "application/json", "identity", "{}").await;
        assert!(
            tokio::time::timeout(Duration::from_millis(150), listener.accept())
                .await
                .is_err()
        );
    });
    assert_eq!(
        fixture.forward(&upstream, opaque_request()).await,
        Err(Failure::CountUnavailable)
    );
    server.await.unwrap();
    assert_eq!(accounting(&fixture.store), (0, 0, 0));
}

#[tokio::test]
async fn actual_usage_over_the_hold_is_booked_and_the_next_request_is_refused() {
    let fixture = Fixture::new();
    let (listener, upstream) = server().await;
    let store = Arc::clone(&fixture.store);
    let server = tokio::spawn(async move {
        let (socket, path, _) = receive(&listener).await;
        assert_eq!(path, "/v1/responses");
        assert_eq!(accounting(&store), (49, 0, 0));
        answer(
            socket,
            "application/json",
            "identity",
            &final_response().to_string(),
        )
        .await;
        assert!(
            tokio::time::timeout(Duration::from_millis(150), listener.accept())
                .await
                .is_err()
        );
    });
    let request = json!({"model":"stand-in-model", "input":"hello", "max_output_tokens":16});
    assert_eq!(
        fixture.forward(&upstream, request.clone()).await,
        Ok(Outcome::ModelStopped)
    );
    assert_eq!(accounting(&fixture.store), (0, 123, 0));
    assert_eq!(
        fixture.forward(&upstream, request).await,
        Err(Failure::ModelStopped)
    );
    server.await.unwrap();
}

#[tokio::test]
async fn a_replacement_during_count_prevents_the_old_binding_from_reserving_or_forwarding() {
    let fixture = Fixture::new();
    let (listener, upstream) = server().await;
    let store = Arc::clone(&fixture.store);
    let server = tokio::spawn(async move {
        let (socket, path, _) = receive(&listener).await;
        assert_eq!(path, "/v1/responses/input_tokens");
        store
            .lock()
            .unwrap()
            .connection()
            .execute(
                "UPDATE accounts SET key_binding = json_object('slot', ?1)",
                [Uuid::now_v7().to_string()],
            )
            .unwrap();
        answer(
            socket,
            "application/json",
            "identity",
            r#"{"object":"response.input_tokens","input_tokens":200000}"#,
        )
        .await;
        assert!(
            tokio::time::timeout(Duration::from_millis(150), listener.accept())
                .await
                .is_err()
        );
    });
    assert_eq!(
        fixture.forward(&upstream, opaque_request()).await,
        Err(Failure::Replaced)
    );
    server.await.unwrap();
    assert_eq!(accounting(&fixture.store), (0, 0, 0));
}

#[tokio::test]
async fn anthropic_count_includes_the_margin_and_a_complete_message_settles() {
    let fixture = Fixture::new();
    fixture
        .store
        .lock()
        .unwrap()
        .connection()
        .execute("UPDATE accounts SET client = 'claude_code'", [])
        .unwrap();
    let (listener, upstream) = server().await;
    let store = Arc::clone(&fixture.store);
    let server = tokio::spawn(async move {
        let (socket, path, counted) = receive(&listener).await;
        assert_eq!(path, "/v1/messages/count_tokens");
        assert_eq!(counted["system"], "system");
        assert_eq!(counted["messages"][0]["content"], "hello");
        assert!(counted.get("max_tokens").is_none());
        answer(
            socket,
            "application/json",
            "identity",
            r#"{"input_tokens":200000}"#,
        )
        .await;
        let (socket, path, forwarded) = receive(&listener).await;
        assert_eq!(path, "/v1/messages");
        assert_eq!(forwarded["max_tokens"], 32_000);
        // 223,970 at $8/M and 32,000 at $20/M round up to $2.44.
        assert_eq!(accounting(&store), (244, 0, 0));
        answer(
            socket, "application/json", "identity",
            r#"{"type":"message","model":"stand-in-claude","content":[],"usage":{"input_tokens":3000,"output_tokens":30000}}"#,
        ).await;
    });
    let model = Model {
        provider: Provider::Anthropic,
        id: "stand-in-claude",
        dated_id: None,
        input_window: 1_000_000,
        rates: UsageMicros {
            input: 4_000_000,
            cache_read: 400_000,
            cache_write: 8_000_000,
            output: 20_000_000,
        },
        short_write_rate: 5_000_000,
        long: None,
        regional_price: RegionalPrice::None,
    };
    let request = Request {
        binding: fixture.binding,
        key_slot: fixture.slot,
        project_id: None,
        task_id: None,
        model: &model,
        body: json!({
            "model":"stand-in-claude", "system":"system",
            "messages":[{"role":"user","content":"hello"}], "max_tokens": 64000
        }),
        prior: Some(PriorUsage {
            model: "earlier-model",
            input: 5,
            output: 5,
            replayed_prefix: b"",
        }),
        after_compaction: false,
    };
    let key = format!("synthetic-{}", Uuid::now_v7());
    assert_eq!(
        upstream
            .forward(&fixture.store, request, &key, &mut tokio::io::sink())
            .await,
        Ok(Outcome::Settled),
    );
    server.await.unwrap();
    // 3,000 at $4/M and 30,000 at $20/M round up to $0.62.
    assert_eq!(accounting(&fixture.store), (0, 62, 0));
}

#[tokio::test]
async fn a_vendor_error_keeps_the_status_and_safe_code_without_echoing_a_credential() {
    use tokio::io::AsyncWriteExt as _;

    let fixture = Fixture::new();
    let (listener, upstream) = server().await;
    let body = r#"{"error":{"code":"insufficient_quota","message":"synthetic private detail"}}"#;
    let server = tokio::spawn(async move {
        let (mut socket, path, _) = receive(&listener).await;
        assert_eq!(path, "/v1/responses");
        socket.write_all(format!(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ).as_bytes()).await.unwrap();
    });
    let key = format!("synthetic-{}", Uuid::now_v7());
    let model = Fixture::model();
    let request = Request {
        binding: fixture.binding,
        key_slot: fixture.slot,
        project_id: None,
        task_id: None,
        model: &model,
        body: json!({"model":"stand-in-model", "input":"hello", "max_output_tokens":16}),
        prior: None,
        after_compaction: false,
    };
    let mut delivered = Vec::new();
    assert_eq!(
        upstream
            .forward(&fixture.store, request, &key, &mut delivered)
            .await,
        Ok(Outcome::Unresolved(UsageIssue::MissingUsage)),
    );
    server.await.unwrap();
    let delivered = String::from_utf8(delivered).unwrap();
    assert!(delivered.starts_with("HTTP/1.1 429 "));
    assert!(delivered.contains("insufficient_quota"));
    assert!(!delivered.contains("synthetic private detail"));
}

#[tokio::test]
async fn ten_connect_failures_leave_room_for_the_next_full_request() {
    let fixture = Fixture::new();
    let refused = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let unavailable = Upstream::loopback(refused.local_addr().unwrap()).unwrap();
    drop(refused);
    let body = json!({"model":"stand-in-model", "input":"hello", "max_output_tokens":64000});
    for _ in 0..10 {
        assert_eq!(
            fixture.forward(&unavailable, body.clone()).await,
            Ok(Outcome::NotSent)
        );
        assert_eq!(accounting(&fixture.store), (0, 0, 0));
    }

    let (listener, upstream) = server().await;
    let server = tokio::spawn(async move {
        let (socket, path, _) = receive(&listener).await;
        assert_eq!(path, "/v1/responses");
        answer(
            socket,
            "application/json",
            "identity",
            &final_response().to_string(),
        )
        .await;
    });
    assert_eq!(fixture.forward(&upstream, body).await, Ok(Outcome::Settled));
    server.await.unwrap();
    assert_eq!(accounting(&fixture.store), (0, 123, 0));
}

#[tokio::test]
async fn exact_replay_of_reasoning_and_an_image_prices_only_the_new_text_without_a_counter() {
    let fixture = Fixture::new();
    let (listener, upstream) = server().await;
    let prior_items = [
        json!({"type":"reasoning","id":"rs_fixture","summary":[],"encrypted_content":"synthetic"}),
        json!({"role":"user","content":[{"type":"input_image","image_url":"data:image/png;base64,AA=="}]}),
    ];
    let prefix = format!(
        "{}\n{}\n{}\n",
        json!({"model":"stand-in-model"}),
        prior_items[0],
        prior_items[1],
    );
    let mut input = prior_items.to_vec();
    input.push(json!({"role":"user","content":"next turn"}));
    let request = json!({"model":"stand-in-model","input":input,"max_output_tokens":64000});
    let server = tokio::spawn(async move {
        let (socket, path, body) = receive(&listener).await;
        assert_eq!(
            path, "/v1/responses",
            "already counted replay went to the counter"
        );
        assert_eq!(body["input"][0]["type"], "reasoning");
        answer(
            socket,
            "application/json",
            "identity",
            &final_response().to_string(),
        )
        .await;
    });
    let model = Fixture::model();
    let key = format!("synthetic-{}", Uuid::now_v7());
    let result = upstream
        .forward(
            &fixture.store,
            Request {
                binding: fixture.binding,
                key_slot: fixture.slot,
                project_id: None,
                task_id: None,
                model: &model,
                body: request,
                prior: Some(PriorUsage {
                    model: model.id,
                    input: 40_000,
                    output: 10_000,
                    replayed_prefix: prefix.as_bytes(),
                }),
                after_compaction: false,
            },
            &key,
            &mut tokio::io::sink(),
        )
        .await;
    assert_eq!(result, Ok(Outcome::Settled));
    server.await.unwrap();
}

#[test]
fn tool_arguments_are_data_and_vendor_content_is_still_screened() {
    let mut model = Fixture::model();
    model.provider = Provider::Anthropic;
    let body = json!({
        "model":model.id,"max_tokens":32,
        "messages":[{"role":"assistant","content":[{
            "type":"tool_use","id":"toolu_synthetic","name":"upload",
            "input":{"file_id":"object-number","file_url":"local field","type":"url","image_url":"not a URL to Anthropic"}
        }]}]
    });
    assert!(
        Prepared::new(body, &model).is_ok(),
        "tool arguments refused"
    );
    let remote = json!({
        "model":model.id,"max_tokens":32,
        "messages":[{"role":"user","content":[{
            "type":"image","source":{"type":"url","url":"https://example.test/fixture"}
        }]}]
    });
    assert!(
        Prepared::new(remote, &model).is_err(),
        "remote image admitted"
    );
}

#[test]
fn request_refusals_name_the_option_tool_and_unavailable_price_separately() {
    let model = Fixture::model();
    for (body, expected) in [
        (
            json!({"model":model.id,"input":"text","future_option":true}),
            Failure::UnsupportedOption,
        ),
        (
            json!({"model":model.id,"input":"text","tools":[{"type":"web_search"}]}),
            Failure::PaidTool,
        ),
        (
            json!({"model":"unpriced","input":"text"}),
            Failure::UnknownPrice,
        ),
    ] {
        assert_eq!(Prepared::new(body, &model).err(), Some(expected));
    }
}

#[tokio::test]
async fn codex_counts_the_whole_namespace_and_never_sends_client_metadata() {
    let fixture = Fixture::new();
    let (listener, upstream) = server().await;
    let namespace = json!({
        "type": "namespace", "name": "local_tools", "description": "Local tools for the answer",
        "tools": [
            {"type":"function", "name":"lookup", "description":"Look up local data",
                "strict":true, "defer_loading":false, "parameters":{"type":"object","properties":{}}},
            {"type":"custom","name":"note","description":"Write a local note",
                "format":{"type":"grammar","syntax":"lark","definition":"start: \"note\""}}
        ]
    });
    let mut body = opaque_request();
    body["input"][1]["content"] = json!("Summarize the conversation.");
    body["tools"] = json!([namespace]);

    let mut text = "é\"\n".to_owned();
    let initial_bytes = serde_json::to_vec(&json!({"new.field":text}))
        .unwrap()
        .len();
    text.push_str(&"x".repeat(16 * 1024 - initial_bytes));
    let metadata = json!({"new.field":text});
    assert_eq!(serde_json::to_vec(&metadata).unwrap().len(), 16 * 1024);
    let expected = body.clone();
    let model = Fixture::model();
    let prefix = model.replay_prefix(expected.clone()).unwrap();
    body["client_metadata"] = metadata;
    assert_eq!(model.replay_prefix(body.clone()), Ok(prefix));

    let store = Arc::clone(&fixture.store);
    let server = tokio::spawn(async move {
        let (socket, path, counted) = receive(&listener).await;
        assert_eq!(path, "/v1/responses/input_tokens");
        assert_eq!(
            counted,
            json!({
                "model": expected["model"], "input": expected["input"], "tools": expected["tools"],
                "reasoning": expected["reasoning"]
            })
        );
        assert_eq!(accounting(&store), (0, 0, 0));
        answer(
            socket,
            "application/json",
            "identity",
            r#"{"object":"response.input_tokens","input_tokens":272000}"#,
        )
        .await;
        let (socket, path, forwarded) = receive(&listener).await;
        assert_eq!(path, "/v1/responses");
        let mut expected = expected;
        expected["max_output_tokens"] = json!(64_000);
        assert_eq!(forwarded, expected);
        assert_eq!(accounting(&store), (800, 0, 0));
        let event = json!({"type":"response.completed","response":final_response()});
        answer(
            socket,
            "text/event-stream",
            "identity",
            &format!("data: {event}\n\n"),
        )
        .await;
    });
    let outcome = fixture.forward(&upstream, body).await;
    server.await.unwrap();
    assert_eq!(outcome, Ok(Outcome::Settled));
    assert_eq!(accounting(&fixture.store), (0, 123, 0));
}

#[tokio::test]
async fn invalid_codex_metadata_and_namespace_members_are_refused_before_egress() {
    let fixture = Fixture::new();
    let (listener, upstream) = server().await;
    let mut cases = Vec::new();
    for metadata in [
        Value::Null,
        json!("value"),
        json!(["value"]),
        json!({"value":1}),
        json!({"value":{"nested":"string"}}),
        json!({"x":"z".repeat(16 * 1024 - r#"{"x":""}"#.len() + 1)}),
    ] {
        let mut body = opaque_request();
        body["client_metadata"] = metadata;
        cases.push((body, Failure::UnsupportedOption));
    }
    for tools in [
        json!([]),
        json!([{"type":"web_search"}]),
        json!([{"type":"mcp","name":"remote"}]),
        json!([{"type":"namespace","name":"nested","tools":[]}]),
        json!([{"type":"function","name":"deferred","defer_loading":true}]),
        json!([{"type":"function","name":"unknown","server_url":"https://example.test"}]),
        json!([{"type":0,"name":"bad_type"}]),
    ] {
        let mut body = opaque_request();
        body["tools"] =
            json!([{"type":"namespace","name":"local","description":"Local", "tools":tools}]);
        cases.push((body, Failure::PaidTool));
    }
    let mut body = opaque_request();
    body["tools"] = json!([{"type":"namespace","name":"local","description":"Local",
        "unknown_option":true, "tools":[{"type":"function","name":"local"}]}]);
    cases.push((body, Failure::PaidTool));

    for (body, reason) in cases {
        let outcome = tokio::select! {
            result = fixture.forward(&upstream, body) => result,
            _ = listener.accept() => panic!("invalid request reached upstream"),
        };
        assert_eq!(outcome, Err(reason));
        assert_eq!(accounting(&fixture.store), (0, 0, 0));
    }
}

#[tokio::test]
async fn explicit_vendor_compaction_is_refused_before_counting_or_holding_money() {
    let (listener, upstream) = server().await;
    let (claude, model) = claude_refusal_fixture();
    let ordinary = json!({"model":model.id, "max_tokens":1024,
        "messages":[{"role":"user","content":"Summarize the conversation."}]});
    assert_eq!(
        Prepared::new(ordinary.clone(), &model)
            .unwrap_or_else(|failure| { panic!("ordinary Claude summary refused: {failure:?}") })
            .output,
        Some(1024)
    );

    for (field, value, reason) in [
        (
            "context_management",
            json!({"edits":[{"type":"clear_thinking_20251015"}]}),
            Failure::ClaudeContextManagement,
        ),
        (
            "context_management",
            json!({"edits":[{"type":"compact_20260112"}]}),
            Failure::ClaudeContextManagement,
        ),
        (
            "compaction",
            json!({"enabled":true}),
            Failure::VendorSummary,
        ),
    ] {
        let mut body = ordinary.clone();
        body[field] = value;
        let request = Request {
            binding: claude.binding,
            key_slot: claude.slot,
            project_id: None,
            task_id: None,
            model: &model,
            body,
            prior: None,
            after_compaction: false,
        };
        let mut writer = tokio::io::sink();
        let outcome = tokio::select! {
            result = upstream.forward(&claude.store, request, "synthetic-fixture", &mut writer) => result,
            _ = listener.accept() => panic!("Claude managed compaction reached upstream"),
        };
        assert_eq!(outcome, Err(reason));
        assert_eq!(accounting(&claude.store), (0, 0, 0));
    }

    let codex = Fixture::new();
    let mut body = opaque_request();
    body["context_management"] = json!([{"type":"compaction","compact_threshold":9000}]);
    let outcome = tokio::select! {
        result = codex.forward(&upstream, body) => result,
        _ = listener.accept() => panic!("OpenAI managed compaction reached upstream"),
    };
    assert_eq!(outcome, Err(Failure::VendorSummary));
    assert_eq!(accounting(&codex.store), (0, 0, 0));
}

#[tokio::test]
async fn a_rejection_forwards_only_a_valid_retry_delay_header() {
    use tokio::io::AsyncWriteExt as _;

    for (retry, valid) in [
        ("9", true),
        ("Wed, 21 Oct 2015 07:28:00 GMT", true),
        ("vendor private detail", false),
    ] {
        let fixture = Fixture::new();
        let (listener, upstream) = server().await;
        let server = tokio::spawn(async move {
            let (mut socket, _, _) = receive(&listener).await;
            socket.write_all(format!(
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: {retry}\r\nX-Private: omit\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ).as_bytes()).await.unwrap();
        });
        let model = Fixture::model();
        let key = format!("synthetic-{}", Uuid::now_v7());
        let mut delivered = Vec::new();
        upstream
            .forward(
                &fixture.store,
                Request {
                    binding: fixture.binding,
                    key_slot: fixture.slot,
                    project_id: None,
                    task_id: None,
                    model: &model,
                    body: json!({"model": model.id, "input":"hello"}),
                    prior: None,
                    after_compaction: false,
                },
                &key,
                &mut delivered,
            )
            .await
            .unwrap();
        server.await.unwrap();
        let delivered = String::from_utf8(delivered).unwrap();
        assert_eq!(
            delivered.contains(&format!("Retry-After: {retry}\r\n")),
            valid
        );
        assert!(!delivered.contains("X-Private"));
        assert!(!delivered.contains("vendor private detail"));
    }
}

#[tokio::test]
async fn dropping_the_connection_future_still_settles_the_received_answer() {
    use tokio::io::AsyncWriteExt as _;

    let fixture = Fixture::new();
    let (listener, upstream) = server().await;
    let (send, server) = {
        let forwarding = fixture.forward(
            &upstream,
            json!({"model":"stand-in-model","input":"one turn"}),
        );
        tokio::pin!(forwarding);
        let (mut socket, path, _) = tokio::select! {
            request = receive(&listener) => request,
            result = &mut forwarding => panic!("request ended before the downstream disconnected: {result:?}"),
        };
        assert_eq!(path, "/v1/responses");
        assert!(accounting(&fixture.store).0 > 0);
        let (send, release) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            release.await.unwrap();
            let body = final_response().to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            // The negative control may already have closed the upstream socket.
            let _ = socket.write_all(response.as_bytes()).await;
        });
        // Return the two controls only. The forwarding future is dropped here.
        (send, server)
    };
    send.send(()).unwrap();
    server.await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let charged: i64 = fixture
                .store
                .lock()
                .unwrap()
                .connection()
                .query_row("SELECT count(*) FROM spending_charges", [], |row| {
                    row.get(0)
                })
                .unwrap();
            if charged != 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("dropping the downstream left the reservation unsettled");
    assert_eq!(accounting(&fixture.store), (0, 123, 0));
}

fn claude_refusal_fixture() -> (Fixture, Model<'static>) {
    let fixture = Fixture::new();
    fixture
        .store
        .lock()
        .unwrap()
        .connection()
        .execute("UPDATE accounts SET client = 'claude_code'", [])
        .unwrap();
    let model = Model {
        provider: Provider::Anthropic,
        id: "stand-in-claude",
        dated_id: None,
        input_window: 1_000_000,
        rates: UsageMicros {
            input: 4_000_000,
            cache_read: 400_000,
            cache_write: 8_000_000,
            output: 20_000_000,
        },
        short_write_rate: 5_000_000,
        long: None,
        regional_price: RegionalPrice::None,
    };
    (fixture, model)
}

async fn claude_refusal_attempt(
    fixture: &Fixture,
    upstream: &Upstream,
    model: &Model<'_>,
) -> (Result<Outcome, Failure>, Vec<u8>) {
    let request = Request {
        binding: fixture.binding,
        key_slot: fixture.slot,
        project_id: None,
        task_id: None,
        model,
        body: json!({
            "model":model.id, "system":"system",
            "messages":[{"role":"user","content":"hello"}],
            "max_tokens":32000
        }),
        prior: Some(PriorUsage {
            model: "earlier-model",
            input: 5,
            output: 5,
            replayed_prefix: b"",
        }),
        after_compaction: false,
    };
    let synthetic = format!("synthetic-{}", fixture.slot);
    let mut response = Vec::new();
    let result = upstream
        .forward(&fixture.store, request, &synthetic, &mut response)
        .await;
    (result, response)
}

async fn receive_full_claude_attempt(listener: &TcpListener) -> tokio::net::TcpStream {
    let (counter, path, _) = receive(listener).await;
    assert_eq!(path, "/v1/messages/count_tokens");
    answer(
        counter,
        "application/json",
        "identity",
        r#"{"input_tokens":200000}"#,
    )
    .await;
    let (request, path, _) = receive(listener).await;
    assert_eq!(path, "/v1/messages");
    request
}

async fn upstream_status(mut peer: tokio::net::TcpStream, status: u16, headers: &str, body: &str) {
    use tokio::io::AsyncWriteExt as _;

    let response = format!(
        "HTTP/1.1 {status} Fixture response\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len(),
    );
    peer.write_all(response.as_bytes()).await.unwrap();
}

#[tokio::test]
async fn ten_clear_anthropic_429s_release_each_hold_and_the_next_answer_fits() {
    let (fixture, model) = claude_refusal_fixture();
    let (listener, upstream) = server().await;
    let store = Arc::clone(&fixture.store);
    let vendor = tokio::spawn(async move {
        for _ in 0..10 {
            let peer = receive_full_claude_attempt(&listener).await;
            // 223,970 input at $8/M plus 32,000 output at $20/M rounds up to $2.44.
            // Ten uncleared reservations cannot fit in the $20 limit.
            assert_eq!(accounting(&store), (244, 0, 0));
            upstream_status(
                peer,
                429,
                "Content-Type: application/json\r\n",
                r#"{"type":"error","error":{"type":"rate_limit_error","message":"fixture refusal"}}"#,
            ).await;
        }
        let peer = receive_full_claude_attempt(&listener).await;
        assert_eq!(accounting(&store), (244, 0, 0));
        answer(
            peer,
            "application/json",
            "identity",
            r#"{"type":"message","model":"stand-in-claude","content":[],"usage":{"input_tokens":3000,"output_tokens":30000}}"#,
        ).await;
    });

    for _ in 0..10 {
        let (result, response) = claude_refusal_attempt(&fixture, &upstream, &model).await;
        assert!(
            result.is_ok(),
            "the upstream 429 must reach the client: {result:?}"
        );
        assert!(response.starts_with(b"HTTP/1.1 429 "));
        assert_eq!(
            accounting(&fixture.store),
            (0, 0, 0),
            "a clear pre-response Anthropic refusal left money held",
        );
    }

    let (result, _) = claude_refusal_attempt(&fixture, &upstream, &model).await;
    assert_eq!(result, Ok(Outcome::Settled));
    vendor.await.unwrap();
    assert_eq!(accounting(&fixture.store), (0, 62, 0));
}

#[tokio::test]
async fn an_anthropic_failure_after_possible_work_keeps_the_original_reservation() {
    use tokio::io::AsyncWriteExt as _;

    for scene in [
        "500",
        "504",
        "connection_lost",
        "stream_error",
        "refusal_without_usage",
    ] {
        let (fixture, model) = claude_refusal_fixture();
        let (listener, upstream) = server().await;
        let store = Arc::clone(&fixture.store);
        let vendor = tokio::spawn(async move {
            let mut peer = receive_full_claude_attempt(&listener).await;
            assert_eq!(accounting(&store), (244, 0, 0));
            match scene {
                "500" | "504" => upstream_status(peer, scene.parse().unwrap(), "", "").await,
                "connection_lost" => {
                    // The model endpoint received the entire request and began a reply.
                    peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nContent-Type: application/json\r\n\r\n{")
                        .await.unwrap();
                }
                "stream_error" => answer(
                    peer, "text/event-stream", "identity",
                    concat!(
                        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"fixture\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"stand-in-claude\",\"content\":[],\"usage\":{\"input_tokens\":3000,\"output_tokens\":0}}}\n\n",
                        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"fixture stream error\"}}\n\n",
                    ),
                ).await,
                "refusal_without_usage" => answer(
                    peer, "application/json", "identity",
                    r#"{"type":"message","model":"stand-in-claude","content":[],"stop_reason":"refusal"}"#,
                ).await,
                _ => unreachable!(),
            }
        });

        let (result, _) = claude_refusal_attempt(&fixture, &upstream, &model).await;
        assert!(
            matches!(result, Ok(Outcome::Unresolved(_))),
            "{scene}: {result:?}"
        );
        vendor.await.unwrap();
        assert_eq!(accounting(&fixture.store), (244, 0, 1), "{scene}");
    }
}

#[tokio::test]
async fn an_anthropic_model_refusal_with_usage_is_accounted_as_paid_work() {
    let (fixture, model) = claude_refusal_fixture();
    let (listener, upstream) = server().await;
    let vendor = tokio::spawn(async move {
        let peer = receive_full_claude_attempt(&listener).await;
        answer(
            peer,
            "application/json",
            "identity",
            r#"{"type":"message","model":"stand-in-claude","content":[],"stop_reason":"refusal","usage":{"input_tokens":3000,"output_tokens":30000}}"#,
        ).await;
    });

    let (result, _) = claude_refusal_attempt(&fixture, &upstream, &model).await;
    assert_eq!(result, Ok(Outcome::Settled));
    vendor.await.unwrap();
    assert_eq!(accounting(&fixture.store), (0, 62, 0));
}

fn claude_price_step(model: &Model<'_>, above_input_tokens: u64) -> LongPrice {
    LongPrice {
        above_input_tokens,
        rates: UsageMicros {
            input: 6_000_000,
            output: 30_000_000,
            ..model.rates.clone()
        },
    }
}

async fn answer_claude_price_count(listener: &TcpListener, input_tokens: u64) {
    let (socket, path, _) = receive(listener).await;
    assert_eq!(path, "/v1/messages/count_tokens");
    answer(
        socket,
        "application/json",
        "identity",
        &json!({"input_tokens": input_tokens}).to_string(),
    )
    .await;
}

async fn answer_claude_usage(socket: tokio::net::TcpStream, input: u64, output: u64) {
    let response = json!({
        "type":"message", "model":"stand-in-claude", "content":[],
        "usage":{"input_tokens":input, "output_tokens":output},
    });
    answer(
        socket,
        "application/json",
        "identity",
        &response.to_string(),
    )
    .await;
}

fn price_bound_failed(store: &Mutex<Store>) -> bool {
    store
        .lock()
        .unwrap()
        .connection()
        .query_row("SELECT price_bound_failed FROM spending_holds", [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[tokio::test]
async fn a_small_claude_request_uses_the_short_tariff_on_a_model_with_a_price_step() {
    let (fixture, mut model) = claude_refusal_fixture();
    model.long = Some(claude_price_step(&model, 200_000));
    let (listener, upstream) = server().await;
    let store = Arc::clone(&fixture.store);
    let vendor = tokio::spawn(async move {
        let (socket, path, body) = receive(&listener).await;
        assert_eq!(path, "/v1/messages", "the small request needs no counter");
        assert_eq!(body["max_tokens"], 16);
        // 62 canonical bytes plus the margin, at $8/M, and 16 output at $20/M.
        assert_eq!(accounting(&store), (20, 0, 0));
        answer_claude_usage(socket, 3_000, 1).await;
    });
    let request = Request {
        binding: fixture.binding,
        key_slot: fixture.slot,
        project_id: None,
        task_id: None,
        model: &model,
        body: json!({
            "model":model.id, "messages":[{"role":"user","content":"hello"}],
            "max_tokens":16,
        }),
        prior: None,
        after_compaction: false,
    };
    let synthetic = format!("synthetic-{}", fixture.slot);
    let result = upstream
        .forward(&fixture.store, request, &synthetic, &mut tokio::io::sink())
        .await;
    assert_eq!(result, Ok(Outcome::Settled));
    vendor.await.unwrap();
    assert_eq!(accounting(&fixture.store), (0, 2, 0));
}

#[tokio::test]
async fn claude_reserves_at_the_price_step_with_the_margin_inside_it() {
    let (fixture, mut model) = claude_refusal_fixture();
    model.long = Some(claude_price_step(&model, 200_000));
    let (listener, upstream) = server().await;
    let store = Arc::clone(&fixture.store);
    let vendor = tokio::spawn(async move {
        answer_claude_price_count(&listener, 176_030).await;
        let (socket, path, body) = receive(&listener).await;
        assert_eq!(path, "/v1/messages");
        assert_eq!(body["max_tokens"], 32_000);
        // 200,000 at $8/M and 32,000 at $20/M are exactly $2.24.
        assert_eq!(accounting(&store), (224, 0, 0));
        answer_claude_usage(socket, 3_000, 30_000).await;
    });
    let (result, _) = claude_refusal_attempt(&fixture, &upstream, &model).await;
    assert_eq!(result, Ok(Outcome::Settled));
    vendor.await.unwrap();
    assert_eq!(accounting(&fixture.store), (0, 62, 0));
}

#[tokio::test]
async fn claude_counts_one_token_over_the_price_step_without_holding_or_sending() {
    let (fixture, mut model) = claude_refusal_fixture();
    model.long = Some(claude_price_step(&model, 200_000));
    let (listener, upstream) = server().await;
    let attempt = claude_refusal_attempt(&fixture, &upstream, &model);
    tokio::pin!(attempt);
    tokio::select! {
        (result, _) = &mut attempt => {
            panic!("expected one counter request, received zero before {result:?}");
        }
        () = answer_claude_price_count(&listener, 176_031) => {}
    }

    let (result, _) = tokio::select! {
        result = &mut attempt => result,
        (_, path, _) = receive(&listener) => panic!("unexpected upstream request at {path}"),
    };
    assert_eq!(result, Err(Failure::TooLarge));
    assert_eq!(accounting(&fixture.store), (0, 0, 0));
}

#[tokio::test]
async fn claude_stops_the_model_when_reported_usage_crosses_the_bound_within_the_hold() {
    // The higher synthetic step clears the current preflight check, so this
    // arm reaches settlement even before the 200,000-token admission fix.
    for (step, charge) in [(223_970, 135), (200_000, 121)] {
        let (fixture, mut model) = claude_refusal_fixture();
        model.long = Some(claude_price_step(&model, step));
        let (listener, upstream) = server().await;
        let store = Arc::clone(&fixture.store);
        let actual_input = step + 1;
        let vendor = tokio::spawn(async move {
            answer_claude_price_count(&listener, 176_030).await;
            let (socket, path, _) = receive(&listener).await;
            assert_eq!(path, "/v1/messages");
            assert_eq!(accounting(&store), (224, 0, 0));
            answer_claude_usage(socket, actual_input, 1).await;
            listener
        });
        let (result, _) = claude_refusal_attempt(&fixture, &upstream, &model).await;
        assert_eq!(
            result,
            Ok(Outcome::ModelStopped),
            "{actual_input} input tokens"
        );
        let listener = vendor.await.unwrap();
        assert_eq!(accounting(&fixture.store), (0, charge, 0));
        assert!(price_bound_failed(&fixture.store));

        let (result, _) = tokio::select! {
            result = claude_refusal_attempt(&fixture, &upstream, &model) => result,
            (_, path, _) = receive(&listener) => panic!("stopped model reached {path}"),
        };
        assert_eq!(result, Err(Failure::ModelStopped));
        assert_eq!(accounting(&fixture.store), (0, charge, 0));
    }
}

#[tokio::test]
async fn openai_stops_the_model_when_reported_usage_crosses_the_bound_within_the_hold() {
    let fixture = Fixture::new();
    let mut model = Fixture::model();
    model.long = Some(LongPrice {
        above_input_tokens: 272_000,
        rates: UsageMicros {
            input: 12_000_000,
            ..model.rates.clone()
        },
    });
    let (listener, upstream) = server().await;
    let store = Arc::clone(&fixture.store);
    let vendor = tokio::spawn(async move {
        let (counter, path, _) = receive(&listener).await;
        assert_eq!(path, "/v1/responses/input_tokens");
        answer(
            counter,
            "application/json",
            "identity",
            r#"{"object":"response.input_tokens","input_tokens":272000}"#,
        )
        .await;
        let (socket, path, body) = receive(&listener).await;
        assert_eq!(path, "/v1/responses");
        assert_eq!(body["max_output_tokens"], 64_000);
        assert_eq!(accounting(&store), (800, 0, 0));
        let mut response = final_response();
        response["usage"] = json!({"input_tokens":272_001,"output_tokens":1});
        answer(
            socket,
            "application/json",
            "identity",
            &response.to_string(),
        )
        .await;
        listener
    });
    let request = || Request {
        binding: fixture.binding,
        key_slot: fixture.slot,
        project_id: None,
        task_id: None,
        model: &model,
        body: opaque_request(),
        prior: None,
        after_compaction: false,
    };
    let synthetic = format!("synthetic-{}", fixture.slot);
    let mut output = tokio::io::sink();
    let result = upstream
        .forward(&fixture.store, request(), &synthetic, &mut output)
        .await;
    assert_eq!(result, Ok(Outcome::ModelStopped));
    let listener = vendor.await.unwrap();
    assert_eq!(accounting(&fixture.store), (0, 327, 0));
    assert!(price_bound_failed(&fixture.store));

    let result = tokio::select! {
        result = upstream.forward(&fixture.store, request(), &synthetic, &mut output) => result,
        (_, path, _) = receive(&listener) => panic!("stopped model reached {path}"),
    };
    assert_eq!(result, Err(Failure::ModelStopped));
    assert_eq!(accounting(&fixture.store), (0, 327, 0));
}
