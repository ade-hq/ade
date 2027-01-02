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
            "Read carefully.",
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
