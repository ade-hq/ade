//! Prepares bounded, language-tagged prose before it reaches any speech engine.

use std::sync::LazyLock;

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};
use regex::Regex;

use crate::wire::speech::Language;

const INPUT_BYTES: usize = 96_000;
const OUTPUT_CHARS: usize = 24_000;
const SENTENCE_CHARS: usize = 320;
const SENTENCES: usize = 96;

static URLS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:[a-z][a-z0-9+.-]*://|www\.)[^\s<>]+").unwrap());
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?x)",
        r"(?P<time>\b(?:[01]?[0-9]|2[0-3]):[0-5][0-9]\b)",
        r"|(?P<file>\b[\p{L}_][\p{L}0-9_-]*(?:[./\\][\p{L}0-9_-]+)*\.[a-zA-Z][a-zA-Z0-9]{0,7}\b)",
        r"|(?P<version>\bv?[0-9]+(?:\.[0-9]+){2,}\b|\bv[0-9]+(?:\.[0-9]+)+\b)",
        r"|(?P<number>[+\-−]?[0-9]+(?:[.,][0-9]+)?)(?P<percent>[^\S\n]*%)?",
        r"|(?P<latin>[A-Za-z]+)",
    ))
    .unwrap()
});
static INLINE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[\p{L}_][\p{L}0-9_-]*(?:[./\\][\p{L}0-9_-]+)*\.[A-Za-z][A-Za-z0-9]{0,7}|v?[0-9]+(?:\.[0-9]+)+)$")
        .unwrap()
});
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{L}\p{N}_]+(?:(?:[./\\]|::)[\p{L}\p{N}_]+)*").unwrap());

pub(super) struct Sentence {
    pub(super) language: Language,
    pub(super) text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Rejection {
    Empty,
    TooLong,
}

/// The default applies to neutral text only. A sentence with words selects its own language.
pub(super) fn prepare(input: &str, default: Language) -> Result<Vec<Sentence>, Rejection> {
    if input.len() > INPUT_BYTES {
        return Err(Rejection::TooLong);
    }
    let source = prose(input);
    let fragments = split(&source);
    let mut previous = None;
    let mut sentences = Vec::new();
    let mut total = 0;
    for fragment in fragments {
        let selected = language(fragment).or(previous).unwrap_or(default);
        previous = Some(selected);
        let text = normalize(fragment, selected);
        for text in chunks(&text)? {
            total += text.chars().count();
            if total > OUTPUT_CHARS || sentences.len() == SENTENCES {
                return Err(Rejection::TooLong);
            }
            sentences.push(Sentence {
                language: selected,
                text: text.to_owned(),
            });
        }
    }
    if sentences.is_empty() {
        return Err(Rejection::Empty);
    }
    Ok(sentences)
}

fn prose(input: &str) -> String {
    let mut result = String::new();
    let mut skipping = 0;
    let mut auto_link = false;
    for event in Parser::new(input) {
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock) => {
                skipping += 1;
                result.push('\n');
            }
            Event::Start(Tag::Image { .. }) => {
                skipping += 1;
                result.push(' ');
            }
            Event::Start(Tag::Link {
                link_type: LinkType::Autolink | LinkType::Email,
                ..
            }) => {
                auto_link = true;
                result.push(' ');
            }
            Event::End(TagEnd::CodeBlock | TagEnd::HtmlBlock | TagEnd::Image) => {
                skipping -= 1;
            }
            Event::End(TagEnd::Link) => auto_link = false,
            _ if skipping != 0 || auto_link => {}
            Event::Text(text) => result.push_str(&text),
            Event::Code(name) if INLINE_NAME.is_match(&name) => result.push_str(&name),
            Event::Code(_) | Event::SoftBreak => result.push(' '),
            Event::HardBreak
            | Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::Heading(_)) => {
                result.push('\n');
            }
            _ => {}
        }
    }
    URLS.replace_all(&result, " ").into_owned()
}

fn split(text: &str) -> Vec<&str> {
    let mut start = 0;
    let mut parts = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((at, ch)) = chars.next() {
        let next = chars.peek().map(|&(_, next)| next);
        // Periods within versions, decimal values and file names stay in the same sentence.
        if matches!(ch, '.' | '!' | '?' | '…' | '\n')
            && (ch == '\n' || next.is_none_or(char::is_whitespace))
        {
            let end = at + ch.len_utf8();
            push_part(&mut parts, &text[start..end]);
            start = end;
        }
    }
    push_part(&mut parts, &text[start..]);
    parts
}

fn push_part<'a>(parts: &mut Vec<&'a str>, text: &'a str) {
    if text.chars().any(char::is_alphanumeric) {
        parts.push(text.trim());
    }
}

