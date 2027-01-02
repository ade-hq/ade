use super::*;

#[test]
fn normalization_table() {
    for (input, lang, expected) in [
        (
            "Build 87 % passed.",
            Language::En,
            "Build eighty seven percent passed.",
        ),
        (
            "Version v2.4.1 is ready.",
            Language::En,
            "Version two point four point one is ready.",
        ),
        (
            "Запуск в 14:30.",
            Language::Ru,
            "Запуск в четырнадцать часов тридцать минут.",
        ),
        (
            "Готово 87 %.",
            Language::Ru,
            "Готово восемьдесят семь процентов.",
        ),
        (
            "Версия v2.4.1 готова.",
            Language::Ru,
            "Версия два точка четыре точка один готова.",
        ),
        (
            "Проверьте файл `README.md`.",
            Language::Ru,
            "Проверьте файл ридми точка эм ди.",
        ),
        ("Сборка build готова.", Language::Ru, "Сборка билд готова."),
        (
            "Read [the guide](https://example.invalid/private) carefully.",
            Language::En,
            "Read the guide carefully.",
        ),
        ("Run `skip_this()` now.", Language::En, "Run now."),
    ] {
        let sentences = prepare(input, Language::En).unwrap();
        assert_eq!(sentences.len(), 1, "{input}");
        assert_eq!(sentences[0].language, lang, "{input}");
        assert_eq!(sentences[0].text, expected, "{input}");
    }
}

#[test]
fn neutral_sentences_follow_the_previous_sentence_or_interface() {
    let sentences = prepare(
        "14:30. Open ConfigurationManager.json. 87 %. Открой README.md и userPreference. 2.4.1.",
        Language::Ru,
    )
    .unwrap();
    assert_eq!(
        sentences
            .iter()
            .map(|sentence| sentence.language)
            .collect::<Vec<_>>(),
        [
            Language::Ru,
            Language::En,
            Language::En,
            Language::Ru,
            Language::Ru,
        ]
    );
}

#[test]
fn route_each_sentence_and_skip_code_and_link_targets() {
    let input = "Результат готов.\n\n```sh\nsecret command\n```\n\nThe build passed.\n\n<https://example.invalid/ignore>";
    let sentences = prepare(input, Language::En).unwrap();
    assert_eq!(sentences.len(), 2);
    assert_eq!(sentences[0].language, Language::Ru);
    assert_eq!(sentences[0].text, "Результат готов.");
    assert_eq!(sentences[1].language, Language::En);
    assert_eq!(sentences[1].text, "The build passed.");
}

#[test]
fn a_reply_past_the_dialogue_display_limit_keeps_its_last_words() {
    let plain = format!("{} Final words here.", "The build passed ".repeat(500));
    let prepared = prepare(&plain, Language::En).unwrap();
    assert!(plain.len() > 8_000);
    assert_eq!(
        prepared
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        plain.trim()
    );
}

mod pack_transfer {
    use std::{fs, path::Path, time::Duration};

