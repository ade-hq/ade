use std::{collections::VecDeque, io, time::Instant};

use crate::{
    claude::Generation,
    dialogue::{self, ReadError, ReadOptions},
    wire::agents::{
        AdapterHandoverTranscriptDetail as Detail, AdapterHandoverUnavailable as Unavailable,
        DialogueItem, DialogueReadArgs, DialogueReadResult, DialogueRole, DialogueUnavailable,
    },
};

use super::{FILE_LIMIT, filter};

fn read_page(
    generation: &Generation,
    before: Option<u64>,
    after: Option<u64>,
    deadline: Instant,
) -> Result<DialogueReadResult, Unavailable> {
    let result = dialogue::read_with(
        generation,
        &DialogueReadArgs {
            terminal_id: String::new(),
            before,
            after,
            limit: Some(if after.is_some() { 1 } else { 48 }),
        },
        ReadOptions {
            senders: None,
            filter: Some(filter),
            message_chars: after.map(|_| usize::MAX),
            deadline: Some(deadline),
            nofollow: false,
            // The next agent sees where pasted text begins and ends: it may hold
            // instructions that the person did not write.
            unwrap_pastes: false,
        },
    )
    .map_err(|error| match error {
        ReadError::Io(error) if error.kind() == io::ErrorKind::TimedOut => Unavailable::Timeout,
        _ => Unavailable::FileUnreadable,
    })?;
    match result.reason {
        Some(reason) => Err(match reason {
            DialogueUnavailable::SessionPending => Unavailable::SessionPending,
            DialogueUnavailable::SessionUnverified => Unavailable::SessionUnverified,
            DialogueUnavailable::UnsupportedClient => Unavailable::UnsupportedClient,
            DialogueUnavailable::FileMissing => Unavailable::FileMissing,
            DialogueUnavailable::FileUnreadable => Unavailable::FileUnreadable,
        }),
        None => Ok(result),
    }
}

pub(super) fn first_message(
    generation: &Generation,
    deadline: Instant,
) -> Result<Option<String>, Unavailable> {
    let mut offset = 0;
    loop {
        let page = read_page(generation, None, Some(offset), deadline)?;
        for item in page.items.into_iter().flatten() {
            if let DialogueItem::Message {
                role: DialogueRole::User,
                text,
                ..
            } = item
            {
                let pack_prompt = text.starts_with("adehq handed the role ")
                    && text.contains(".adehq/handover/")
                    && text.contains("/handover.md.");
                return Ok((!pack_prompt && !note_request(&text)).then_some(text));
            }
        }
        match page
            .end
            .filter(|end| *end > offset && page.more == Some(true))
        {
            Some(end) => offset = end,
            None => return Ok(None),
        }
    }
}

fn note_request(text: &str) -> bool {
    text.starts_with("[adehq handover ")
}

fn cut_item(text: &str, limit: usize) -> (String, bool) {
    if let Some((end, _)) = text.char_indices().nth(limit) {
        // Use the earlier limit as a character count, including the marker.
        let marker = format!("\n[cut by adehq: {} more bytes]", text.len() - end);
        let keep = limit.saturating_sub(marker.chars().count());
        let bound = text.char_indices().nth(keep).map_or(end, |(at, _)| at);
        let omitted = text.len() - bound;
        (
            format!("{}\n[cut by adehq: {omitted} more bytes]", &text[..bound]),
            true,
        )
    } else {
        (text.to_owned(), false)
    }
}

#[derive(Default)]
struct Turn {
    items: Vec<String>,
    tool_results_left_out: u64,
    cut: bool,
}

impl Turn {
    fn add(&mut self, item: DialogueItem) {
        const MAX_ITEMS: usize = 40;
        let (label, text, max) = match item {
            DialogueItem::Message { role, text, .. } => (
                if role == DialogueRole::User {
                    "User"
                } else {
                    "Agent"
                },
                text,
                4_000,
            ),
            DialogueItem::ToolCall { name, summary, .. } => {
                ("Tool", format!("{name} {summary}"), 512)
            }
            DialogueItem::ToolResult {
                text,
                is_error: true,
                ..
            } => ("Failed tool result", text, 500),
            DialogueItem::ToolResult { .. } => {
                self.tool_results_left_out += 1;
                return;
            }
            DialogueItem::Error { text, .. } => ("Error", text, 500),
            // The record keeps what came before it, and the excerpt reads that.
            DialogueItem::Compaction { .. } => return,
            // The client's own note: nobody's words, and no turn of the person's.
            DialogueItem::Notice { .. } => return,
        };
        if self.items.len() >= MAX_ITEMS {
            return;
        }
        let (text, cut) = cut_item(&text, max);
        self.cut |= cut;
        self.items.push(format!("{label}: {text}\n"));
    }
}

pub(super) fn excerpt(
    generation: &Generation,
    interrupted: bool,
    deadline: Instant,
) -> Result<(String, Detail, bool), Unavailable> {
    let mut turns: VecDeque<Turn> = VecDeque::new();
    let mut current = Turn::default();
    let (mut cursor, mut count) = (None, 0);
    // Buffer a turn until its user message tells us whether it was ADE's note request.
    'pages: loop {
        let page = read_page(generation, cursor, None, deadline)?;
        for item in page.items.into_iter().flatten().rev() {
            match &item {
                DialogueItem::Message {
                    role: DialogueRole::User,
                    text,
                    ..
                } if note_request(text) => {
                    current = Turn::default();
                }
                DialogueItem::Message {
                    role: DialogueRole::User,
                    ..
                } => {
                    current.add(item);
                    count += current.items.len();
                    turns.push_front(std::mem::take(&mut current));
                    if count >= 40 || turns.len() == 6 {
                        break 'pages;
                    }
                }
                _ => current.add(item),
            }
        }
        cursor = page.start.filter(|start| *start > 0);
        if cursor.is_none() {
            if !current.items.is_empty() {
                turns.push_front(current);
            }
            break;
        }
    }
    let results = turns.iter().map(|turn| turn.tool_results_left_out).sum();
    let count: usize = turns.iter().map(|turn| turn.items.len()).sum();
    let mut cut = turns.iter().any(|turn| turn.cut);
    let mut lines: VecDeque<_> = turns
        .into_iter()
        .enumerate()
        .flat_map(|(index, turn)| turn.items.into_iter().rev().map(move |line| (index, line)))
        .skip(count.saturating_sub(40))
        .collect();
    let interruption = if interrupted {
        "The stop interrupted this turn here.\n"
    } else {
        ""
    };
    let mut bytes = lines.iter().map(|(_, line)| line.len()).sum::<usize>() + interruption.len();
    let mut omitted = 0;
    let mut marker = String::new();
    while bytes + marker.len() > FILE_LIMIT {
        let Some((_, line)) = lines.pop_front() else {
            break;
        };
        bytes -= line.len();
        omitted += line.len();
        marker = format!("[cut by adehq: {omitted} more bytes]");
        cut = true;
    }
    let detail = Detail {
        turns: lines
            .front()
            .zip(lines.back())
            .map_or(0, |((first, _), (last, _))| (last - first + 1) as u64),
        items: lines.len() as u64,
        tool_results_left_out: results,
    };
    let mut text = String::with_capacity(bytes + marker.len());
    for (_, line) in lines {
        text.push_str(&line);
    }
    text.push_str(interruption);
    text.push_str(&marker);
    Ok((text, detail, cut))
}
