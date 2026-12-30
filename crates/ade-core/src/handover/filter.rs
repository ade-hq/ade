//! The handover's free-text replacements, in the order of handover.md 2.4.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::git::redact_url_userinfo;

const SECRET: &str = "[secret removed by adehq]";
const PRIVATE_KEY: &str = "[private key removed by adehq]";
pub(crate) const FILTER_MARKERS: [&str; 2] = [SECRET, PRIVATE_KEY];

static KEY_BEGIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"-----BEGIN ((?:[A-Z0-9]+ )*PRIVATE KEY)-----").unwrap());
static KEY_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"-----END ((?:[A-Z0-9]+ )*PRIVATE KEY)-----").unwrap());
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}",
        r"|(?:gh[pousr]_|github_pat_)[A-Za-z0-9_]{30,}",
        r"|(?:glpat-|xox[abprs]-|hf_)[A-Za-z0-9_-]+",
        r"|AKIA[A-Z0-9]{16}|AIza[A-Za-z0-9_-]{35}",
        r"|eyJ[A-Za-z0-9_-]*\.eyJ[A-Za-z0-9_-]*\.[A-Za-z0-9_-]+)"
    ))
    .unwrap()
});
static AUTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(bearer|basic)([ \t]+)(?:[^\s"'\x60,;<>\]\[{}()]+)"#).unwrap()
});
static NAMED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(?i)\b([\w.-]*(?:token|secret|password|passwd|api_key|apikey|api-key|private_key|access_key)[\w.-]*["']?[ \t]*[:=][ \t]*)"#,
        r#"("(?:\\.|[^"\\\r\n])*"|'(?:\\.|[^'\\\r\n])*'|[^\s"',;<>\[\]{}()\x60]+)"#
    ))
    .unwrap()
});

fn private_keys(text: &str) -> String {
    let mut output = String::new();
    let mut cursor = 0;
    // A later BEGIN supersedes an unmatched one. An unrelated END does not close it.
    let mut ends = KEY_END.captures_iter(text).peekable();
    let mut begins = KEY_BEGIN.captures_iter(text).peekable();
    while let Some(begin) = begins.next() {
        let start = begin.get(0).unwrap();
        let next = begins
            .peek()
            .map_or(text.len(), |next| next.get(0).unwrap().start());
        while let Some(end) = ends.peek().filter(|end| end.get(0).unwrap().start() < next) {
            let marker = end.get(0).unwrap();
            let closed = marker.start() >= start.end() && end[1] == begin[1];
            let end = marker.end();
            ends.next();
            if closed {
                output.push_str(&text[cursor..start.start()]);
                output.push_str(PRIVATE_KEY);
                cursor = end;
                break;
            }
        }
    }
    output.push_str(&text[cursor..]);
    output
}

/// The project memory preview drops the entire file if a credential is recognizable.
pub(crate) fn looks_sensitive(text: &str) -> bool {
    KEY_BEGIN.is_match(text) || filter(text) != text
}

pub fn filter(text: &str) -> String {
    let text = private_keys(&redact_url_userinfo(text));
    let text = TOKEN.replace_all(&text, |captures: &Captures<'_>| {
        let matched = &captures[0];
        if ["sk-ant-", "sk-proj-"].iter().any(|prefix| {
            matched
                .strip_prefix(prefix)
                .is_some_and(|value| value.len() < 20)
        }) {
            matched.to_owned()
        } else {
            SECRET.to_owned()
        }
    });
    let text = AUTH.replace_all(&text, |captures: &Captures<'_>| {
        let whole = captures.get(0).unwrap().as_str();
        let prefix = captures[1].len() + captures[2].len();
        if whole[prefix..].chars().take(16).count() == 16 {
            format!("{}{SECRET}", &whole[..prefix])
        } else {
            whole.to_owned()
        }
    });
    NAMED
        .replace_all(&text, |captures: &Captures<'_>| {
            let raw = &captures[2];
            let quoted = raw.starts_with(['"', '\'']);
            let value = if quoted { &raw[1..raw.len() - 1] } else { raw };
            if value.chars().take(8).count() < 8 || value.parse::<f64>().is_ok_and(f64::is_finite) {
                return captures[0].to_owned();
            }
            // Preserve the quoting around a replaced value.
            let quote = if quoted { &raw[..1] } else { "" };
            format!("{}{quote}{SECRET}{quote}", &captures[1])
        })
        .into_owned()
}
