//! Reading Rulesync's JSON plan (1.7 step 2). The plan only says which scratch files the run
//! wrote; it never grants write authority.

use serde_json::Value;

use super::{Feature, ProjectionError, Reason};

/// The plan version of Rulesync v46.0.0. A consumer that authorizes operations refuses a version
/// it does not know [rs-cli].
pub const PLAN_VERSION: u64 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanOp {
    pub action: String,
    pub kind: String,
    pub feature: String,
    /// Relative to the scratch home, with `/` separators.
    pub path: String,
    pub key_path: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub version: u64,
    pub operations: Vec<PlanOp>,
}

/// Reads the document `rulesync generate --json` printed. A failed run carries only its error
/// code: the message can quote paths and input.
pub fn read_document(bytes: &[u8]) -> Result<Plan, ProjectionError> {
    let document: Value = serde_json::from_slice(bytes)
        .map_err(|_| ProjectionError::new(Reason::Rulesync, "the run printed no JSON document"))?;
    if document.get("success").and_then(Value::as_bool) != Some(true) {
        let code = document
            .pointer("/error/code")
            .and_then(Value::as_str)
            .filter(|code| code.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
            .unwrap_or("failed");
        return Err(ProjectionError::new(Reason::Rulesync, code));
    }
    let plan = document
        .pointer("/data/plan")
        .ok_or_else(|| ProjectionError::new(Reason::Rulesync, "the document has no plan"))?;
    let version = plan
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| ProjectionError::new(Reason::PlanVersion, "no version"))?;
    if version != PLAN_VERSION {
        return Err(ProjectionError::new(
            Reason::PlanVersion,
            version.to_string(),
        ));
    }
    let operations = plan
        .get("operations")
        .and_then(Value::as_array)
        .ok_or_else(|| ProjectionError::new(Reason::UnexpectedOutput, "plan operations"))?
        .iter()
        .map(operation)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Plan {
        version,
        operations,
    })
}

fn operation(value: &Value) -> Result<PlanOp, ProjectionError> {
    let text = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| ProjectionError::new(Reason::UnexpectedOutput, "a plan operation"))
    };
    let key_path = match value.get("keyPath") {
        None => None,
        Some(Value::Array(segments)) => Some(
            segments
                .iter()
                .map(|segment| segment.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| ProjectionError::new(Reason::UnexpectedOutput, "a plan key path"))?,
        ),
        Some(_) => {
            return Err(ProjectionError::new(
                Reason::UnexpectedOutput,
                "a plan key path",
            ));
        }
    };
    Ok(PlanOp {
        action: text("action")?,
        kind: text("kind")?,
        feature: text("feature")?,
        path: text("path")?,
        key_path,
    })
}

/// A relative path with `/` separators and no empty, `.` or `..` segment.
pub fn is_plain_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

impl Plan {
    /// Every operation must be a `write` of a `file` or a `key` of an approved feature, at a
    /// plain relative path. The scratch run has no `--delete` and starts empty, so a deletion is
    /// never expected.
    pub fn check(&self, features: &[Feature]) -> Result<(), ProjectionError> {
        for op in &self.operations {
            let approved = Feature::parse(&op.feature).is_some_and(|f| features.contains(&f));
            let shaped = op.action == "write"
                && matches!(op.kind.as_str(), "file" | "key")
                && (op.kind == "key") == op.key_path.is_some();
            if !approved || !shaped || !is_plain_relative(&op.path) {
                return Err(ProjectionError::new(
                    Reason::UnexpectedOutput,
                    op.path.clone(),
                ));
            }
        }
        Ok(())
    }

    /// The scratch files the plan says the run wrote.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.operations
            .iter()
            .filter(|op| op.kind == "file")
            .map(|op| op.path.as_str())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn document(version: u64, operations: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "success": true,
            "data": {"plan": {"version": version, "operations": operations}}
        }))
        .unwrap()
    }

    #[test]
    fn reads_version_4_and_refuses_any_other() {
        let ops = json!([
            {"action": "write", "kind": "file", "feature": "mcp", "path": ".codex/config.toml"},
            {"action": "write", "kind": "key", "feature": "mcp", "path": ".codex/config.toml",
             "key": "mcp_servers", "keyPath": ["mcp_servers"]}
        ]);
        let plan = read_document(&document(4, ops.clone())).unwrap();
        assert_eq!(plan.operations.len(), 2);
        assert_eq!(
            plan.operations[1].key_path,
            Some(vec!["mcp_servers".to_owned()])
        );
        plan.check(&[Feature::Mcp]).unwrap();

        for version in [3, 5] {
            let error = read_document(&document(version, ops.clone())).unwrap_err();
            assert_eq!(error.reason, Reason::PlanVersion);
        }
    }

    #[test]
    fn refuses_operations_outside_what_a_scratch_run_does() {
        let check = |op: Value| {
            read_document(&document(4, json!([op])))
                .unwrap()
                .check(&[Feature::Rules])
        };
        let write = json!({"action": "write", "kind": "file", "feature": "rules", "path": "a.md"});
        assert!(check(write).is_ok());
        for bad in [
            json!({"action": "delete", "kind": "file", "feature": "rules", "path": "a.md"}),
            json!({"action": "write", "kind": "directory", "feature": "rules", "path": "a"}),
            json!({"action": "write", "kind": "file", "feature": "hooks", "path": "a.md"}),
            json!({"action": "write", "kind": "file", "feature": "rules", "path": "../a.md"}),
            json!({"action": "write", "kind": "file", "feature": "rules", "path": "/a.md"}),
            json!({"action": "write", "kind": "key", "feature": "rules", "path": "a.md"}),
        ] {
            assert_eq!(check(bad).unwrap_err().reason, Reason::UnexpectedOutput);
        }
    }

    #[test]
    fn a_failed_run_reports_its_code_and_nothing_else() {
        let error = read_document(
            br#"{"success": false, "error": {"code": "GENERATION_FAILED", "message": "/home/user/secret"}}"#,
        )
        .unwrap_err();
        assert_eq!(
            error,
            ProjectionError::new(Reason::Rulesync, "GENERATION_FAILED")
        );
    }
}
