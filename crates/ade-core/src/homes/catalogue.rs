//! Catalogue MCP servers in the Codex homes ADE writes (2.2, 2.5). Codex has no per-launch MCP
//! entry, so each catalogue server «По проектам» is the ADE key `mcp_servers.<name>` running
//! `<data>/bin/ade-mcp <name>` with `ADE_MCP_ON` and the server's variables in `env_vars`; the
//! launch sets `ADE_MCP_ON` to the servers on for the role's project. A server that needs Codex's
//! own sign-in (OAuth) cannot pass the relay: set to «Везде» it is a plain URL entry, and set to
//! «По проектам» it gets no Codex entry.
//!
//! The catalogue record itself is S11-j's. Until it lands, ADE reads it through the narrow
//! [`CatalogueRecord`] interface, which the fixtures implement.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use super::{
    Approval, Client, Feature, ProjectionError, Reason, Scope, TargetId, TargetKind,
    hashing::value_hash,
    project::{Approvals, Payload, Projection, Target},
    rows::{HomeClass, HomeSpec},
};

/// The launch variable that names the servers on for the role's project.
pub const ON_VARIABLE: &str = "ADE_MCP_ON";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Place {
    /// «По проектам»: attached per launch, with a project switch.
    PerProject,
    /// «Везде»: every project, written into the homes ADE writes.
    Everywhere,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Transport {
    Stdio,
    /// A remote server.
    Url(String),
}

/// One catalogue server as the record holds it: names and references only.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CatalogueServer {
    pub name: String,
    pub place: Place,
    pub transport: Transport,
    /// The server needs the client's own sign-in.
    pub oauth: bool,
    /// The variable names the record references (secrets by name only).
    pub variables: Vec<String>,
}

/// The catalogue record of the revision (S11-j), read through this interface only.
pub trait CatalogueRecord {
    fn servers(&self) -> Result<Vec<CatalogueServer>, ProjectionError>;
}

/// A fixed list: the fixtures' record until S11-j's lands.
pub struct Fixed(pub Vec<CatalogueServer>);

impl CatalogueRecord for Fixed {
    fn servers(&self) -> Result<Vec<CatalogueServer>, ProjectionError> {
        Ok(self.0.clone())
    }
}

/// `<data>/bin/ade-mcp`: the core binary in one more mode.
pub fn ade_mcp(data: &Path) -> PathBuf {
    data.join("bin").join("ade-mcp")
}

