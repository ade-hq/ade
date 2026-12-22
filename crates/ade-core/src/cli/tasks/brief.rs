use std::{collections::BTreeMap, fmt};

use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use serde_json::value::RawValue;

use super::Failure;

const BRIEF_LIMIT: usize = 64 * 1024;

pub(super) fn render_brief(bytes: &[u8]) -> Result<String, Failure> {
    let input = std::str::from_utf8(bytes).map_err(|_| invalid("brief", "must be UTF-8"))?;
    let mut fields: Fields<'_> = serde_json::from_str(input)
        .map_err(|_| invalid("brief", "expected one valid JSON object"))?;

    let task = fields.text("task")?;
    let kind = fields.text("kind")?;
    if !matches!(
        kind.as_str(),
        "implementation" | "critical" | "design" | "research" | "routine"
    ) {
        return Err(invalid(
            "kind",
            "must be implementation, critical, design, research or routine",
        ));
    }
    let purpose = fields.text("purpose")?;
    let review = match purpose.as_str() {
        "work" => false,
        "review" => true,
        _ => return Err(invalid("purpose", "must be work or review")),
    };
    let read_only = fields.boolean("read_only")?;
    let commit = fields.boolean("commit")?;
    if (kind == "research" || review) && !read_only {
        return Err(invalid("read_only", "must be true for research and review"));
    }
    if read_only && commit {
        return Err(invalid("commit", "must be false when read_only is true"));
    }

    let mut rendered = String::new();
    line(&mut rendered, "task", &task);
    line(&mut rendered, "kind", &kind);
    line(&mut rendered, "purpose", &purpose);
    line(
        &mut rendered,
        "read_only",
        if read_only { "true" } else { "false" },
    );
    line(
        &mut rendered,
        "commit",
        if commit { "true" } else { "false" },
    );
    for key in ["branch", "base", "destination"] {
        line(&mut rendered, key, &fields.text(key)?);
    }
    if review {
        let id = fields.text("report_id")?;
        let digest = fields.text("report_sha256")?;
        if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid(
                "report_sha256",
                "must contain exactly 64 hexadecimal digits",
            ));
        }
        line(&mut rendered, "report_id", &id);
        line(&mut rendered, "report_sha256", &digest);
    } else {
        for key in ["report_id", "report_sha256"] {
            if fields.0.contains_key(key) {
                return Err(invalid(key, "is only allowed for review"));
            }
        }
    }
    for key in ["base_rules", "area_rules", "request", "scope", "acceptance"] {
        line(&mut rendered, key, &fields.text(key)?);
    }
    if !fields.0.is_empty() {
        return Err(invalid("brief", "contains an unknown field"));
    }
    if rendered.len() > BRIEF_LIMIT {
        return Err(invalid("brief", "rendered output exceeds 65536 bytes"));
    }
    Ok(rendered)
}

fn invalid(key: &str, reason: &str) -> Failure {
    Failure::usage(format!("{key}: {reason}"))
}

fn line(output: &mut String, key: &str, value: &str) {
    output.push_str(key);
    output.push_str(": ");
    output.push_str(value);
    output.push('\n');
}

// Raw values keep JSON diagnostics from exposing input. A None entry marks a duplicate.
struct Fields<'a>(BTreeMap<String, Option<&'a RawValue>>);

impl<'a> Fields<'a> {
    fn take(&mut self, key: &str) -> Result<&'a RawValue, Failure> {
        match self.0.remove(key) {
            Some(Some(value)) => Ok(value),
            Some(None) => Err(invalid(key, "duplicate field")),
            None => Err(invalid(key, "required field is missing")),
        }
    }

    fn text(&mut self, key: &str) -> Result<String, Failure> {
        let value: String = serde_json::from_str(self.take(key)?.get())
            .map_err(|_| invalid(key, "must be a JSON string"))?;
        if value.contains('\0') {
            return Err(invalid(key, "must not contain NUL"));
        }
        if value.trim().is_empty() {
            return Err(invalid(key, "must not be blank"));
        }
        Ok(value)
    }

    fn boolean(&mut self, key: &str) -> Result<bool, Failure> {
        serde_json::from_str(self.take(key)?.get())
            .map_err(|_| invalid(key, "must be a JSON boolean"))
    }
}

