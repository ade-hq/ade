//! No future times (tasks.md 3.5): text an agent types may not report a clock
//! time that has not come yet as something that happened. The word lists and
//! the rows of the contract's table live here.

use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Duration, FixedOffset, Local, NaiveDate, NaiveTime};
use regex::Regex;
use serde_json::json;

use super::TaskFault;
use crate::{
    ipc::{Caller, error},
    supervisor::timestamp,
    wire::{common::ErrorCode, requests::Request},
};

/// Words that name a time that is set.
const SCHEDULE: &[&str] = &[
    "eta",
    "due",
    "deadline",
    "expected",
    "estimated",
    "reset",
    "resets",
    "ends",
    "timer",
    "срок",
    "срока",
    "сроку",
    "сроком",
    "сроки",
    "сброс",
    "сброса",
    "сбросом",
    "сбросится",
    "ожидается",
    "ожидаем",
    "таймер",
    "таймера",
    "таймеру",
];

const COUNT_OR_LIMIT: &[&str] = &["counted", "bound", "limit", "считая", "предел", "граница"];

/// Words that only place a time. They count only when no past-event word
/// stands before them in the clause.
const RELATIVE: &[&[&str]] = &[
    &["until"],
    &["by"],
    &["before"],
    &["after"],
    &["at", "about"],
    &["around"],
    &["next"],
    &["will"],
    &["plan"],
    &["до"],
    &["к"],
    &["после"],
    &["около"],
    &["примерно"],
    &["будет"],
    &["план"],
    &["не", "раньше"],
    &["не", "позже"],
];

/// Words that claim something happened.
const PAST: &[&str] = &[
    "started",
    "sent",
    "finished",
    "done",
    "merged",
    "closed",
    "stopped",
    "passed",
    "failed",
    "ran",
    "written",
    "fired",
    "начал",
    "начала",
    "начали",
    "начат",
    "начата",
    "начато",
    "начаты",
    "начался",
    "началась",
    "началось",
    "начались",
    "отправил",
    "отправила",
    "отправили",
    "отправлен",
    "отправлена",
    "отправлено",
    "отправлены",
    "закончил",
    "закончила",
    "закончили",
    "закончен",
    "закончена",
    "закончено",
    "закончены",
    "закончился",
    "закончилась",
    "закончилось",
    "закончились",
    "готово",
    "готов",
    "готова",
    "готовы",
    "влил",
    "влила",
    "влили",
    "влит",
    "влита",
    "влито",
    "влиты",
    "закрыл",
    "закрыла",
    "закрыли",
    "закрыт",
    "закрыта",
    "закрыто",
    "закрыты",
    "закрылся",
    "закрылась",
    "закрылось",
    "остановил",
    "остановила",
    "остановили",
    "остановлен",
    "остановлена",
    "остановлено",
    "остановлены",
    "остановился",
    "остановилась",
    "остановились",
    "прошли",
    "прошел",
    "прошёл",
    "прошла",
    "прошло",
    "упал",
    "упала",
    "упали",
    "упало",
    "запустил",
    "запустила",
    "запустили",
    "запущен",
    "запущена",
    "запущено",
    "запущены",
    "запустился",
    "запустилась",
    "запустились",
];

const NEGATIONS: &[&str] = &[
    "not", "never", "isn't", "aren't", "wasn't", "weren't", "hasn't", "haven't", "hadn't",
    "didn't", "не",
];

/// What may stand between a negation and its word: `not yet merged`.
const AFTER_NEGATION: &[&str] = &["yet", "been", "ещё", "еще"];

static TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d{2}):(\d{2})(?::(\d{2}))?").expect("time pattern"));
static ZONE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?: ?(Z|UTC(?:[+-]\d{1,2}(?::\d{2})?)?)| ?\+(\d{2}(?::?\d{2})?))")
        .expect("zone pattern")
});
const MONTHS: &str = "jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec|\
                      янв|фев|мар|апр|мая|май|июн|июл|авг|сен|окт|ноя|дек";
