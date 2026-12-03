use ely_gpui_component::{buttons::Button, i18n::text, settings::SettingsRow, theme::ControlSize};
use gpui::{App, Entity};

use super::SettingsWindow;
use loomterm_daemon::windows_default_terminal::{Application, Selection};

/// Who opens console programs, and a button to change it.
pub(super) fn row(this: &Entity<SettingsWindow>, cx: &App) -> SettingsRow {
    let word = |key: &str| text(cx, key, &[]);
    let title = SettingsRow::new(word("et.defterm.title"));
    if std::env::var_os("LOOMTERM_ROOT").is_some() {
        return title.description(word("et.defterm.isolated"));
    }
    let app = match Application::installed() {
        Ok(app) => app,
        Err(error) => {
            return title.description(format!("defterm: no path to this program: {error}"));
        }
    };
    let (found, registered) = match app.selection().and_then(|selection| {
        app.owns_registration()
            .map(|registered| (selection, registered))
    }) {
        Ok(found) => found,
        Err(error) => return title.description(format!("{error:#}")),
    };
    let status = match &found {
        Selection::Ours => word("et.defterm.ours"),
        Selection::Elsewhere if !app.available() && !registered => {
            return title.description(word("et.defterm.unavailable"));
        }
        Selection::Elsewhere => word("et.defterm.elsewhere"),
        Selection::OtherCopy(command) => {
            return title.description(text(cx, "et.defterm.other", &[("command", command)]));
        }
    };
    let make = !registered && found != Selection::Ours;
    let key = if make {
        "et.defterm.make"
    } else {
        "et.defterm.restore"
    };
    let this = this.clone();
    let button = Button::new("default-terminal", word(key))
        .size(ControlSize::Sm)
        .on_click(move |_, _, cx| {
            let done = if make {
                app.make_default()
            } else {
                app.restore_default()
            };
            this.update(cx, |window, cx| {
                window.failed = done.err().map(|error| {
                    log::error!("{error:#}");
                    format!("{error:#}").into()
                });
                cx.notify();
            });
        });
    title.description(status).control(button)
}
