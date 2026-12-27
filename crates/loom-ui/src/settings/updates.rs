//! Release discovery only. The UI never fetches or executes installer assets.
use crate::WorkspaceView;
use gpui::{Context, SystemNotification};
use std::{
    process::{Command, Stdio},
    time::Duration,
};

#[derive(Default)]
pub(crate) enum Updates {
    #[default]
    Idle,
    Checking,
    Current,
    Available(String),
    Failed,
}

impl WorkspaceView {
    pub(crate) fn schedule_updates(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                if this
                    .update(cx, |this, cx| {
                        if this.prefs.automatic_updates {
                            this.check_updates(true, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(86_400))
                    .await;
            }
        })
        .detach();
    }

    pub(super) fn check_updates(&mut self, auto: bool, cx: &mut Context<Self>) {
        if matches!(self.updates, Updates::Checking) {
            return;
        }
        self.updates = Updates::Checking;
        cx.notify();
        let check = cx
            .background_executor()
            .spawn(async { release().unwrap_or(Updates::Failed) });
        cx.spawn(async move |this, cx| {
            let result = check.await;
            let _ = this.update(cx, |this, cx| {
                if auto
                    && this.prefs.automatic_updates
                    && let Updates::Available(version) = &result
                {
                    cx.show_system_notification(SystemNotification {
                        tag: format!("loomterm-release-{version}").into(),
                        title: "Loomterm".into(),
                        body: format!(
                            "{} {version}",
                            this.tr(crate::i18n::Key::NewReleaseAvailable)
                        )
                        .into(),
                        actions: Vec::new(),
                    });
                }
                this.updates = result;
                cx.notify();
            });
        })
        .detach();
    }
}

fn release() -> Option<Updates> {
    #[cfg(windows)]
    let mut cmd = Command::new(
        std::path::PathBuf::from(std::env::var_os("SystemRoot")?).join("System32/curl.exe"),
    );
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    #[cfg(not(windows))]
    let mut cmd = Command::new("/usr/bin/curl");
    let output = cmd
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--max-time",
            "12",
            "--max-filesize",
            "1048576",
            "https://api.github.com/repos/Mahjong404/Loomterm/releases/latest",
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let tag = json["tag_name"].as_str()?;
    Some(if version(tag)? > version(env!("CARGO_PKG_VERSION"))? {
        Updates::Available(tag.into())
    } else {
        Updates::Current
    })
}

fn version(raw: &str) -> Option<[u64; 3]> {
    let mut parts = raw.strip_prefix('v').unwrap_or(raw).split('.');
    let mut result = [0; 3];
    for part in &mut result {
        *part = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(result)
}

#[cfg(test)]
mod tests {
    use super::version;
    #[test]
    fn compare_release_numbers_and_reject_prerelease_tags() {
        assert!(version("v1.10.0") > version("1.9.8"));
        assert_eq!(version("v1.10.0-beta"), None);
        assert_eq!(version("v1.2.3.4"), None);
    }
}
