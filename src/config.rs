//! User settings from `~/.config/polyclops/config.toml`.

use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Deserialize;

/// Settings that can be turned on or off. Command-line flags override them.
///
/// ```toml
/// fullscreen   = true   # start in full screen
/// watch        = false  # reload when the deck or its files change
/// follow_edits = true   # after a reload, jump to the slide that was edited
/// ```
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub fullscreen: bool,
    pub watch: bool,
    pub follow_edits: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            fullscreen: true,
            watch: false,
            follow_edits: true,
        }
    }
}

impl Config {
    /// Reads the config file. A missing file gives the defaults.
    pub fn load() -> Result<Self> {
        let Some(path) = path() else {
            return Ok(Self::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).with_context(|| format!("in {}", path.display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }
}

/// The file `polyclops config` creates when there is none yet.
const TEMPLATE: &str = "\
# polyclops settings. Command-line flags override these.

# Start in full screen.
fullscreen = true

# Reload when the deck or any file it uses changes.
watch = false

# After a reload, jump to the slide that was edited.
follow_edits = true
";

/// Where the config file lives (it may not exist yet).
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("polyclops").join("config.toml"))
}

/// Returns the config file's path, first writing the template if it is missing.
pub fn create_if_missing() -> Result<PathBuf> {
    let path = path().context("cannot find a config directory (set HOME or XDG_CONFIG_HOME)")?;
    if !path.exists() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(&path, TEMPLATE).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_matches_the_defaults() {
        assert_eq!(
            toml::from_str::<Config>(TEMPLATE).ok(),
            Some(Config::default())
        );
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(toml::from_str::<Config>("").ok(), Some(Config::default()));
    }

    #[test]
    fn settings_can_be_changed_one_by_one() {
        let config: Config =
            toml::from_str("watch = true\nfollow_edits = false").unwrap_or_default();
        assert_eq!(
            config,
            Config {
                fullscreen: true,
                watch: true,
                follow_edits: false
            }
        );
    }

    #[test]
    fn typos_are_rejected() {
        assert!(toml::from_str::<Config>("fullscren = false").is_err());
    }
}
