use serde::{Deserialize, Serialize};

pub const OPS: &[&str] = &[
    "proposal.submit",
    "proposal.list",
    "proposal.get",
    "proposal.verdict",
    "proposal.media.read",
    "decision.add",
    "decision.withdraw",
    "decision.list",
    "owner_pages.import_preview",
    "owner_pages.import_confirm",
    "owner_pages.import_cancel",
];
pub const WRITES: &[&str] = &["proposal.submit", "decision.add", "decision.withdraw"];

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionItem {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub label: String,
    pub url: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaInput {
    pub path: String,
    pub label: Option<String>,
    pub view: Option<String>,
    pub before: Option<bool>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Submit {
    pub project_id: String,
    pub title: Option<String>,
    pub area: Option<String>,
    pub proposal_id: Option<String>,
    pub expected_round: Option<u32>,
    pub expected_verdict_revision: Option<u32>,
    pub description: String,
    pub options: Vec<OptionItem>,
    pub links: Vec<Link>,
    #[serde(default)]
    pub media: Vec<MediaInput>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalList {
    pub project_id: String,
    pub state: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalGet {
    pub project_id: String,
    pub proposal_id: String,
    pub round: Option<u32>,
    pub verdict_cursor: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRead {
    pub project_id: String,
    pub proposal_id: String,
    pub round: u32,
    pub media_id: String,
    #[serde(default)]
    pub offset: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub project_id: String,
    pub proposal_id: String,
    pub round: u32,
    pub expected_verdict_revision: u32,
    pub option_id: String,
    pub words: String,
    /// The `payer_unanswered` of the asking agent's tab whose line stood beside the button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_shown: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionAdd {
    pub project_id: String,
    pub topics: Vec<String>,
    pub title: String,
    pub words: String,
    pub date: String,
    pub links: Vec<Link>,
    pub replaces: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionWithdraw {
    pub project_id: String,
    pub decision_id: String,
    pub words: String,
    pub date: String,
    pub links: Vec<Link>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryRef {
    pub decision_id: Option<String>,
    pub legacy_id: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionList {
    pub project_id: String,
    pub topic: Option<String>,
    pub view: Option<String>,
    pub history_of: Option<HistoryRef>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPreview {
    pub project_id: String,
    pub decision_file: Option<String>,
    pub proposal_folder: Option<String>,
    pub verdict_journal: Option<String>,
    pub no_verdict_journal: Option<bool>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSelection {
    pub project_id: String,
    pub preview_id: String,
}