static DATE_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)(?:(\d{{4}})-(\d{{2}})-(\d{{2}})|(\d{{2}})\.(\d{{2}})|(\d{{1,2}}) ({MONTHS})\p{{L}}*)(?:T|,? +)$"
    ))
    .expect("date pattern")
});
static DATE_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^,? +(?:(\d{{4}})-(\d{{2}})-(\d{{2}})|(\d{{2}})\.(\d{{2}})|(\d{{1,2}}) ({MONTHS})\p{{L}}*)"
    ))
    .expect("date pattern")
});
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{L}]+(?:['’][\p{L}]+)?").expect("word pattern"));
static CLAUSE_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\n;,!?|]|\.(?:\s|$)").expect("clause pattern"));
static QUOTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("«[^»\n]*»|“[^”\n]*”|\"[^\"\n]*\"|``[^\n]*?``|`[^`\n]*`").expect("quote pattern")
});
static FENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?ms)^[ \t]*(?:```.*?(?:^[ \t]*```[ \t]*$|\z)|~~~.*?(?:^[ \t]*~~~[ \t]*$|\z))")
        .expect("fence pattern")
});

/// Check a role's or session's mail text, task comment body, return summary,
/// notes and reasons. Skip owner text, task descriptions, titles, words,
/// findings and reports, which can contain logs, tables and quotes.
pub(crate) fn refuse_future(caller: &Caller, request: &Request) -> Result<(), TaskFault> {
    if matches!(caller, Caller::Owner) {
        return Ok(());
    }
    let now = Local::now().fixed_offset();
    for (pointer, text) in typed_fields(request) {
        if let Some(time) = first_future_claim(text, now) {
            let before = &text[..time.start];
            let line = before.bytes().filter(|&byte| byte == b'\n').count() + 1;
            let column = before
                .rsplit('\n')
                .next()
                .unwrap_or_default()
                .chars()
                .count()
                + 1;
            let clock = &text[time.start..time.end];
            let deadline = if time.whole == (time.start, time.end) {
                clock.to_owned()
            } else {
                time.at.format("%Y-%m-%d %H:%M:%S %:z").to_string()
            };
            return Err(error(
                ErrorCode::FutureTime,
                &format!(
                    "Future time {clock} at {pointer}, line {line}, column {column}. \
                     For a deadline, write \"Deadline {deadline}\" or \"Срок {deadline}\"."
                ),
                false,
                json!({
                    "time": timestamp(time.at.timestamp_millis()),
                    "stamp": timestamp(now.timestamp_millis()),
                    "pointer": pointer,
                    "line": line,
                    "column": column,
                }),
            ));
        }
    }
    Ok(())
}

fn typed_fields(request: &Request) -> Vec<(&'static str, &str)> {
    let mut fields = Vec::new();
    match request {
        Request::MailSend(call) => fields.push(("/args/text", call.args.text.as_str())),
        Request::TaskComment(call) => fields.push(("/args/body", call.args.body.as_str())),
        Request::TaskReturn(call) => fields.push(("/args/summary", &call.args.summary)),
        Request::TaskDispatch(call) => {
            if let Some(note) = &call.args.note {
                fields.push(("/args/note", note.as_str()));
            }
            if let Some(same_maker) = &call.args.same_maker {
                fields.push(("/args/same_maker/why", &same_maker.why));
            }
        }
        Request::AgentStart(call) => {
            if let Some(task) = &call.args.task {
                if let Some(note) = &task.note {
                    fields.push(("/args/task/note", note.as_str()));
                }
                if let Some(same_maker) = &task.same_maker {
                    fields.push(("/args/task/same_maker/why", &same_maker.why));
                }
            }
        }
        Request::TaskRecall(call) => fields.push(("/args/why", &call.args.why)),
        Request::TaskClose(call) => {
            if let Some(note) = &call.args.note {
                fields.push(("/args/note", note.as_str()));
            }
        }
        Request::TaskReopen(call) => fields.push(("/args/why", &call.args.why)),
        Request::ReviewAllowSameMaker(call) => fields.push(("/args/why", &call.args.why)),
        Request::ReviewVerifyFix(call) => {
            if let Some(why) = &call.args.why_bounded {
                fields.push(("/args/why_bounded", why.as_str()));
            }
        }
        _ => {}
    }
    fields
}

#[derive(Clone, Copy)]
struct Time {
    start: usize,
    /// Past the zone, when one follows.
    end: usize,
    /// From the date to the date: a date and its time are one clause.
    whole: (usize, usize),
    at: DateTime<FixedOffset>,
}

