//! Desktop settings primitives.  This module deliberately has no window state so
//! policy parsing can be tested without starting GPUI.

use loom_core::{Policy, ProviderMode};
use serde::de::Error as _;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UiLanguage {
    English,
    SimplifiedChinese,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SettingsCopy {
    pub settings: &'static str,
    pub about: &'static str,
    pub updates: &'static str,
    pub automatic_updates: &'static str,
    pub check_updates: &'static str,
    pub tray_icon: &'static str,
}

impl SettingsCopy {
    pub const fn for_language(language: UiLanguage) -> Self {
        match language {
            UiLanguage::English => Self {
                settings: "Settings",
                about: "About Loomterm",
                updates: "Software updates",
                automatic_updates: "Automatically check for updates",
                check_updates: "Check for updates",
                tray_icon: "Show tray icon",
            },
            UiLanguage::SimplifiedChinese => Self {
                settings: "设置",
                about: "关于 Loomterm",
                updates: "软件更新",
                automatic_updates: "自动检查更新",
                check_updates: "检查更新",
                tray_icon: "显示托盘图标",
            },
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AboutCard {
    pub product: String,
    pub version: String,
    pub architecture: String,
    pub automatic_updates: bool,
    pub update_status: UpdateStatus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    Available,
    UpToDate,
    Failed,
}

impl AboutCard {
    pub fn new(version: impl Into<String>, architecture: impl Into<String>) -> Self {
        Self {
            product: "Loomterm".into(),
            version: version.into(),
            architecture: architecture.into(),
            automatic_updates: false,
            update_status: UpdateStatus::Idle,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TrayPolicy {
    pub show_icon: bool,
}

impl From<&Policy> for TrayPolicy {
    fn from(policy: &Policy) -> Self {
        Self {
            show_icon: policy.service_ui.show_tray_icon,
        }
    }
}

#[derive(Debug)]
pub struct PolicyDocument {
    pub path: PathBuf,
    pub policy: Policy,
    /// A damaged file is never replaced by a default value.  The UI can show this
    /// error while the caller preserves the user's draft for manual repair.
    pub parse_error: Option<String>,
}

impl PolicyDocument {
    pub fn load(root: &Path) -> Self {
        let path = root.join("policy.toml");
        match fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<Policy>(&text).and_then(|p| {
                p.validate()
                    .map_err(|e| toml::de::Error::custom(format!("invalid policy: {e:?}")))?;
                Ok(p)
            }) {
                Ok(policy) => Self {
                    path,
                    policy,
                    parse_error: None,
                },
                Err(error) => Self {
                    path,
                    policy: Policy::restricted(),
                    parse_error: Some(error.to_string()),
                },
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self {
                path,
                policy: Policy::default(),
                parse_error: None,
            },
            Err(error) => Self {
                path,
                policy: Policy::restricted(),
                parse_error: Some(error.to_string()),
            },
        }
    }

    pub fn save(&self, policy: &Policy) -> io::Result<()> {
        if self.parse_error.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "policy.toml is invalid and was left untouched",
            ));
        }
        policy.validate().map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid policy: {e:?}"),
            )
        })?;
        fs::create_dir_all(self.path.parent().unwrap_or_else(|| Path::new(".")))?;
        let temp = self.path.with_extension("toml.tmp");
        fs::write(
            &temp,
            toml::to_string_pretty(policy).map_err(io::Error::other)?,
        )?;
        fs::rename(temp, &self.path)
    }

    pub fn pending_mode(&self) -> ProviderMode {
        self.policy.provider.mode
    }
    pub fn cli_workspace_api(&self) -> bool {
        self.policy.access.cli_workspace_api
    }
    pub fn restore_workspace_layout(&self) -> bool {
        self.policy.recovery.restore_workspace_layout
    }
    pub fn tray(&self) -> TrayPolicy {
        TrayPolicy::from(&self.policy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_has_bilingual_keys() {
        assert_eq!(
            SettingsCopy::for_language(UiLanguage::English).settings,
            "Settings"
        );
        assert_eq!(
            SettingsCopy::for_language(UiLanguage::SimplifiedChinese).settings,
            "设置"
        );
    }
    #[test]
    fn damaged_policy_is_restricted_and_not_overwritten() {
        let root = std::env::temp_dir().join(format!("loom-ui-policy-{}", std::process::id()));
        let _ = fs::create_dir_all(&root);
        let path = root.join("policy.toml");
        fs::write(&path, "[broken\nkeep this draft").unwrap();
        let document = PolicyDocument::load(&root);
        assert!(document.parse_error.is_some());
        assert!(!document.policy.access.cli_workspace_api);
        assert!(document.save(&Policy::default()).is_err());
        assert!(
            fs::read_to_string(path)
                .unwrap()
                .contains("keep this draft")
        );
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn default_tray_is_off() {
        assert!(!TrayPolicy::default().show_icon);
    }
}
