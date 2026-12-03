use std::time::Duration;

use ely_gpui_component::shell::ShellColumn;
use gpui::{App, Context, Pixels, Task, Window, px};

use super::Workspace;
use crate::settings::{COLUMN, SettingsStore};

/// How long a dragged border rests before its width is saved.
const SETTLE: Duration = Duration::from_millis(500);

/// The right column's least width where Ely draws the window's buttons: room for them, the gear and the toggle.
const PANEL_LEAST: f32 = 240.0;

/// A side column, whose border toward the terminal drags its width.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Side {
    Sessions,
    Panel,
}

/// Widths a drag shows that the settings do not hold yet.
#[derive(Default)]
pub(crate) struct Dragged {
    sessions: Option<f32>,
    panel: Option<f32>,
    saving: Option<Task<()>>,
}

impl Workspace {
    /// Column `side`, as wide as it was dragged or saved.
    pub(super) fn side_column(&self, side: Side, cx: &Context<Self>) -> ShellColumn {
        let workspace = cx.entity();
        self.dragged.column(side, cx, move |width, _, cx| {
            workspace.update(cx, |this, cx| {
                this.dragged.drag(side, width, |this| &mut this.dragged, cx);
            });
        })
    }
}

impl Dragged {
    pub(crate) fn column(
        &self,
        side: Side,
        cx: &App,
        on_drag: impl Fn(Pixels, &mut Window, &mut App) + 'static,
    ) -> ShellColumn {
        let settings = SettingsStore::get(cx);
        let (id, dragged, saved) = match side {
            Side::Sessions => ("sessions", self.sessions, settings.sessions_width),
            Side::Panel => ("panel", self.panel, settings.panel_width),
        };
        let least = match side {
            Side::Panel if !cfg!(target_os = "macos") => PANEL_LEAST,
            _ => *COLUMN.start(),
        };
        ShellColumn::new(id).resizable(
            px(dragged.unwrap_or(saved).max(least)),
            px(least),
            px(*COLUMN.end()),
            on_drag,
        )
    }

    /// Shows `width` at once and saves it once the drag rests.
    pub(crate) fn drag<V: 'static>(
        &mut self,
        side: Side,
        width: Pixels,
        dragged: fn(&mut V) -> &mut Self,
        cx: &mut Context<V>,
    ) {
        let width = f32::from(width).round();
        match side {
            Side::Sessions => self.sessions = Some(width),
            Side::Panel => self.panel = Some(width),
        }
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            if let Err(error) = this.update(cx, |this, cx| {
                dragged(this).save(cx);
                cx.notify();
            }) {
                log::error!("app: the columns' widths were not saved: {error:#}");
            }
        }));
        cx.notify();
    }

    fn save(&mut self, cx: &mut App) {
        let (sessions, panel) = (self.sessions.take(), self.panel.take());
        let saved = SettingsStore::update(cx, |settings| {
            settings.sessions_width = sessions.unwrap_or(settings.sessions_width);
            settings.panel_width = panel.unwrap_or(settings.panel_width);
        });
        match saved {
            Ok(()) => {
                let settings = SettingsStore::get(cx);
                log::info!(
                    "app: the sessions column is {} px wide, the right column {} px",
                    settings.sessions_width,
                    settings.panel_width
                );
            }
            // The columns go back to the saved widths.
            Err(error) => log::error!("app: the columns' widths are not kept: {error:#}"),
        }
    }
}
