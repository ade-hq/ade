use super::*;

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
    use tokio::{io::AsyncWriteExt, net::TcpListener};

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
    diagnostic.push_str(&sink.0.lock().unwrap().join("\n"));
    assert!(diagnostic.contains("notifications.telegram_failed"));
    assert!(!diagnostic.contains(&token));
    assert!(!diagnostic.contains("fixture-canary"));
}

#[derive(Default)]
struct TraceCapture(Mutex<Vec<String>>);

impl ade_platform::TraceSink for TraceCapture {
    fn event(&self, event: &ade_platform::TraceEvent) {
        self.0.lock().unwrap().push(format!("{event:?}"));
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