fn language(text: &str) -> Option<Language> {
    let (mut russian, mut english) = (0, 0);
    for word in WORD.find_iter(text).map(|word| word.as_str()) {
        if !word.chars().all(char::is_alphabetic)
            || word.chars().skip(1).any(char::is_uppercase) && word.chars().any(char::is_lowercase)
        {
            continue;
        }
        if word
            .chars()
            .any(|ch| matches!(ch, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'))
        {
            russian += 1;
        } else if word.chars().all(|ch| ch.is_ascii_alphabetic()) {
            english += 1;
        }
    }
    match (russian, english) {
        (0, 0) => None,
        (ru, en) if ru != 0 && ru >= en => Some(Language::Ru),
        _ => Some(Language::En),
    }
}

fn chunks(text: &str) -> Result<Vec<&str>, Rejection> {
    let mut chunks = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let end = rest.char_indices().nth(SENTENCE_CHARS).map(|(at, _)| at);
        let Some(end) = end else {
            chunks.push(rest);
            break;
        };
        let at = rest[..end]
            .rfind(char::is_whitespace)
            .filter(|&at| at > 0)
            .ok_or(Rejection::TooLong)?;
        chunks.push(&rest[..at]);
        rest = rest[at..].trim_start();
    }
    Ok(chunks)
}

fn normalize(text: &str, language: Language) -> String {
    TOKEN
        .replace_all(text, |parts: &regex::Captures<'_>| {
            if let Some(time) = parts.name("time") {
                let (hours, minutes) = time.as_str().split_once(':').expect("matched time");
                return time_words(hours, minutes, language);
            }
            if let Some(file) = parts.name("file") {
                return file_words(file.as_str(), language);
            }
            if let Some(version) = parts.name("version") {
                return version
                    .as_str()
                    .trim_start_matches('v')
                    .split('.')
                    .map(|part| number(part, language))
                    .collect::<Vec<_>>()
                    .join(point(language));
            }
            if let Some(value) = parts.name("number") {
                let written = number(value.as_str(), language);
                if parts.name("percent").is_some() {
                    return format!("{written} {}", percent(value.as_str(), language));
                }
                return written;
            }
            match language {
                Language::En => parts[0].to_owned(),
                Language::Ru => russian_word(&parts[0]),
            }
        })
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn point(language: Language) -> &'static str {
    match language {
        Language::En => " point ",
        Language::Ru => " точка ",
    }
}

fn time_words(hours: &str, minutes: &str, language: Language) -> String {
    let hour = hours.parse::<u32>().expect("matched hour");
    let minute = minutes.parse::<u32>().expect("matched minute");
    match language {
        Language::En if minute == 0 => format!("{} o'clock", english(hour)),
        Language::En if minute < 10 => {
            format!("{} oh {}", english(hour), english(minute))
        }
        Language::En => format!("{} {}", english(hour), english(minute)),
        Language::Ru => {
            let unit = russian_plural(hour, ["час", "часа", "часов"]);
            if minute == 0 {
                return format!("{} {unit}", russian(hour, false));
            }
            let minutes = russian_plural(minute, ["минута", "минуты", "минут"]);
            format!(
                "{} {unit} {} {minutes}",
                russian(hour, false),
                russian(minute, true)
            )
        }
    }
}

fn percent(value: &str, language: Language) -> &'static str {
    match language {
        Language::En => "percent",
        Language::Ru if value.contains(['.', ',']) => "процента",
        Language::Ru => {
            let mut digits = value.bytes().rev().filter(u8::is_ascii_digit);
            let ones = digits.next().map_or(0, |digit| digit - b'0');
            let tens = digits.next().map_or(0, |digit| digit - b'0');
            russian_plural(
                u32::from(tens * 10 + ones),
                ["процент", "процента", "процентов"],
            )
        }
    }
}

fn number(value: &str, language: Language) -> String {
    let (sign, value) = if let Some(rest) = value.strip_prefix(['-', '−']) {
        (
            match language {
                Language::En => "minus ",
                Language::Ru => "минус ",
            },
            rest,
        )
    } else if let Some(rest) = value.strip_prefix('+') {
        (
            match language {
                Language::En => "plus ",
                Language::Ru => "плюс ",
            },
            rest,
        )
    } else {
        ("", value)
    };
    let (whole, fraction) = value
        .split_once(['.', ','])
        .map_or((value, None), |(whole, digits)| (whole, Some(digits)));
    let whole = if whole.starts_with('0') && whole.len() > 1 {
        digits(whole, language)
    } else {
        whole.parse::<u32>().map_or_else(
            |_| digits(whole, language),
            |value| match language {
                Language::En => english(value),
                Language::Ru => russian(value, false),
            },
        )
    };
    let mut written = format!("{sign}{whole}");
    if let Some(fraction) = fraction {
        written.push_str(point(language));
        written.push_str(&digits(fraction, language));
    }
    written
}

fn digits(text: &str, language: Language) -> String {
    let units = match language {
        Language::En => &EN_SMALL[..10],
        Language::Ru => &RU_SMALL[..10],
    };
    text.bytes()
        .map(|digit| units[usize::from(digit - b'0')])
        .collect::<Vec<_>>()
        .join(" ")
}

