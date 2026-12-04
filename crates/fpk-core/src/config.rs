use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub version: String,
    pub username: String,
    pub instance_name: String,
    #[serde(default = "default_memory_gb")]
    pub memory_gb: u8,
    #[serde(default)]
    pub java_path: String,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            version: "26.3".into(),
            username: "Player".into(),
            instance_name: "Survival".into(),
            memory_gb: default_memory_gb(),
            java_path: String::new(),
        }
    }
}

fn default_memory_gb() -> u8 { 4 }

fn config_path() -> Result<PathBuf> {
    Ok(crate::game_dir()?.join("config.json"))
}

/// Loads saved launcher preferences, returning defaults on a first run.
pub fn load_config() -> Result<LauncherConfig> {
    let path = config_path()?;
    if !path.exists() {
        return Ok(LauncherConfig::default());
    }
    let bytes = fs::read(&path)
        .with_context(|| format!("could not read launcher config at {}", path.display()))?;
    serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid launcher config at {}", path.display()))
}

/// Saves preferences using a temporary file so an interrupted write does not
/// leave a partially written config behind.
pub fn save_config(config: &LauncherConfig) -> Result<()> {
    let path = config_path()?;
    let parent = path.parent().context("config path has no parent directory")?;
    fs::create_dir_all(parent)?;
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(config)?;
    let mut file = fs::File::create(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(&temporary, &path)
        .with_context(|| format!("could not replace launcher config at {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sensible() {
        let config = LauncherConfig::default();
        assert_eq!(config.version, "26.3");
        assert_eq!(config.username, "Player");
        assert_eq!(config.instance_name, "Survival");
    }

    #[test]
    fn config_round_trips_json() {
        let config = LauncherConfig {
            version: "1.21.11".into(),
            username: "Alex".into(),
            instance_name: "Test world".into(),
            memory_gb: 6,
            java_path: "/usr/lib/jvm/java-21/bin/java".into(),
        };
        let encoded = serde_json::to_string(&config).unwrap();
        let decoded: LauncherConfig = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, config);
    }
}
