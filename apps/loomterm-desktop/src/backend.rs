use loom_api::{TerminalView, ViewKey};
use loom_client::RemoteBackend;
use loom_core::{ErrorCode, LoomError, ProviderMode};
use loom_platform::{offline_policy, probe};
use loom_protocol::{Action, Response, Result};
use loom_provider::LocalBackend;
use loom_ui::UiTerminalView;
use std::path::Path;
pub enum Backend {
    Local(Box<LocalBackend>),
    Remote(RemoteBackend),
}
impl Backend {
    pub fn open(root: &Path) -> Result<Self> {
        let state = probe(root)?;
        if state.as_ref().is_some_and(|p| p.interrupted) {
            return Err(LoomError::new(
                ErrorCode::StartUnknown,
                "interrupted_instance",
            ));
        }
        // A live instance owns routing even if the desired mode has changed.
        if state.as_ref().is_some_and(|p| p.active) {
            return RemoteBackend::desktop(root, false).map(Self::Remote);
        }
        if offline_policy(root)?.0.provider.mode == ProviderMode::Local {
            let mut local = Self::Local(Box::new(LocalBackend::open(root)?));
            local.request(Action::DesktopLease)?;
            Ok(local)
        } else {
            RemoteBackend::desktop(root, true).map(Self::Remote)
        }
    }
    pub fn request(&mut self, action: Action) -> Response {
        match self {
            Self::Local(b) => b.action(action),
            Self::Remote(b) => b.request(action),
        }
    }
    pub fn subscribe(&mut self, target: &str, control: bool) -> Result<ViewKey> {
        let view_id = format!("desktop-{target}");
        let instance_id = match self {
            Self::Local(b) => b.instance_id().to_owned(),
            Self::Remote(b) => b.instance_id()?,
        };
        match self {
            Self::Local(_) => {
                self.request(Action::Subscribe {
                    target: target.into(),
                    view_id: view_id.clone(),
                    control,
                })?;
            }
            Self::Remote(b) => b.subscribe(target, &view_id, control)?,
        }
        Ok(ViewKey {
            instance_id,
            terminal_id: target.into(),
            view_id,
        })
    }
    pub fn view<'a>(&'a mut self, key: &'a ViewKey) -> UiTerminalView<'a> {
        let surface: &mut dyn TerminalView = match self {
            Self::Local(b) => b.as_mut(),
            Self::Remote(b) => b,
        };
        UiTerminalView::new(surface, key)
    }
    pub fn step(&mut self) -> Result<bool> {
        if let Self::Local(b) = self {
            b.host().step()?;
            return Ok(!b.host().stopped());
        }
        Ok(true)
    }
}
impl Drop for Backend {
    fn drop(&mut self) {
        if let Self::Local(b) = self
            && !b.host().stopped()
        {
            b.close();
            if let Err(err) = b.host().run() {
                eprintln!("Local shutdown failed: {}", err.detail);
            }
        }
    }
}