/// The Codex entry of a catalogue server, or `None` when Codex gets none from ADE: an OAuth
/// server «По проектам», and a «Везде» server without OAuth, which Rulesync generates from the
/// source's `mcp.jsonc`.
pub fn codex_entry(data: &Path, server: &CatalogueServer) -> Option<Value> {
    match (server.place, server.oauth, &server.transport) {
        (Place::PerProject, false, _) => {
            let mut env_vars = vec![ON_VARIABLE.to_owned()];
            env_vars.extend(
                server
                    .variables
                    .iter()
                    .filter(|name| name.as_str() != ON_VARIABLE)
                    .cloned(),
            );
            Some(json!({
                "command": ade_mcp(data).to_string_lossy(),
                "args": [server.name],
                "env_vars": env_vars,
            }))
        }
        (Place::PerProject, true, _) => None,
        (Place::Everywhere, true, Transport::Url(url)) => Some(json!({ "url": url })),
        (Place::Everywhere, _, _) => None,
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Adds the catalogue servers' Codex keys to a projection of a created Codex home, or of an
/// adopted one where that key was handed over. A name the owner's tree has (`owner_names`, from
/// the snapshot) or that the projection already carries is skipped: his server wins (2.5).
pub fn extend(
    projection: &mut Projection,
    home: &HomeSpec,
    data: &Path,
    approvals: &Approvals,
    canonical_home: &Path,
    record: &dyn CatalogueRecord,
    owner_names: &BTreeSet<String>,
) -> Result<(), ProjectionError> {
    if home.client != Client::Codex {
        return Ok(());
    }
    let config = canonical_home
        .join("config.toml")
        .to_string_lossy()
        .into_owned();
    let carried: BTreeSet<String> = projection
        .targets
        .iter()
        .filter(|target| target.id.path == config)
        .filter_map(|target| match target.id.key_path.as_deref() {
            Some([top, name]) if top == "mcp_servers" => Some(name.clone()),
            _ => None,
        })
        .collect();
    for server in record.servers()? {
        if !valid_name(&server.name) {
            return Err(ProjectionError::new(Reason::Source, server.name));
        }
        if owner_names.contains(&server.name) || carried.contains(&server.name) {
            continue;
        }
        let Some(value) = codex_entry(data, &server) else {
            continue;
        };
        let id = TargetId::key(config.clone(), &["mcp_servers", &server.name]);
        let (scope, approval) = match home.class {
            HomeClass::Created if approvals.created_home_consent => {
                (Scope::CreatedHome, Approval::CreatedHomeConsent)
            }
            HomeClass::Created => {
                return Err(ProjectionError::new(Reason::NotApproved, id.to_string()));
            }
            _ => match approvals
                .handovers
                .iter()
                .find(|handover| handover.target == id)
            {
                Some(handover) => (handover.scope, Approval::Handover),
                None => continue,
            },
        };
        projection.deletions.retain(|deletion| *deletion != id);
        projection.targets.push(Target {
            id,
            client: Client::Codex,
            feature: Feature::Mcp,
            kind: TargetKind::Key,
            listed: home.root.join("config.toml"),
            scope,
            approval,
            hash: value_hash(&value),
            mode: None,
            payload: Payload::Key(value),
        });
    }
    projection
        .targets
        .sort_by(|left, right| left.id.cmp(&right.id));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, place: Place, oauth: bool) -> CatalogueServer {
        CatalogueServer {
            name: name.into(),
            place,
            transport: if oauth {
                Transport::Url("https://mcp.example.com/mcp".into())
            } else {
                Transport::Stdio
            },
            oauth,
            variables: vec!["DOCS_TOKEN".into()],
        }
    }

    fn created() -> (HomeSpec, PathBuf) {
        let root = PathBuf::from("/d/accounts/codex/0193f0e8-1111-7222-8333-444455556666");
        (
            HomeSpec {
                client: Client::Codex,
                class: HomeClass::Created,
                root: root.clone(),
                user_home: PathBuf::from("/u"),
            },
            root,
        )
    }

    fn empty() -> Projection {
        Projection {
            client: Client::Codex,
            revision: "r1".into(),
            targets: Vec::new(),
            deletions: Vec::new(),
            left_to_writer: Vec::new(),
        }
    }

    #[test]
    fn one_ade_mcp_key_per_server_by_project_and_none_for_the_owners_name() {
        let (home, root) = created();
        let approvals = Approvals {
            created_home_consent: true,
            ..Approvals::default()
        };
        let record = Fixed(vec![
            server("docs", Place::PerProject, false),
            server("search", Place::PerProject, false),
            server("basic-memory", Place::PerProject, false),
        ]);
        let mut projection = empty();
        extend(
            &mut projection,
            &home,
            Path::new("/d"),
            &approvals,
            &root,
            &record,
            &BTreeSet::from(["basic-memory".to_owned()]),
        )
        .unwrap();
        let names: Vec<&str> = projection
            .targets
            .iter()
            .map(|target| target.id.key_path.as_ref().unwrap()[1].as_str())
            .collect();
        assert_eq!(names, ["docs", "search"]);
        let Payload::Key(value) = &projection.targets[0].payload else {
            panic!("a key target");
        };
        assert_eq!(
            *value,
            json!({"command": "/d/bin/ade-mcp", "args": ["docs"], "env_vars": ["ADE_MCP_ON", "DOCS_TOKEN"]})
        );
        assert_eq!(projection.targets[0].scope, Scope::CreatedHome);
    }

    #[test]
    fn an_oauth_server_is_a_url_entry_only_everywhere() {
        let (home, root) = created();
        let approvals = Approvals {
            created_home_consent: true,
            ..Approvals::default()
        };
        let mut projection = empty();
        extend(
            &mut projection,
            &home,
            Path::new("/d"),
            &approvals,
            &root,
            &Fixed(vec![server("remote", Place::PerProject, true)]),
            &BTreeSet::new(),
        )
        .unwrap();
        assert!(projection.targets.is_empty());

        extend(
            &mut projection,
            &home,
            Path::new("/d"),
            &approvals,
            &root,
            &Fixed(vec![server("remote", Place::Everywhere, true)]),
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(projection.targets.len(), 1);
        assert_eq!(
            projection.targets[0].payload,
            Payload::Key(json!({"url": "https://mcp.example.com/mcp"}))
        );
    }
}