impl<'de> Deserialize<'de> for Fields<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;

        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = Fields<'de>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut fields = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, &'de RawValue>()? {
                    fields
                        .entry(key)
                        .and_modify(|entry| *entry = None)
                        .or_insert(Some(value));
                }
                Ok(Fields(fields))
            }
        }

        deserializer.deserialize_map(ObjectVisitor)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::render_brief;

    const WORK: &str = r#"{
        "request": "  Café / Cafe\u0301\r\n\t次の行\n ",
        "base_rules": "Record observations.",
        "task": "GARDEN-4",
        "read_only": false,
        "acceptance": "The labels match the seed packets.",
        "purpose": "work",
        "scope": "The herb beds.",
        "commit": true,
        "base": "trunk",
        "destination": " notes/labels.txt ",
        "branch": "garden/labels",
        "kind": "implementation",
        "area_rules": "Use the plant names from the packets."
    }"#;
    const WORK_OUTPUT: &str = concat!(
        "task: GARDEN-4\n",
        "kind: implementation\n",
        "purpose: work\n",
        "read_only: false\n",
        "commit: true\n",
        "branch: garden/labels\n",
        "base: trunk\n",
        "destination:  notes/labels.txt \n",
        "base_rules: Record observations.\n",
        "area_rules: Use the plant names from the packets.\n",
        "request:   Café / Cafe\u{0301}\r\n\t次の行\n \n",
        "scope: The herb beds.\n",
        "acceptance: The labels match the seed packets.\n",
    );

    fn work() -> Value {
        serde_json::from_str(WORK).expect("synthetic work brief")
    }

    #[test]
    fn offline_lint_validates_the_named_file_without_a_core() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample brief.json");
        let lint = || {
            crate::cli::run(
                vec![
                    "task".into(),
                    "brief".into(),
                    "lint".into(),
                    "--file".into(),
                    file.as_os_str().to_owned(),
                ],
                false,
            )
        };
        std::fs::write(&file, WORK).unwrap();
        assert_eq!(
            lint().unwrap_or_else(|failure| panic!("{}", failure.error.message)),
            std::process::ExitCode::SUCCESS
        );
        let mut invalid = work();
        invalid["read_only"] = json!(true);
        std::fs::write(&file, invalid.to_string()).unwrap();
        let failure = lint().expect_err("a read-only brief cannot request a commit");
        assert_eq!(failure.exit, 2);
        assert_eq!(
            failure.error.message,
            "commit: must be false when read_only is true"
        );
    }

    fn render(input: &[u8]) -> String {
        render_brief(input).unwrap_or_else(|failure| panic!("{}", failure.error.message))
    }

    fn assert_failure(input: &[u8], message: &str) {
        let failure = render_brief(input).expect_err("invalid brief");
        assert_eq!(failure.exit, 2);
        assert_eq!(failure.error.message, message);
    }

    #[test]
    fn work_renders_in_fixed_order_with_literal_text() {
        assert_eq!(render(WORK.as_bytes()), WORK_OUTPUT);
        assert_eq!(render(work().to_string().as_bytes()), WORK_OUTPUT);
    }

    #[test]
    fn research_is_read_only_and_cannot_commit() {
        let mut input = work();
        input["kind"] = json!("research");
        input["commit"] = json!(false);
        assert_failure(
            input.to_string().as_bytes(),
            "read_only: must be true for research and review",
        );
        input["read_only"] = json!(true);
        let expected = WORK_OUTPUT
            .replace("kind: implementation\n", "kind: research\n")
            .replace(
                "read_only: false\ncommit: true\n",
                "read_only: true\ncommit: false\n",
            );
        assert_eq!(render(input.to_string().as_bytes()), expected);
        input["commit"] = json!(true);
        assert_failure(
            input.to_string().as_bytes(),
            "commit: must be false when read_only is true",
        );
    }

    #[test]
    fn review_renders_exact_subject_and_requires_both_parts() {
        let mut input = work();
        input["purpose"] = json!("review");
        input["commit"] = json!(false);
        let digest = "aB0123456789cDef".repeat(4);
        input["report_id"] = json!(" labels/v2 ");
        input["report_sha256"] = json!(digest);
        assert_failure(
            input.to_string().as_bytes(),
            "read_only: must be true for research and review",
        );
        input["read_only"] = json!(true);
        let expected = WORK_OUTPUT
            .replace(
                "purpose: work\nread_only: false\ncommit: true\n",
                "purpose: review\nread_only: true\ncommit: false\n",
            )
            .replace(
                "destination:  notes/labels.txt \n",
                &format!(
                    "destination:  notes/labels.txt \nreport_id:  labels/v2 \nreport_sha256: {digest}\n"
                ),
            );
        assert_eq!(render(input.to_string().as_bytes()), expected);
        for key in ["report_id", "report_sha256"] {
            let mut incomplete = input.clone();
            incomplete.as_object_mut().expect("object").remove(key);
            assert_failure(
                incomplete.to_string().as_bytes(),
                &format!("{key}: required field is missing"),
            );
        }
        for bad_digest in ["f".repeat(63), "g".repeat(64)] {
            input["report_sha256"] = json!(bad_digest);
            assert_failure(
                input.to_string().as_bytes(),
                "report_sha256: must contain exactly 64 hexadecimal digits",
            );
        }
        input["purpose"] = json!("work");
        assert_failure(
            input.to_string().as_bytes(),
            "report_id: is only allowed for review",
        );
    }

    #[test]
    fn malformed_briefs_have_field_diagnostics_without_input_values() {
        for input in ["", "[]", "null", "{\"request\":", "{} {}"] {
            assert_failure(input.as_bytes(), "brief: expected one valid JSON object");
        }
        assert_failure(b"\"\xff\"", "brief: must be UTF-8");

        for key in ["request", "read_only", "commit"] {
            let mut input = work();
            input.as_object_mut().expect("object").remove(key);
            assert_failure(
                input.to_string().as_bytes(),
                &format!("{key}: required field is missing"),
            );
        }
        for (key, value, message) in [
            ("branch", json!(false), "branch: must be a JSON string"),
            (
                "destination",
                Value::Null,
                "destination: must be a JSON string",
            ),
            (
                "read_only",
                json!("false"),
                "read_only: must be a JSON boolean",
            ),
            (
                "request",
                json!(" \t\n\u{2003}"),
                "request: must not be blank",
            ),
            (
                "area_rules",
                json!("before\0after"),
                "area_rules: must not contain NUL",
            ),
            (
                "kind",
                json!("unlisted-kind"),
                "kind: must be implementation, critical, design, research or routine",
            ),
            (
                "purpose",
                json!("another-purpose"),
                "purpose: must be work or review",
            ),
            (
                "unlisted-key",
                json!("sample value"),
                "brief: contains an unknown field",
            ),
        ] {
            let mut input = work();
            input[key] = value;
            assert_failure(input.to_string().as_bytes(), message);
        }
        let duplicate = WORK.replacen('{', r#"{ "ta\u0073k": "other-task", "#, 1);
        assert_failure(duplicate.as_bytes(), "task: duplicate field");
    }

    #[test]
    fn rendered_size_counts_utf8_bytes_including_final_lf() {
        let mut input = work();
        let mut request = input["request"].as_str().expect("request").to_owned();
        let padding = 65_536 - WORK_OUTPUT.len();
        request.push_str(&"é".repeat(padding / 2));
        if !padding.is_multiple_of(2) {
            request.push('x');
        }
        input["request"] = json!(request);
        let output = render(input.to_string().as_bytes());
        assert_eq!(output.len(), 65_536);
        assert!(output.ends_with("acceptance: The labels match the seed packets.\n"));

        request.push('x');
        input["request"] = json!(request);
        assert_failure(
            input.to_string().as_bytes(),
            "brief: rendered output exceeds 65536 bytes",
        );
    }
}