struct Word {
    start: usize,
    text: String,
}

/// The first time the text claims as past although it has not come. `now`
/// carries the computer's local zone.
fn first_future_claim(original: &str, now: DateTime<FixedOffset>) -> Option<Time> {
    let text = without_quotes(original);
    let times = times(&text, now);
    if times.is_empty() {
        return None;
    }
    let words: Vec<Word> = WORD
        .find_iter(&text)
        .map(|word| Word {
            start: word.start(),
            text: word.as_str().to_lowercase().replace('’', "'"),
        })
        .collect();
    let ends: Vec<usize> = CLAUSE_END
        .find_iter(&text)
        .map(|end| end.start())
        // The comma of `13 Dec, 09:00` ends nothing.
        .filter(|end| {
            !times
                .iter()
                .any(|time| (time.whole.0..time.whole.1).contains(end))
        })
        .collect();
    let stamp_minute = now.timestamp().div_euclid(60);
    for (index, time) in times.iter().enumerate() {
        let previous = index.checked_sub(1).map(|index| &times[index]);
        let anchor = previous.filter(|start| start.at.timestamp().div_euclid(60) <= stamp_minute);
        let passes = time.at.timestamp().div_euclid(60) <= stamp_minute
            || previous.is_some_and(|start| range(&text, &words, start, time))
            || announced(&words, &ends, &times, time)
            || sentence_schedule(original, &words, &ends, anchor, time);
        if !passes {
            return Some(*time);
        }
    }
    None
}

/// Quoted text and Markdown code are somebody else's claim: blank them out,
/// keeping every other byte where it was.
fn without_quotes(text: &str) -> String {
    let mut bytes = text.to_owned().into_bytes();
    let mut blank = |start: usize, end: usize| {
        for byte in &mut bytes[start..end] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };
    for found in FENCE.find_iter(text) {
        blank(found.start(), found.end());
    }
    let unfenced = String::from_utf8(bytes.clone()).expect("whole characters were blanked");
    let spans: Vec<_> = QUOTE
        .find_iter(&unfenced)
        .map(|found| (found.start(), found.end()))
        .collect();
    for (start, end) in spans {
        for byte in &mut bytes[start..end] {
            *byte = b' ';
        }
    }
    String::from_utf8(bytes).expect("whole characters were blanked")
}

fn times(text: &str, now: DateTime<FixedOffset>) -> Vec<Time> {
    let touching = |byte: Option<&u8>| byte.is_some_and(|b| b.is_ascii_digit() || *b == b':');
    let bytes = text.as_bytes();
    // Where the last time's zone ended: its digits are no time of their own.
    let mut consumed = 0;
    TIME.captures_iter(text)
        .filter_map(|found| {
            let all = found.get(0)?;
            if all.start() < consumed {
                return None;
            }
            let before = all.start().checked_sub(1).and_then(|i| bytes.get(i));
            let after = bytes.get(all.end());
            // A colon that ends a phrase, as in `at 10:40:`, is not part of the number.
            if touching(before)
                || after.is_some_and(u8::is_ascii_digit)
                || (after == Some(&b':')
                    && bytes.get(all.end() + 1).is_some_and(u8::is_ascii_digit))
            {
                return None;
            }
            let number = |i: usize| found.get(i).map_or(Some(0), |m| m.as_str().parse().ok());
            let clock = NaiveTime::from_hms_opt(number(1)?, number(2)?, number(3)?)?;
            let mut end = all.end();
            let mut zone = *now.offset();
            if let Some(found) = ZONE.captures(&text[end..]) {
                let matched = found.get(0).map_or(0, |m| m.len());
                let followed = text[end + matched..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric);
                let parsed = match (found.get(1), found.get(2)) {
                    (Some(name), _) => offset(
                        name.as_str()
                            .trim_start_matches("UTC")
                            .trim_start_matches('Z'),
                    ),
                    (_, Some(hours)) => offset(&format!("+{}", hours.as_str())),
                    _ => None,
                };
                if let (false, Some(parsed)) = (followed, parsed) {
                    zone = parsed;
                    end += matched;
                }
            }
            let local = now.with_timezone(&zone);
            let before = DATE_BEFORE.captures(&text[..all.start()]);
            let after = match before {
                Some(_) => None,
                None => DATE_AFTER.captures(&text[end..]),
            };
            let span = |found: &Option<regex::Captures<'_>>| {
                found
                    .as_ref()
                    .and_then(|found| found.get(0))
                    .map(|found| (found.start(), found.end()))
            };
            let whole = (
                span(&before).map_or(all.start(), |(start, _)| start),
                span(&after).map_or(end, |(_, last)| end + last),
            );
            let date = before
                .or(after)
                .and_then(|found| date(&found, local.date_naive()));
            consumed = end;
            let on = |date: NaiveDate| date.and_time(clock).and_local_timezone(zone).single();
            let at = match date {
                Some(date) => on(date)?,
                // The day that puts the time from 18 hours before to 6 hours after the stamp.
                None => [-1, 0, 1]
                    .into_iter()
                    .filter_map(|days| on(local.date_naive() + Duration::days(days)))
                    .find(|at| {
                        let distance = *at - local;
                        distance > Duration::hours(-18) && distance <= Duration::hours(6)
                    })?,
            };
            Some(Time {
                start: all.start(),
                end,
                whole,
                at,
            })
        })
        .collect()
}

