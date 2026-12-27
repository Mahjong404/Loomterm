//! Release metadata and explicit, verified update handoff.
use crate::WorkspaceView;
#[cfg(windows)]
use gpui::PathPromptOptions;
use gpui::{Context, SystemNotification};
use loom_updater::Download;
#[cfg(windows)]
use std::path::PathBuf;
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
    Available(Download),
    #[cfg_attr(not(windows), allow(dead_code))]
    Applying,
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
        if matches!(self.updates, Updates::Checking | Updates::Applying) {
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
                    && let Updates::Available(download) = &result
                {
                    cx.show_system_notification(SystemNotification {
                        tag: format!("loomterm-release-{}", download.version).into(),
                        title: "Loomterm".into(),
                        body: format!(
                            "{} {}",
                            this.tr(crate::i18n::Key::NewReleaseAvailable),
                            download.version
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

    #[cfg(windows)]
    pub(super) fn apply_update(&mut self, cx: &mut Context<Self>) {
        let Updates::Available(_) = &self.updates else {
            return;
        };
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.tr(crate::i18n::Key::UpdatePackagePrompt).into()),
        });
        self.updates = Updates::Checking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = match selected.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                    let package = paths.remove(0);
                    cx.background_executor()
                        .spawn(async move { apply_package(package) })
                        .await
                }
                Ok(Ok(_)) => Err(()),
                Ok(Err(_)) | Err(_) => Err(()),
            };
            let _ = this.update(cx, |this, cx| {
                this.updates = if result.is_ok() {
                    Updates::Applying
                } else {
                    Updates::Failed
                };
                cx.notify();
            });
        })
        .detach();
    }
}

fn release() -> Option<Updates> {
    #[cfg(windows)]
    let mut cmd =
        Command::new(PathBuf::from(std::env::var_os("SystemRoot")?).join("System32/curl.exe"));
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
    let latest = semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION")).ok()?;
    if !latest.cmp_precedence(&current).is_gt() {
        return Some(Updates::Current);
    }
    let name = package_name(&latest.to_string());
    let asset = json["assets"]
        .as_array()?
        .iter()
        .find(|asset| asset["name"].as_str() == Some(name.as_str()))?;
    let url = asset["browser_download_url"].as_str()?.to_owned();
    let sha256 = asset["digest"]
        .as_str()?
        .strip_prefix("sha256:")?
        .to_ascii_lowercase();
    let download = Download {
        version: latest,
        url,
        sha256,
    };
    download
        .available(&current)
        .ok()?
        .then_some(Updates::Available(download))
}

fn package_name(version: &str) -> String {
    #[cfg(windows)]
    let platform = format!("windows-{}", std::env::consts::ARCH);
    #[cfg(target_os = "macos")]
    let platform = "macos".to_owned();
    #[cfg(target_os = "linux")]
    let platform = format!("linux-{}", std::env::consts::ARCH);
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let platform = "unsupported".to_owned();
    #[cfg(windows)]
    return format!("Loomterm-{version}-{platform}.zip");
    #[cfg(target_os = "macos")]
    return format!("Loomterm-{version}.dmg");
    #[cfg(target_os = "linux")]
    return format!("Loomterm-{version}-{platform}.tar.gz");
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    format!("Loomterm-{version}-{platform}")
}

#[cfg(windows)]
fn apply_package(package: PathBuf) -> Result<(), ()> {
    if !package.join(loom_updater::MANIFEST).is_file()
        || !package.join("loom-install.sig").is_file()
    {
        return Err(());
    }
    let root = std::env::current_exe()
        .map_err(|_| ())?
        .parent()
        .ok_or(())?
        .to_owned();
    let updater = root.join(loom_updater::UPDATER);
    let mut command = Command::new(updater);
    command
        .arg("apply")
        .arg(package)
        .arg("--drain")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x08000000);
    command.spawn().map(|_| ()).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::package_name;
    #[test]
    fn parse_release_versions_with_semver() {
        assert!(
            semver::Version::parse("1.10.0").unwrap() > semver::Version::parse("1.9.8").unwrap()
        );
        assert!(semver::Version::parse("1.10.0-beta").is_ok());
        assert!(semver::Version::parse("1.2.3.4").is_err());
    }

    #[test]
    fn package_names_match_the_platform_builders() {
        let name = package_name("0.1.0");
        assert!(name.starts_with("Loomterm-0.1.0"));
        #[cfg(windows)]
        assert!(name.ends_with(&format!("windows-{}.zip", std::env::consts::ARCH)));
        #[cfg(target_os = "macos")]
        assert_eq!(name, "Loomterm-0.1.0.dmg");
        #[cfg(target_os = "linux")]
        assert!(name.ends_with(&format!("linux-{}.tar.gz", std::env::consts::ARCH)));
    }
}
