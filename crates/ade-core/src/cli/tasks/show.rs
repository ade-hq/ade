//! What `ade task show` prints around a task (strictness.md 5 and 6): first what was left out, of
//! this task and of those below it, and last the person's own words, from the first task above.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::super::{Client, Failure, output::items};
use crate::strictness::text::NOT_DONE;

pub(super) struct Around {
    pub left_out: Vec<String>,
    pub words: Vec<String>,
}

pub(super) async fn around(client: &mut Client<'_>, task: &Value) -> Result<Around, Failure> {
    let mut left_out = Vec::new();
    let mut below = below(client, task).await?;
    below.reverse();
    for part in &below {
        let key = part["key"].as_str().unwrap_or_default();
        left_out.extend(of(part).into_iter().map(|line| format!("{line} ({key})")));
    }
    let own = of(task);
    // "Nothing" would contradict the parts.
    if own.is_empty() && left_out.is_empty() && task["not_done"]["items"].is_array() {
        left_out.push(format!("{NOT_DONE}nothing"));
    }
    left_out.splice(0..0, own);

    let mut words = Vec::new();
    for task in above(client, task).await? {
        let key = task["key"].as_str().unwrap_or_default();
        for entry in items(&task, "words") {
            let origin: Vec<_> = ["said_at", "source"]
                .into_iter()
                .filter_map(|field| entry[field].as_str())
                .collect();
            let origin = match origin.as_slice() {
                [] => String::new(),
                origin => format!(" ({})", origin.join(", ")),
            };
            words.push(format!(
                "The person's own words for {key}{origin}:\n{}",
                entry["text"].as_str().unwrap_or_default()
            ));
        }
    }
    Ok(Around { left_out, words })
}

fn of(task: &Value) -> Vec<String> {
    let listed = &task["not_done"];
    if listed.is_object() && listed["items"].is_null() {
        return vec![format!("{NOT_DONE}the return did not say")];
    }
    items(listed, "items")
        .filter_map(Value::as_str)
        .map(|item| format!("{NOT_DONE}{item}"))
        .collect()
}

/// Newest first, in each part of the order.
async fn below(client: &mut Client<'_>, task: &Value) -> Result<Vec<Value>, Failure> {
    let mut found = Vec::new();
    let mut met = HashSet::from([id(task, "id")]);
    let mut open = vec![id(task, "id")];
    while let Some(Some(parent)) = open.pop() {
        let mut query = json!({"project_id":task["project_id"], "parent_id":parent, "state":"all"});
        loop {
            let page = client.call("task.list", query.clone()).await?;
            for part in items(&page, "tasks") {
                if met.insert(id(part, "id")) {
                    open.push(id(part, "id"));
                    found.push(part.clone());
                }
            }
            if page["next"].is_null() {
                break;
            }
            query["before"] = page["next"].clone();
        }
    }
    Ok(found)
}

/// The task and every one above it, the first one first.
async fn above(client: &mut Client<'_>, task: &Value) -> Result<Vec<Value>, Failure> {
    let mut chain = vec![task.clone()];
    let mut met = HashSet::from([id(task, "id")]);
    let mut link = id(task, "parent_id");
    while link.is_some() && met.insert(link.clone()) {
        let mut parent = client
            .call("task.get", json!({"task":{"task_id":link}}))
            .await?;
        link = id(&parent["task"], "parent_id");
        chain.push(parent["task"].take());
    }
    chain.reverse();
    Ok(chain)
}

fn id(task: &Value, field: &str) -> Option<String> {
    task[field].as_str().map(str::to_owned)
}
