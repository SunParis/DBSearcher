//! The model can only select records and request these catalog operations.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize)]
pub struct Decision {
    pub records: Vec<Record>,
    pub links: Vec<Link>,
    pub action: Option<Action>,
    #[serde(default)]
    pub context: String,
    pub blocked: Option<String>,
    pub completion_evidence: Option<String>,
}

#[derive(Deserialize)]
pub struct Link {
    pub id: u32,
    #[serde(default)]
    pub context: String,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Render,
    Observe,
    Click {
        id: u32,
    },
    Fill {
        id: u32,
        value: String,
    },
    Scroll {
        id: Option<u32>,
        #[serde(default)]
        up: bool,
    },
    Back,
    OpenJson {
        source: u32,
        after: String,
    },
    ReadSource {
        source: u32,
        find: Option<String>,
        #[serde(default)]
        offset: usize,
    },
    GetData {
        endpoint: String,
        #[serde(default)]
        query: BTreeMap<String, String>,
    },
    Search {
        fields: Vec<Field>,
        submit: Option<u32>,
    },
    Login {
        username: u32,
        password: u32,
        submit: u32,
    },
}

impl Action {
    /// Identify the operation without including form values, cursors or script text.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Render => "render",
            Self::Observe => "observe",
            Self::Click { .. } => "click",
            Self::Fill { .. } => "fill",
            Self::Scroll { .. } => "scroll",
            Self::Back => "back",
            Self::OpenJson { .. } => "open_json",
            Self::ReadSource { .. } => "read_source",
            Self::GetData { .. } => "get_data",
            Self::Search { .. } => "search",
            Self::Login { .. } => "login",
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct Field {
    pub id: u32,
    pub value: String,
}

#[derive(Deserialize)]
pub struct Record {
    pub title: String,
    pub content: Vec<u32>,
    pub attachment_links: Option<Vec<u32>>,
    pub categories: Vec<String>,
    pub timestamps: Vec<Timestamp>,
    pub evidence: String,
}

#[derive(Deserialize, Serialize)]
pub struct Timestamp {
    pub label: String,
    pub value: String,
}

#[derive(Serialize, Deserialize)]
pub struct Plan {
    pub criteria: String,
    pub limit: Option<usize>,
}
