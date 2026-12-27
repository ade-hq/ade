// Probe diagnostic only. Data fields in the session records are never printed.
impl Drop for Bench {
    fn drop(&mut self) {
        if !thread::panicking() {
            return;
        }
        let mut pending = vec![self.home.join("sessions")];
        let mut files = Vec::new();
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "jsonl") {
                    let time = entry.metadata().ok().and_then(|info| info.modified().ok());
                    files.push((time, path));
                }
            }
        }
        files.sort_unstable();
        eprintln!("Codex session records: {}", files.len());
        for (number, (_, path)) in files.iter().rev().take(3).enumerate() {
            let Ok(text) = fs::read_to_string(path) else {
                eprintln!("Codex record {} could not be read", number + 1);
                continue;
            };
            let lines: Vec<_> = text.lines().collect();
            eprintln!("Codex record {}, {} rows:", number + 1, lines.len());
            for line in &lines[lines.len().saturating_sub(8)..] {
                let Ok(entry) = serde_json::from_str::<Value>(line) else {
                    eprintln!("  incomplete row");
                    continue;
                };
                let kind = |value: &Value| match value.as_str() {
                    Some("session_meta") => "session_meta",
                    Some("turn_context") => "turn_context",
                    Some("response_item") => "response_item",
                    Some("event_msg") => "event_msg",
                    Some("message") => "message",
                    Some("task_started") => "task_started",
                    Some("task_complete") => "task_complete",
                    Some("turn_aborted") => "turn_aborted",
                    Some("agent_message") => "agent_message",
                    Some("user_message") => "user_message",
                    Some("token_count") => "token_count",
                    Some("hook_started") => "hook_started",
                    Some("hook_completed") => "hook_completed",
                    Some("error") => "error",
                    Some(_) => "other",
                    None => "absent",
                };
                eprintln!("  {} {}", kind(&entry["type"]), kind(&entry["payload"]["type"]));
            }
        }
    }
}
