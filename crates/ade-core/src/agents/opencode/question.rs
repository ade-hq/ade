//! What an open request of OpenCode asks, and what the person can answer to it from the page
//! (docs/contracts/waiting.md 6).

use std::io;

use serde_json::{Value, json};

use super::{server::Endpoint, valid_id};
use crate::wire::agents::{AgentQuestion, AgentQuestionChoice, AgentQuestionKind};

/// Bounds of the wire: for the text, and for all that stands on the buttons together.
const MAX_TEXT: usize = 16_384;
const MAX_CHOICES: usize = 16;
const MAX_TOOL: usize = 200;

/// The open question of a tab. It can hold a command or a file's content, so it stays in memory
/// and has no `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Question {
    /// OpenCode's own id of the request.
    pub id: String,
    session: String,
    kind: AgentQuestionKind,
    tool: Option<String>,
    text: String,
    cut: bool,
    others: u64,
    /// Each with what OpenCode is sent for it.
    choices: Vec<(AgentQuestionChoice, Value)>,
    /// The call was not to be had, and the next look asks for it again.
    unread: bool,
}

/// One answer on its way to OpenCode.
pub(super) struct Reply {
    pub id: String,
    pub route: String,
    pub body: Value,
}

/// What came of an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answered {
    Taken,
    /// The request is settled already: by the person at the computer, or by the agent.
    Gone,
    /// The server refused it for another reason.
    Refused,
    /// The server said nothing in time, and may still have taken it.
    Silent,
}

/// Why an answer is not sent at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotSent {
    /// Another question is open, or none, or an answer to this one is on its way.
    Gone,
    NoSuchChoice,
}

