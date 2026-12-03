use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Theme {
    #[default]
    Light,
    Dark,
    System,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Language {
    #[default]
    Portuguese,
    English,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum ProjectOrder {
    #[default]
    Added,
    Name,
    Active,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub projects_root: PathBuf,
    pub data_dir: PathBuf,
    pub theme: Theme,
    pub language: Language,
    pub mcp_address: String,
    pub check_updates_on_startup: bool,
    pub reduce_motion: bool,
    pub project_list: bool,
    pub project_order: ProjectOrder,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            projects_root: PathBuf::new(),
            data_dir: PathBuf::new(),
            theme: Theme::Light,
            language: Language::Portuguese,
            mcp_address: "127.0.0.1:8765".to_owned(),
            check_updates_on_startup: true,
            reduce_motion: false,
            project_list: false,
            project_order: ProjectOrder::default(),
        }
    }
}
