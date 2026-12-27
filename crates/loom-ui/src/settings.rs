//! Desktop settings primitives.  This module deliberately has no window state so
//! policy parsing can be tested without starting GPUI.

use loom_core::Policy;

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
    fn default_tray_is_off() {
        assert!(!TrayPolicy::default().show_icon);
    }
}