/// An id that OpenCode gave out, and that is one part of a route as it stands.
fn plain(id: &str) -> bool {
    (1..=200).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// The start of a text that the wire has room for, and whether that is not all of it.
fn shortened(mut text: String) -> (String, bool) {
    if text.len() <= MAX_TEXT {
        return (text, false);
    }
    text.truncate(text.floor_char_boundary(MAX_TEXT));
    (text, true)
}

fn same_message(request: &Value, other: &Value) -> bool {
    request["sessionID"] == other["sessionID"]
        && request["source"]["messageID"] == other["source"]["messageID"]
}

/// What the request names, and then what else the call was given. A read names its file in both,
/// and the page has room for a few lines.
fn whole_call(named: &[&str], mut input: Value) -> Option<String> {
    let fields = input.as_object_mut()?;
    for name in named {
        let same = fields
            .iter()
            .find(|(_, value)| value.as_str() == Some(*name));
        if let Some(field) = same.map(|(field, _)| field.clone()) {
            fields.remove(&field);
        }
    }
    let names = named.join("\n");
    if fields.is_empty() && !names.is_empty() {
        return Some(names);
    }
    let rest = serde_json::to_string_pretty(&input).ok()?;
    Some(if names.is_empty() {
        rest
    } else {
        format!("{names}\n\n{rest}")
    })
}

/// What the call was given, once the client's own record of it has that.
async fn input(endpoint: &Endpoint, request: &Value) -> io::Result<Value> {
    let source = &request["source"];
    let (Some(session), Some(message), Some(call)) = (
        request["sessionID"].as_str().filter(|id| valid_id(id)),
        source["messageID"].as_str().filter(|id| plain(id)),
        source["id"].as_str(),
    ) else {
        return Ok(Value::Null);
    };
    let message = endpoint.message(session, message).await?;
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|part| part["type"] == "tool" && part["id"] == call)
        .map(|part| part["state"]["input"].clone())
        .filter(Value::is_object)
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// The question of one open request. `open` are all requests for permission, `had` is what an
/// earlier look made of the open question: a call is read once.
pub(super) async fn read(
    endpoint: &Endpoint,
    request: &Value,
    form: bool,
    open: &[Value],
    had: Option<Question>,
) -> Option<Question> {
    if form {
        return Question::form(request);
    }
    let id = request["id"].as_str()?;
    if let Some(had) = had.filter(|had| had.id == id && !had.unread) {
        return Some(Question {
            others: Question::others(request, open),
            ..had
        });
    }
    Question::permission(request, open, input(endpoint, request).await)
}

impl Question {
    /// How many more requests OpenCode closes with a refusal of this one.
    fn others(request: &Value, open: &[Value]) -> u64 {
        let others = open
            .iter()
            .filter(|other| other["id"] != request["id"] && same_message(request, other));
        others.count() as u64
    }

    fn permission(request: &Value, open: &[Value], input: io::Result<Value>) -> Option<Self> {
        let id = request["id"].as_str()?.to_owned();
        let session = request["sessionID"].as_str()?.to_owned();
        let tool = request["action"]
            .as_str()
            .filter(|action| action.len() <= MAX_TOOL);
        // OpenCode names only the parts of a command that its rules look at.
        let named: Vec<_> = request["resources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let unread = input.is_err();
        let whole = match input {
            Ok(Value::Null) | Err(_) => None,
            Ok(input) if tool == Some("shell") => input["command"].as_str().map(str::to_owned),
            Ok(input) => whole_call(&named, input),
        };
        let answers = whole.is_some() && tool.is_some() && valid_id(&session) && plain(&id);
        let (text, cut) = shortened(whole.unwrap_or_else(|| named.join("\n")));
        let choices: Vec<_> = if answers && !cut {
            ["once", "reject"]
                .map(|decision| {
                    let choice = AgentQuestionChoice {
                        id: decision.into(),
                        label: None,
                        detail: None,
                    };
                    (choice, json!({"decision": decision}))
                })
                .into()
        } else {
            Vec::new()
        };
        Some(Self {
            others: Self::others(request, open),
            id,
            session,
            kind: AgentQuestionKind::Permission,
            tool: tool.map(str::to_owned),
            text,
            cut,
            choices,
            unread,
        })
    }

    fn form(request: &Value) -> Option<Self> {
        let id = request["id"].as_str()?.to_owned();
        let session = request["sessionID"].as_str()?.to_owned();
        let fields = request["fields"].as_array().map_or(&[][..], Vec::as_slice);
        let asked: Vec<_> = fields
            .iter()
            .filter_map(|field| field["description"].as_str().or(field["title"].as_str()))
            .collect();
        let text = if asked.is_empty() {
            request["title"].as_str().unwrap_or_default().to_owned()
        } else {
            asked.join("\n")
        };
        let (text, cut) = shortened(text);
        // OpenCode's own forms and those of an MCP server are answered in the terminal.
        let choices = match fields {
            [field]
                if request["metadata"]["kind"] == "question"
                    && !cut
                    && valid_id(&session)
                    && plain(&id) =>
            {
                Self::options(field).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        Some(Self {
            id,
            session,
            kind: AgentQuestionKind::Question,
            tool: None,
            text,
            cut,
            others: 0,
            choices,
            unread: false,
        })
    }

    /// One button for each option of a question with one answer. `None`: they do not all fit.
    fn options(field: &Value) -> Option<Vec<(AgentQuestionChoice, Value)>> {
        let key = field["key"].as_str()?;
        let options = field["options"]
            .as_array()
            .filter(|options| field["type"] == "string" && options.len() <= MAX_CHOICES)?;
        let mut room = MAX_TEXT;
        let mut choices = Vec::new();
        for (index, option) in options.iter().enumerate() {
            let value = option["value"].as_str()?;
            let label = option["label"].as_str().unwrap_or(value);
            let detail = option["description"]
                .as_str()
                .filter(|text| !text.is_empty());
            room = room.checked_sub(label.len() + detail.map_or(0, str::len))?;
            let choice = AgentQuestionChoice {
                id: format!("option_{}", index + 1),
                label: Some(label.to_owned()),
                detail: detail.map(str::to_owned),
            };
            choices.push((choice, json!({"answer": {key: value}})));
        }
        Some(choices)
    }

    /// What the page is shown, under the id of the tab's wait.
    pub(crate) fn shown(self, id: String) -> AgentQuestion {
        AgentQuestion {
            id,
            kind: self.kind,
            tool: self.tool,
            text: self.text,
            cut: self.cut,
            others: self.others,
            choices: self.choices.into_iter().map(|(choice, _)| choice).collect(),
        }
    }

    pub(super) fn reply(&self, choice: &str) -> Option<Reply> {
        let (_, body) = self.choices.iter().find(|(shown, _)| shown.id == choice)?;
        let kind = match self.kind {
            AgentQuestionKind::Permission => "permission",
            AgentQuestionKind::Question => "form",
        };
        Some(Reply {
            id: self.id.clone(),
            route: format!("/api/session/{}/{kind}/{}/reply", self.session, self.id),
            body: body.clone(),
        })
    }
}

#[cfg(test)]
#[path = "question_tests.rs"]
mod tests;