fn offset(text: &str) -> Option<FixedOffset> {
    if text.is_empty() {
        return FixedOffset::east_opt(0);
    }
    let (sign, rest) = match text.split_at(1) {
        ("+", rest) => (1, rest),
        ("-", rest) => (-1, rest),
        _ => return None,
    };
    let digits: String = rest.chars().filter(char::is_ascii_digit).collect();
    let (hours, minutes) = if digits.len() > 2 {
        digits.split_at(digits.len() - 2)
    } else {
        (digits.as_str(), "0")
    };
    let seconds = hours.parse::<i32>().ok()? * 3600 + minutes.parse::<i32>().ok()? * 60;
    FixedOffset::east_opt(sign * seconds)
}

fn date(found: &regex::Captures<'_>, today: NaiveDate) -> Option<NaiveDate> {
    let number = |i: usize| found.get(i)?.as_str().parse::<u32>().ok();
    if let Some(year) = found.get(1) {
        return NaiveDate::from_ymd_opt(year.as_str().parse().ok()?, number(2)?, number(3)?);
    }
    let (day, month) = match found.get(6) {
        Some(_) => {
            let name = found.get(7)?.as_str().to_lowercase();
            let position = MONTHS.split('|').position(|month| month == name)? as u32;
            // English names, then Russian ones, where May has two spellings.
            let month = match position {
                0..12 => position + 1,
                12..17 => position - 11,
                _ => position - 12,
            };
            (number(6)?, month)
        }
        None => (number(4)?, number(5)?),
    };
    // Without a year, the one nearest to today.
    [-1, 0, 1]
        .into_iter()
        .filter_map(|years| NaiveDate::from_ymd_opt(today.year() + years, month, day))
        .min_by_key(|date| (*date - today).num_days().abs())
}

/// Whether `end` closes a range that `start` opens.
fn range(text: &str, words: &[Word], start: &Time, end: &Time) -> bool {
    let between = text.get(start.end..end.start).unwrap_or_default().trim();
    let said_between = words
        .iter()
        .take_while(|word| word.start < start.start)
        .any(|word| word.text == "between" || word.text == "между");
    matches!(
        between.to_lowercase().as_str(),
        "-" | "–" | "—" | ".." | "…" | "to" | "till" | "until" | "до"
    ) || (said_between && matches!(between.to_lowercase().as_str(), "and" | "и"))
}

fn past(words: &[&Word], index: usize) -> bool {
    if !PAST.contains(&words[index].text.as_str()) {
        return false;
    }
    let mut before = words[..index].iter().rev();
    let negated = match before.next() {
        Some(word) if AFTER_NEGATION.contains(&word.text.as_str()) => before
            .next()
            .is_some_and(|word| NEGATIONS.contains(&word.text.as_str())),
        Some(word) => NEGATIONS.contains(&word.text.as_str()),
        None => false,
    };
    !negated
}

fn has_past(words: &[&Word]) -> bool {
    (0..words.len()).any(|index| past(words, index))
}