    use ade_platform::fake::{self, FakeConfig};
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::{TcpListener, TcpStream},
        runtime::Handle,
        time::timeout,
    };

    use crate::{
        runtime_packages::{Failure, InstallPhase, ModelFile},
        speech::pack::Pack,
    };

    const BOUND: Duration = Duration::from_secs(5);
    // Small tar.bz2 archives containing single-byte placeholders under the expected names.
    const MODEL: &str = "QlpoOTFBWSZTWXLFbcAAAUvfgMmgQAH/wKJQGAD+O99ACAgwAPhIZCSPTU2UNPUMgADTT1BjTQaAGTQGRpoYmjBFEmphE0NGRoP1QGjNRnP/eEQaRaI0WBuQB1bKxrk4r2rkLoXUtVwFxGEAkFgC/5gOW4Pxdi3gbdMqBisyKBa1rWtbFQO/I9fJY8Op1wE1ZjRN0rQst1K1wWL8wosbd3pcua1WvL3OPBYwznKSy+MPlM2HtwVJQgzYiqQDJAmJeIrRgFAgBHIU8ueBWcZg2WkxsCBIzfRias4FsiZpDSiVuGqhKuAc1yOxAOgu5IpwoSDlituA";
    const RUNTIME: &str = "QlpoOTFBWSZTWa6eWBcAAMv9gMmAACBAA++CUAB+bd5gCAggAJINqVPRNME00YAQ9BqBFSTTTRkB6BG1GgNN/uy8bxnRfzAoQUjzj7bGsbHi1O0dxBEJgYBi1uLk+Xo2tIhSwFZSlOrLBoDlbGZhrhzOkHJkbIzOCtHQ8mq2OCQ1RgNB4t3nJ2oHnjdqkck3tVwJiB+KSqcQl/F3JFOFCQrp5YFw";

    fn pins(server: &TcpListener, model: &[u8], runtime: &[u8]) -> [ModelFile; 2] {
        [("model", model), ("runtime", runtime)].map(|(name, bytes)| ModelFile {
            name: format!("{name}.tar.bz2"),
            url: format!("http://{}/{name}", server.local_addr().unwrap())
                .parse()
                .unwrap(),
            bytes: bytes.len() as u64,
            sha256: Sha256::digest(bytes).into(),
        })
    }

    async fn request(server: &TcpListener, path: &str, range: Option<usize>) -> TcpStream {
        timeout(BOUND, async {
            let (socket, _) = server.accept().await.unwrap();
            let mut input = BufReader::new(socket);
            let mut line = String::new();
            input.read_line(&mut line).await.unwrap();
            assert_eq!(line, format!("GET /{path} HTTP/1.1\r\n"));
            let mut seen_range = None;
            loop {
                line.clear();
                assert!(input.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(header) = lower.trim().strip_prefix("range: ") {
                    seen_range = Some(header.to_owned());
                }
            }
            assert_eq!(seen_range, range.map(|offset| format!("bytes={offset}-")));
            input.into_inner()
        })
        .await
        .unwrap()
    }

    async fn send(socket: &mut TcpStream, data: &[u8], start: usize, end: usize) {
        let status = if start == 0 {
            "200 OK\r\n".to_owned()
        } else {
            format!(
                "206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\n",
                data.len() - 1,
                data.len()
            )
        };
        let head = format!(
            "HTTP/1.1 {status}Content-Length: {}\r\nConnection: close\r\n\r\n",
            data.len() - start
        );
        timeout(BOUND, async {
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&data[start..end]).await.unwrap();
        })
        .await
        .unwrap();
    }

    async fn until(check: impl Fn() -> bool) {
        timeout(BOUND, async {
            while !check() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("transfer must reach the expected phase");
    }

    fn assert_empty(root: &Path) {
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn speech_pack_resumes_then_rejects_damage_and_cleans_up_cancelled_transfer() {
        let temp = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(temp.path())).unwrap();
        let root = platform.paths.dirs().data.join("runtime/speech");
        let pack = Pack::new(platform.paths);
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let model = STANDARD.decode(MODEL).unwrap();
        let runtime = STANDARD.decode(RUNTIME).unwrap();
        let truncated = model.len() / 2;

        pack.download_pins(&Handle::current(), pins(&server, &model, &runtime))
            .unwrap();
        let mut first = request(&server, "model", None).await;
        send(&mut first, &model, 0, truncated).await;
        until(|| pack.progress().unwrap().downloaded_bytes == truncated as u64).await;
        drop(first);
        until(|| pack.progress().unwrap().phase == InstallPhase::Failed).await;
        assert!(matches!(
            pack.progress().unwrap().failure,
            Some(Failure::Download)
        ));
        assert!(pack.ready().is_none());

        pack.download_pins(&Handle::current(), pins(&server, &model, &runtime))
            .unwrap();
        let mut resumed = request(&server, "model", Some(truncated)).await;
        send(&mut resumed, &model, truncated, model.len()).await;
        let mut runtime_request = request(&server, "runtime", None).await;
        send(&mut runtime_request, &runtime, 0, runtime.len()).await;
        until(|| pack.progress().unwrap().phase == InstallPhase::Installed).await;
        assert!(pack.ready().is_some());
        pack.delete().unwrap();

        let invalid = b"pinned bytes that are not a compressed archive";
        pack.download_pins(&Handle::current(), pins(&server, invalid, &runtime))
            .unwrap();
        let mut damaged = request(&server, "model", None).await;
        send(&mut damaged, invalid, 0, invalid.len()).await;
        until(|| pack.progress().unwrap().phase == InstallPhase::Failed).await;
        assert!(matches!(
            pack.progress().unwrap().failure,
            Some(Failure::InvalidArchive)
        ));
        assert_empty(&root);

        pack.download_pins(&Handle::current(), pins(&server, &model, &runtime))
            .unwrap();
        let mut active = request(&server, "model", None).await;
        send(&mut active, &model, 0, truncated).await;
        until(|| pack.progress().unwrap().downloaded_bytes == truncated as u64).await;
        pack.cancel();
        until(|| pack.progress().unwrap().phase == InstallPhase::Cancelled).await;
        assert!(pack.ready().is_none());
        assert_empty(&root);
    }
}
