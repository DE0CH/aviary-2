use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::ModelSelection;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ProjectScriptIcon {
    Play,
    Test,
    Lint,
    Configure,
    Build,
    Debug,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ProjectScript {
    pub id: String,
    pub name: String,
    pub command: String,
    pub icon: ProjectScriptIcon,
    #[serde(default)]
    pub run_on_boot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct Project {
    pub id: Uuid,
    pub user_id: String,
    pub name: String,
    pub repo_url: Option<String>,
    pub default_branch: String,
    pub scripts: Vec<ProjectScript>,
    pub default_model_selection: Option<ModelSelection>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CreateProjectRequest {
    pub name: String,
    #[serde(default)]
    pub repo_url: Option<String>,
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default)]
    pub scripts: Vec<ProjectScript>,
    #[serde(default)]
    pub default_model_selection: Option<ModelSelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct UpdateProjectRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub repo_url: Option<String>,
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default)]
    pub scripts: Option<Vec<ProjectScript>>,
    #[serde(default)]
    pub default_model_selection: Option<ModelSelection>,
}

/// Per-turn Git checkpoint diff captured by `aviary-supervisor` (inspired by T3 Code's CheckpointDiff).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CheckpointDiff {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub turn_index: u32,
    pub git_ref: String,
    pub files_changed: u32,
    pub insertions: u32,
    pub deletions: u32,
    pub diff: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TurnRangeDiffResponse {
    pub conversation_id: Uuid,
    pub from_turn: u32,
    pub to_turn: u32,
    pub files_changed: u32,
    pub insertions: u32,
    pub deletions: u32,
    pub diff: String,
}
