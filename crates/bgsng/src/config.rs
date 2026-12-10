//! ~/.config/bgsng/config.toml: default project, org and base URL. Never secrets.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

pub const KEYS: &[&str] = &["project", "org", "base-url"];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org: Option<String>,
    #[serde(rename = "base-url", skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

impl Config {
    /// A missing file is an empty config.
    pub fn load(path: &Path) -> Result<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| {
                Error::Usage(format!(
                    "{} is not a valid bgsng config: {e}",
                    path.display()
                ))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(Error::Usage(format!(
                "could not read {}: {e}",
                path.display()
            ))),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| Error::Usage(format!("could not create {}: {e}", dir.display())))?;
        }
        let text = toml::to_string(self).map_err(|e| Error::Usage(e.to_string()))?;
        std::fs::write(path, text)
            .map_err(|e| Error::Usage(format!("could not write {}: {e}", path.display())))
    }

    fn slot(&mut self, key: &str) -> Result<&mut Option<String>> {
        match key {
            "project" => Ok(&mut self.project),
            "org" => Ok(&mut self.org),
            "base-url" => Ok(&mut self.base_url),
            other => Err(Error::Usage(format!(
                "unknown config key {other:?}; keys are {}",
                KEYS.join(", ")
            ))),
        }
    }

    pub fn get(&self, key: &str) -> Result<Option<String>> {
        let mut copy = self.clone();
        Ok(copy.slot(key)?.clone())
    }

    pub fn set(&mut self, key: &str, value: Option<String>) -> Result<()> {
        *self.slot(key)? = value;
        Ok(())
    }
}