/// A schedule or relative word in the time's own clause.
fn announced(words: &[Word], ends: &[usize], times: &[Time], time: &Time) -> bool {
    let clause = |at: usize| ends.partition_point(|end| *end < at);
    let own = clause(time.start);
    let words: Vec<&Word> = words
        .iter()
        .filter(|word| clause(word.start) == own)
        // Zone names belong to a time, not to the sentence.
        .filter(|word| {
            !times
                .iter()
                .any(|time| (time.start..time.end).contains(&word.start))
        })
        .collect();
    let scheduled = (0..words.len()).any(|index| {
        SCHEDULE.contains(&words[index].text.as_str())
            // `timer fired`, `deadline 10:40 passed`: the set time is over.
            && !(index + 1..words.len())
                .find(|next| !["at", "about", "around", "в"].contains(&words[*next].text.as_str()))
                .is_some_and(|next| past(&words, next))
    });
    scheduled
        || (words.iter().any(|word| word.text == "дедлайн") && !has_past(&words))
        || RELATIVE.iter().any(|phrase| {
            words
                .windows(phrase.len())
                .position(|window| {
                    window
                        .iter()
                        .zip(*phrase)
                        .all(|(word, part)| word.text == *part)
                })
                .is_some_and(|at| !(0..at).any(|index| past(&words, index)))
        })
}

/// A calculated deadline or a request for permission can cross a comma, so
/// check for past-event words in the sentence that contains the time.
fn sentence_schedule(
    text: &str,
    words: &[Word],
    ends: &[usize],
    anchor: Option<&Time>,
    time: &Time,
) -> bool {
    let sentence_end = |end: &usize| !matches!(text.as_bytes()[*end], b',' | b';');
    let at = ends.partition_point(|end| *end < time.start);
    let start = ends[..at]
        .iter()
        .rev()
        .copied()
        .find(sentence_end)
        .map_or(0, |end| end + 1);
    let end = ends[at..]
        .iter()
        .copied()
        .find(sentence_end)
        .unwrap_or(text.len());
    let first_word = words.partition_point(|word| word.start < start);
    let last_word = words.partition_point(|word| word.start < end);
    let words: Vec<&Word> = words[first_word..last_word].iter().collect();
    if has_past(&words) {
        return false;
    }

    anchor.is_some_and(|anchor| {
        anchor.start >= start
            && words
                .iter()
                .take_while(|word| word.start < anchor.whole.0)
                .any(|word| COUNT_OR_LIMIT.contains(&word.text.as_str()))
            && text
                .get(anchor.whole.1..time.whole.0)
                .is_some_and(deadline_connector)
    }) || (text.as_bytes().get(end) == Some(&b'?') && asks_to_continue(text, &words, time))
}

fn deadline_connector(between: &str) -> bool {
    let between = between.trim();
    let connector = between.strip_prefix(',').unwrap_or(between).to_lowercase();
    let words: Vec<&str> = connector.split_whitespace().collect();
    matches!(
        words.as_slice(),
        ["that", "is"] | ["so"] | ["то", "есть"] | ["значит"] | ["итого"]
    )
}