const EN_SMALL: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const EN_TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const RU_SMALL: [&str; 20] = [
    "ноль",
    "один",
    "два",
    "три",
    "четыре",
    "пять",
    "шесть",
    "семь",
    "восемь",
    "девять",
    "десять",
    "одиннадцать",
    "двенадцать",
    "тринадцать",
    "четырнадцать",
    "пятнадцать",
    "шестнадцать",
    "семнадцать",
    "восемнадцать",
    "девятнадцать",
];
const RU_TENS: [&str; 10] = [
    "",
    "",
    "двадцать",
    "тридцать",
    "сорок",
    "пятьдесят",
    "шестьдесят",
    "семьдесят",
    "восемьдесят",
    "девяносто",
];
const RU_HUNDREDS: [&str; 10] = [
    "",
    "сто",
    "двести",
    "триста",
    "четыреста",
    "пятьсот",
    "шестьсот",
    "семьсот",
    "восемьсот",
    "девятьсот",
];

fn english(value: u32) -> String {
    if value == 0 {
        return EN_SMALL[0].into();
    }
    let mut words = Vec::new();
    let mut rest = value;
    for (base, label) in [
        (1_000_000_000, "billion"),
        (1_000_000, "million"),
        (1_000, "thousand"),
        (100, "hundred"),
    ] {
        if rest >= base {
            words.push(english(rest / base));
            words.push(label.into());
            rest %= base;
        }
    }
    if rest >= 20 {
        words.push(EN_TENS[(rest / 10) as usize].into());
        rest %= 10;
    }
    if rest != 0 {
        words.push(EN_SMALL[rest as usize].into());
    }
    words.join(" ")
}

fn russian_plural(value: u32, forms: [&str; 3]) -> &str {
    match (value % 100, value % 10) {
        (11..=14, _) => forms[2],
        (_, 1) => forms[0],
        (_, 2..=4) => forms[1],
        _ => forms[2],
    }
}

fn russian(value: u32, feminine: bool) -> String {
    if value == 0 {
        return RU_SMALL[0].into();
    }
    let mut words = Vec::new();
    let mut rest = value;
    for (base, forms) in [
        (1_000_000_000, ["миллиард", "миллиарда", "миллиардов"]),
        (1_000_000, ["миллион", "миллиона", "миллионов"]),
        (1_000, ["тысяча", "тысячи", "тысяч"]),
    ] {
        if rest >= base {
            let part = rest / base;
            words.push(russian(part, base == 1_000));
            words.push(russian_plural(part, forms).into());
            rest %= base;
        }
    }
    if rest >= 100 {
        words.push(RU_HUNDREDS[(rest / 100) as usize].into());
        rest %= 100;
    }
    if rest >= 20 {
        words.push(RU_TENS[(rest / 10) as usize].into());
        rest %= 10;
    }
    if rest != 0 {
        let word = match (feminine, rest) {
            (true, 1) => "одна",
            (true, 2) => "две",
            _ => RU_SMALL[rest as usize],
        };
        words.push(word.into());
    }
    words.join(" ")
}

fn file_words(name: &str, language: Language) -> String {
    let mut words = Vec::new();
    for fragment in name.split_inclusive(['.', '/', '\\']) {
        let punctuation = fragment
            .chars()
            .last()
            .filter(|ch| matches!(ch, '.' | '/' | '\\'));
        let part = fragment.trim_end_matches(['.', '/', '\\']);
        words.push(match language {
            Language::En => part.replace(['_', '-'], " "),
            Language::Ru => russian_word(part),
        });
        let separator = match (punctuation, language) {
            (Some('.'), Language::En) => "dot",
            (Some('.'), Language::Ru) => "точка",
            (Some(_), Language::En) => "slash",
            (Some(_), Language::Ru) => "слэш",
            (None, _) => continue,
        };
        words.push(separator.into());
    }
    words.join(" ")
}

fn russian_word(text: &str) -> String {
    const LETTERS: [&str; 26] = [
        "эй",
        "би",
        "си",
        "ди",
        "и",
        "эф",
        "джи",
        "эйч",
        "ай",
        "джей",
        "кей",
        "эл",
        "эм",
        "эн",
        "оу",
        "пи",
        "кью",
        "ар",
        "эс",
        "ти",
        "ю",
        "ви",
        "дабл ю",
        "икс",
        "уай",
        "зед",
    ];
    let common = match text.to_ascii_lowercase().as_str() {
        "readme" => "ридми",
        "build" => "билд",
        "release" => "релиз",
        "commit" => "коммит",
        "git" => "гит",
        "github" => "гитхаб",
        "codex" => "кодекс",
        "claude" => "клод",
        "linux" => "линукс",
        "windows" => "виндоус",
        "rust" => "раст",
        "json" => "джейсон",
        "yaml" => "ямл",
        "toml" => "томл",
        _ => {
            return text
                .chars()
                .filter(|ch| !matches!(ch, '_' | '-'))
                .map(|ch| {
                    if ch.is_ascii_alphabetic() {
                        LETTERS[usize::from(ch.to_ascii_lowercase() as u8 - b'a')].into()
                    } else if let Some(digit) = ch.to_digit(10) {
                        RU_SMALL[digit as usize].into()
                    } else {
                        ch.to_string()
                    }
                })
                .collect::<Vec<String>>()
                .join(" ");
        }
    };
    common.into()
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