fn asks_to_continue(text: &str, words: &[&Word], time: &Time) -> bool {
    let before = words.partition_point(|word| word.start < time.whole.0);
    let [permission, continuation @ .., relation] = &words[..before] else {
        return false;
    };
    if text[relation.start..time.whole.0].trim().to_lowercase() != relation.text {
        return false;
    }

    match permission.text.as_str() {
        "may" | "can" | "could" => {
            matches!(relation.text.as_str(), "past" | "after")
                && (matches!(continuation, [.., verb] if verb.text == "continue")
                    || matches!(continuation, [.., go, on] if go.text == "go" && on.text == "on"))
        }
        "можно" => {
            matches!(relation.text.as_str(), "после" | "позже")
                && matches!(continuation, [.., verb] if matches!(verb.text.as_str(), "продолжить" | "продолжать"))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn future_claim(text: &str, now: DateTime<FixedOffset>) -> Option<DateTime<FixedOffset>> {
        first_future_claim(text, now).map(|time| time.at)
    }

    fn stamp(hour: u32, minute: u32) -> DateTime<FixedOffset> {
        FixedOffset::east_opt(2 * 3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 12, hour, minute, 30)
            .unwrap()
    }

    fn passes(text: &str) -> bool {
        future_claim(text, stamp(10, 20)).is_none()
    }

    fn check(rows: &[(&str, bool)]) {
        for (text, expected) in rows {
            assert_eq!(passes(text), *expected, "{text}");
        }
    }

    #[test]
    fn the_rows_of_the_contracts_table() {
        check(&[
            ("merged at 10:18", true),
            ("merged at 10:40", false),
            ("gate started 10:12, ETA 10:40", true),
            ("finished after 10:40", false),
            ("merged, next gate ETA 10:40", true),
            ("resets 13:00", true),
            ("13:00 reset", true),
            ("sent 08:19 UTC", true),
            ("he wrote \"done at 11:00\"", true),
            ("отправил в 10:55", false),
            ("буду к 10:55", true),
        ]);
        assert_eq!(future_claim("23:58", stamp(0, 2)), None);
    }

    #[test]
    fn every_schedule_word_announces_a_time() {
        for word in SCHEDULE {
            check(&[
                (&format!("{word} 10:40"), true),
                (&format!("10:40 {word}"), true),
            ]);
        }
        check(&[
            ("timer fired at 10:40", false),
            ("10:40 timer fired", false),
            ("deadline 10:40 passed", false),
            ("таймер прошел в 10:40", false),
            ("we merged it, ETA 10:40", true),
        ]);
    }

    #[test]
    fn every_relative_word_counts_only_without_a_past_event_before_it() {
        for phrase in RELATIVE {
            let phrase = phrase.join(" ");
            check(&[
                (&format!("{phrase} 10:40"), true),
                (&format!("merged {phrase} 10:40"), false),
                (&format!("закончил {phrase} 10:40"), false),
            ]);
        }
        check(&[("at 10:40", false), ("meet at 10:40", false)]);
    }

    #[test]
    fn every_past_event_word_and_its_negation() {
        for word in PAST {
            check(&[
                (&format!("{word} by 10:40"), false),
                (&format!("not {word} by 10:40"), true),
                (&format!("не {word} до 10:40"), true),
            ]);
        }
        check(&[
            ("not yet merged, after 10:40", true),
            ("not yet merged until 10:40", true),
            ("ещё не закончил до 10:40", true),
            ("hasn't finished by 10:40", true),
        ]);
    }

    #[test]
    fn dates_in_three_forms_and_zones() {
        check(&[
            ("merged 2026-12-11 23:00", true),
            ("merged 2026-12-13 09:00", false),
            ("merged 2026-12-11T23:00:00Z", true),
            ("merged 11.12 23:00", true),
            ("merged 13.12 09:00", false),
            ("merged 11 Dec 23:00", true),
            ("merged 13 Dec, 09:00", false),
            ("merged 23:00 11 Dec", true),
            ("влил 11 декабря 23:00", true),
            ("влил 13 декабря 09:00", false),
            ("merged 10:19 +02", true),
            ("merged 10:19 +01:00", false),
            ("merged 10:19 UTC+2", true),
            ("merged 08:40 Z", false),
            ("merged 08:40Z", false),
            // Ahead of the stamp by the clock but yesterday by the 18 hour window.
            ("merged 17:00", true),
            ("merged 16:00", false),
        ]);
    }

    #[test]
    fn a_date_and_its_time_are_one_clause() {
        check(&[
            ("ETA 13 Dec, 09:00", true),
            ("ETA 13.12, 09:00", true),
            ("due 2026-12-13, 09:00", true),
            ("13 Dec, 09:00 reset", true),
            ("09:00, 13 Dec expected", true),
            ("будет 13 декабря, 09:00", true),
            ("merged 13 Dec, 09:00", false),
            // A comma outside the date and time still ends the clause.
            ("ETA, 13 Dec 09:00", false),
        ]);
    }

    #[test]
    fn a_zones_digits_are_not_read_as_a_time() {
        for (text, expected) in [
            ("sent 00:10 +02:00", true),
            ("sent 22:10 UTC+00:00", true),
            ("sent 23:50 +02:00", true),
            ("sent 00:40 +02:00", false),
        ] {
            assert_eq!(
                future_claim(text, stamp(0, 20)).is_none(),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn ranges_quotes_code_and_other_numbers() {
        check(&[
            ("the window 10:00-10:40", true),
            ("с 10:00 до 10:40", true),
            ("between 10:00 and 10:40", true),
            ("10:40-10:50", false),
            ("ran 10:00 and 10:40", false),
            ("«сделал в 11:00»", true),
            ("“done at 11:00”", true),
            ("log `done at 11:00` above", true),
            ("```\ndone at 11:00\n```\nsee it", true),
            ("```\nx\n```\ndone at 11:00", false),
            ("ratio 1:40, address ::1, code 110:400", true),
            ("done at 24:10", true),
            ("done at 11:00: see below", false),
        ]);
    }

    #[test]
    fn the_trial_deadline_letters_pass() {
        let counted = "Counted from your card at 13:24 that is 15:24.";
        let permission = "May part A go on past 15:24 to the recorded merge?";
        let bound = "The bound is now three hours from the card at 13:24, so 16:24, for all of it.";
        for (text, received) in [
            (counted, stamp(15, 4)),
            (permission, stamp(15, 4)),
            (bound, stamp(15, 7)),
        ] {
            assert!(future_claim(text, received).is_none(), "{text}");
        }
        let letter = format!("{counted}\n{permission}");
        assert!(future_claim(&letter, stamp(15, 4)).is_none());
    }

    #[test]
    fn a_derived_deadline_uses_the_passed_clock_and_its_sentence() {
        let received = stamp(15, 7);
        for text in [
            "Limit from 13:24, so 16:24.",
            "Считая от 13:24, то есть 16:24.",
            "Предел от 13:24, значит 16:24.",
            "Граница от 13:24, итого 16:24.",
            "It passed. Limit from 13:24, so 16:24.",
            "Дедлайн 16:24.",
        ] {
            assert!(future_claim(text, received).is_none(), "{text}");
        }
        for text in [
            "16:24",
            "Finished at 16:24",
            "Merged at 13:24, so 16:24",
            "13:24, so 16:24",
            "13:24, итого 16:24",
            "Влил в 13:24, значит 16:24",
            "Bound from 13:24, so 16:24, it passed.",
            "Bound from 13:24. So 16:24.",
            "Bound from 13:24, therefore 16:24.",
            "Bound from 13:24, and so 16:24.",
            "Bound from 13:24 \"log\", so 16:24.",
            "Дедлайн 16:24 прошёл",
            "Влил в 16:24 дедлайн",
            "Влил в 16:24, дедлайн 16:24.",
        ] {
            assert!(future_claim(text, received).is_some(), "{text}");
        }
        assert_eq!(
            future_claim("Bound from 13:24, so 16:24, 16:29.", received),
            Some(stamp(16, 29) - Duration::seconds(30))
        );
        assert_eq!(
            future_claim("Bound from 15:20, so 16:24.", received),
            Some(stamp(15, 20) - Duration::seconds(30))
        );
        assert_eq!(
            future_claim("The deadline bound is 15:20, so 16:24.", received),
            Some(stamp(16, 24) - Duration::seconds(30))
        );
        assert_eq!(
            future_claim("Limit from 13:24, so 16:24. Finished at 16:29.", received),
            Some(stamp(16, 29) - Duration::seconds(30))
        );
    }

    #[test]
    fn permission_to_continue_past_a_time_is_a_question() {
        let received = stamp(15, 4);
        for text in [
            "May we continue past 15:24?",
            "Можно ли продолжить позже 15:24?",
            "Можно продолжать после 15:24?",
        ] {
            assert!(future_claim(text, received).is_none(), "{text}");
        }
        for text in [
            "May part A have finished past 15:24?",
            "May we continue past 15:24, it finished?",
            "May we continue past 15:24.",
            "Можно ли продолжить позже 15:24, он закончил?",
            "Продолжать позже 15:24.",
        ] {
            assert!(future_claim(text, received).is_some(), "{text}");
        }
    }

    #[test]
    fn the_refused_time_is_the_claimed_moment() {
        assert_eq!(
            future_claim("merged at 10:40", stamp(10, 20))
                .unwrap()
                .to_rfc3339(),
            "2026-12-12T10:40:00+02:00"
        );
    }
}
