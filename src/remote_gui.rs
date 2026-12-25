mod desktop;
mod interaction;
mod network;
mod workspace;

use std::{collections::BTreeMap, ffi::OsString, ops::Range, path::PathBuf, rc::Rc, sync::Arc};

use alacritty_terminal::{
    grid::GridCell,
    term::{TermMode, color::Colors},
    vte::ansi::CursorShape,
};
use anyhow::{Context as _, ensure};
use ely_gpui_component::forms::{Copy, Paste, SelectAll, TextInput};
use ely_gpui_component::primitives::FocusScope;
use gpui::{
    App, AppContext, Bounds, Context, EntityInputHandler, FocusHandle, InteractiveElement,
    IntoElement, KeyBinding, KeyDownEvent, KeyUpEvent, Keystroke, MouseButton, ParentElement,
    Pixels, Point, Render, ScrollEvent, Size, Styled, Task, TitlebarOptions, UTF16Selection,
    Window, WindowBounds, WindowOptions, div, point, px, size,
};
use gpui::{Entity, Subscription};
use loomterm_daemon::{
    default_root,
    protocol::{GridSize, TerminalState, TerminalStatus},
    surface::{MAX_CELLS, MAX_COLUMNS, MAX_LINES, SurfaceHeader},
};

use crate::{
    app,
    settings::Settings,
    term::{
        frame::{Frame, GridView, remote_frame, remote_grid, remote_look},
        graphics::Pictures,
        ink::Ink,
        input::{Clear, Find, NextPrompt, PreviousPrompt, ResetInputModes},
        keys::{self, Action, Key, Kitty},
        scrollbar::{self, Span},
    },
    themes,
};

use network::{Command, Connection, Update, Updates};
pub use workspace::{open_dropped_folder, open_workspace};

pub fn workspace_args(
    args: impl Iterator<Item = OsString>,
) -> anyhow::Result<(PathBuf, app::args::Args)> {
    let mut args = args.peekable();
    let root = if args.peek().is_some_and(|flag| flag == "--state-dir") {
        state_dir(args.by_ref().take(2))?
    } else {
        default_root()?
    };
    Ok((root, app::args::parse(args)?))
}

pub fn state_dir(mut args: impl Iterator<Item = OsString>) -> anyhow::Result<PathBuf> {
    let Some(flag) = args.next() else {
        return default_root();
    };
    ensure!(
        flag == "--state-dir",
        "usage: loomterm --remote [--state-dir DIR]"
    );
    let root = PathBuf::from(args.next().context("missing --state-dir directory")?);
    ensure!(
        root.is_absolute() && args.next().is_none(),
        "--state-dir requires one absolute directory"
    );
    Ok(root)
}

pub fn open(root: PathBuf, cx: &mut App) -> app::Startup {
    app::register_fonts(cx)?;
    crate::settings::SettingsStore::init(cx)?;
    crate::i18n::init(cx);
    crate::interface::init(cx);
    cx.bind_keys([KeyBinding::new(
        "shift-enter",
        crate::term::input::FindNewer,
        Some(crate::term::input::FIND_INPUT),
    )]);
    #[cfg(target_os = "linux")]
    themes::omarchy::start(cx)?;
    let settings = crate::settings::SettingsStore::get(cx);
    let theme = themes::active(settings, cx.window_appearance(), cx);
    let defaults = network::LaunchDefaults::new(settings, &theme);
    let (connection, updates, completed) = Connection::open(root, defaults)?;
    let quit = connection.clone();
    let mut completed = Some(completed);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(950.), px(620.)),
            cx,
        ))),
        window_min_size: Some(size(px(300.), px(180.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Loomterm".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let window = cx.open_window(options, move |window, cx| {
        window.set_app_id(app::APP_ID);
        cx.new(|cx| RemoteTerminal::new(connection, Some(updates), theme, window, cx))
    });
    Ok(cx.spawn(async move |cx| {
        if let Err(error) = window.await {
            quit.close();
            return Err(error).context("open Loomterm remote window");
        }
        cx.update(move |cx| {
            cx.set_app_identity(app::APP_ID, "Loomterm");
            cx.on_system_notification_response(|response, cx| {
                let tag = response.tag;
                for window in cx
                    .windows()
                    .into_iter()
                    .filter_map(|window| window.downcast::<RemoteTerminal>())
                {
                    if window
                        .update(cx, |view, window, cx| {
                            if view.notification_pressed(&tag, cx) {
                                window.activate_window();
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            });
            cx.on_app_quit(move |_| {
                quit.close();
                let completed = completed.take();
                async move {
                    if let Some(completed) = completed {
                        let _ = completed.await;
                    }
                }
            })
            .detach();
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
        Ok(())
    }))
}

struct RemoteTerminal {
    connection: Connection,
    settings: Settings,
    theme: themes::TerminalTheme,
    focus_scope: FocusHandle,
    focus: FocusHandle,
    frame: Rc<Frame>,
    ink: Ink,
    title: String,
    active: Option<String>,
    tabs: Vec<TerminalStatus>,
    viewport: Option<(SurfaceHeader, Vec<alacritty_terminal::term::cell::Cell>)>,
    pictures: Pictures,
    pixels: BTreeMap<u64, Arc<gpui::RenderImage>>,
    geometry: Option<(Bounds<Pixels>, Size<Pixels>)>,
    pointer: interaction::Pointer,
    query: Option<(Entity<TextInput>, Subscription)>,
    search_query: Option<String>,
    held_keys: BTreeMap<KeyIdentity, String>,
    paste: Option<String>,
    desktop: desktop::Desktop,
    focused: bool,
    _focus: [Subscription; 3],
    notice: Option<String>,
    finished: Option<String>,
    modes: TermMode,
    marked: Option<String>,
    caret: Option<Bounds<Pixels>>,
    size: Option<(u16, u16, u16, u16)>,
    scroll: f32,
    shown: bool,
    blink: bool,
    standalone: bool,
    visible: bool,
    viewport_group: Arc<[String]>,
    _updates: Option<Task<()>>,
    _blink: Task<()>,
}

impl RemoteTerminal {
    fn new(
        connection: Connection,
        updates: Option<Updates>,
        theme: themes::TerminalTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let standalone = updates.is_some();
        if standalone {
            focus.focus(window, cx);
        }
        let updates = updates.map(|mut updates| {
            cx.spawn_in(window, async move |view, cx| {
                while let Some(updates) = updates.next().await {
                    if view
                        .update_in(cx, |view, window, cx| {
                            for update in updates {
                                view.update_surface(update, window, cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        let blink = cx.spawn(async |view, cx| {
            loop {
                cx.background_executor().timer(crate::term::BLINK).await;
                if view
                    .update(cx, |view, cx| {
                        if view.blink {
                            view.shown = !view.shown;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let refocus =
            |view: &mut Self, window: &mut Window, cx: &mut Context<Self>| view.refocus(window, cx);
        Self {
            focus_scope: cx.focus_handle(),
            _focus: [
                cx.observe_window_activation(window, refocus),
                cx.on_focus(&focus, window, refocus),
                cx.on_blur(&focus, window, refocus),
            ],
            active: None,
            tabs: Vec::new(),
            viewport: None,
            pictures: Pictures::default(),
            pixels: BTreeMap::new(),
            geometry: None,
            pointer: Default::default(),
            query: None,
            search_query: None,
            held_keys: BTreeMap::new(),
            paste: None,
            desktop: desktop::Desktop::default(),
            focused: standalone,
            connection,
            settings: crate::settings::SettingsStore::get(cx).clone(),
            focus,
            frame: Rc::new(Frame::default()),
            ink: Ink::new(&theme, &Colors::default()),
            theme,
            title: "Loomterm".into(),
            notice: Some("Connecting to Loomterm Daemon…".into()),
            finished: None,
            modes: TermMode::empty(),
            marked: None,
            caret: None,
            size: None,
            scroll: 0.,
            shown: true,
            blink: false,
            standalone,
            visible: standalone,
            viewport_group: Arc::from([]),
            _updates: updates,
            _blink: blink,
        }
    }

    fn update_surface(&mut self, update: Update, window: &mut Window, cx: &mut Context<Self>) {
        match update {
            Update::Active(id) => {
                if self.active.as_ref() != Some(&id) {
                    use gpui::Focusable as _;
                    if self
                        .query
                        .as_ref()
                        .is_some_and(|(input, _)| input.focus_handle(cx).is_focused(window))
                    {
                        window.focus(&self.focus, cx);
                    }
                    self.query = None;
                    self.search_query = None;
                    self.held_keys.clear();
                }
                self.active = Some(id);
                self.viewport = None;
                self.pixels.clear();
                self.frame = Rc::new(Frame::default());
                self.pointer = Default::default();
                self.finished = None;
                self.marked = None;
                self.paste = None;
                self.desktop.clear_clipboard();
                self.modes = TermMode::empty();
                self.size = None;
                self.blink = false;
            }
            Update::Tabs(tabs) => self.tabs = tabs,
            Update::Workspace(_) | Update::Terminal(_) | Update::Handoff => return,
            Update::Images {
                terminal,
                mut pictures,
            } => {
                if self.visible
                    && self.active.as_deref() == Some(&terminal)
                    && let Some((header, _)) = &self.viewport
                {
                    pictures.retain(|version, _| {
                        header
                            .images
                            .iter()
                            .any(|placement| placement.image.version == *version)
                    });
                    self.pixels = pictures;
                }
            }
            Update::Surface {
                terminal,
                header,
                cells,
            } => {
                if !self.visible || self.active.as_deref() != Some(&terminal) {
                    return;
                }
                if let Some((old, _)) = &self.viewport {
                    self.pointer.update_viewport(old, &header);
                }
                self.modes = TermMode::from_bits_truncate(header.modes);
                self.blink = header.cursor.blinking;
                self.pixels.retain(|version, _| {
                    header
                        .images
                        .iter()
                        .any(|placement| placement.image.version == *version)
                });
                self.viewport = Some((header, cells));
                self.reproject();
            }
            Update::Title(terminal, title) => {
                if self.active.as_deref() == Some(&terminal) {
                    self.title = title;
                }
            }
            Update::Notice(notice) => self.notice = Some(notice),
            Update::Disconnected => {
                self.desktop.clear_clipboard();
                self.clear_notifications(cx);
            }
            Update::Desktop(event) => self.desktop_event(event, window, cx),
            Update::DesktopCompleted { terminal, ticket } => {
                self.desktop_completed(&terminal, ticket)
            }
            Update::DesktopCommit {
                terminal,
                ticket,
                until,
            } => self.desktop_commit(&terminal, ticket, until, window, cx),
            Update::Finished {
                terminal,
                state,
                capture_error,
            } => {
                if self.active.as_deref() != Some(&terminal) {
                    return;
                }
                let status = match state {
                    TerminalState::Exited { code: Some(code) } => {
                        format!("Exited with code {code}")
                    }
                    TerminalState::Stopped => "Stopped".into(),
                    TerminalState::Failed { message } => format!("Failed: {message}"),
                    _ => "Terminal finished".into(),
                };
                self.finished = Some(match capture_error {
                    Some(error) => format!("{status}. Final viewport unavailable: {error}"),
                    None => status,
                });
                self.notice = None;
                self.blink = false;
                self.marked = None;
                self.desktop.clear_clipboard();
            }
        }
        cx.notify();
    }

    fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.visible && !visible {
            self.viewport = None;
            self.frame = Rc::new(Frame::default());
            crate::term::drop_pictures(self.pictures.release(), window);
            self.pixels.clear();
            self.pointer = Default::default();
            self.desktop.discard_write();
            self.blink = false;
            self.size = None;
            cx.notify();
        }
        self.visible = visible;
    }

    fn send(&mut self, command: Command, cx: &mut Context<Self>) -> bool {
        if self.active.is_none() {
            return false;
        }
        if self.finished.is_some() && !matches!(command, Command::Select(_) | Command::New) {
            return false;
        }
        let dismiss_clipboard =
            matches!(command, Command::Select(_) | Command::New | Command::Close);
        match self.connection.send(self.active.clone(), command) {
            Ok(()) => {
                if dismiss_clipboard {
                    self.desktop.clear_clipboard();
                }
                true
            }
            Err(message) => {
                self.notice = Some(message.into());
                cx.notify();
                false
            }
        }
    }

    fn key(&mut self, stroke: &Keystroke, action: Action, cx: &mut Context<Self>) {
        let mods = stroke.modifiers;
        let identity = KeyIdentity::of(&stroke.key);
        let pressed = (action == Action::Release)
            .then(|| self.held_keys.remove(&identity))
            .flatten();
        let name = match action {
            Action::Press => stroke.key.as_str(),
            Action::Repeat => self
                .held_keys
                .get(&identity)
                .map_or(stroke.key.as_str(), String::as_str),
            Action::Release => match &pressed {
                Some(name) => name,
                None => return,
            },
        };
        let key = Key {
            name,
            text: stroke.key_char.as_deref().unwrap_or_default(),
            shift: mods.shift,
            ctrl: mods.control,
            alt: mods.alt,
            platform: mods.platform,
            action,
            unshifted: None,
        };
        let mode = self.modes;
        let kitty = Kitty {
            disambiguate: mode.contains(TermMode::DISAMBIGUATE_ESC_CODES),
            events: mode.contains(TermMode::REPORT_EVENT_TYPES),
            alternates: mode.contains(TermMode::REPORT_ALTERNATE_KEYS),
            all: mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC),
            text: mode.contains(TermMode::REPORT_ASSOCIATED_TEXT),
        };
        if let Some(bytes) = keys::encode(&key, mode.contains(TermMode::APP_CURSOR), kitty) {
            if self.send(Command::Input(bytes), cx) && kitty.events && action == Action::Press {
                self.held_keys.insert(identity, stroke.key.clone());
            }
            cx.stop_propagation();
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum KeyIdentity {
    #[cfg(windows)]
    Code(u16),
    Name(String),
}

impl KeyIdentity {
    fn of(name: &str) -> Self {
        #[cfg(windows)]
        if let Some((code, _)) = crate::term::win32::virtual_key(name) {
            return Self::Code(code);
        }
        Self::Name(name.to_owned())
    }
}

impl Drop for RemoteTerminal {
    fn drop(&mut self) {
        if self.standalone {
            self.connection.close();
        }
    }
}

impl Render for RemoteTerminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window) && window.is_window_active();
        let cursor = self.frame.cursor.clone().and_then(|cursor| {
            if self.finished.is_some() || (focused && self.blink && !self.shown) {
                return None;
            }
            let shape = if focused {
                cursor.shape
            } else {
                CursorShape::HollowBlock
            };
            Some((cursor, shape))
        });
        let title = if self.title.is_empty() {
            "Loomterm"
        } else {
            &self.title
        };
        if self.standalone {
            match &self.finished {
                Some(status) => window.set_window_title(&format!("{title} ({status})")),
                None => window.set_window_title(title),
            }
        }
        let root = div()
            .id("remote-terminal")
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .key_context(crate::term::input::CONTEXT)
            .size_full()
            .overflow_hidden()
            .text_color(self.ink.fg)
            .px(px(self.settings.padding_x))
            .py(px(self.settings.padding_y))
            .on_action(cx.listener(|view, _: &Copy, window, cx| {
                if view.can_run_action(window) {
                    view.copy(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|view, _: &Paste, window, cx| {
                if view.can_run_action(window) {
                    view.paste(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|view, _: &SelectAll, window, cx| {
                if view.can_run_action(window) {
                    view.select_visible(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|view, _: &Find, window, cx| {
                if view.can_run_action(window) {
                    view.open_find(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|view, _: &Clear, window, cx| {
                view.run_terminal_action(Command::Clear, window, cx);
            }))
            .on_action(cx.listener(|view, _: &ResetInputModes, window, cx| {
                view.run_terminal_action(Command::ResetInputModes, window, cx);
            }))
            .on_action(cx.listener(|view, _: &PreviousPrompt, window, cx| {
                view.run_terminal_action(Command::JumpPrompt { up: true }, window, cx);
            }))
            .on_action(cx.listener(|view, _: &NextPrompt, window, cx| {
                view.run_terminal_action(Command::JumpPrompt { up: false }, window, cx);
            }))
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if view.shortcuts(event, window, cx)
                    || !view.focus.is_focused(window)
                    || view.paste.is_some()
                {
                    return;
                }
                if event.is_held
                    && view.modes.contains(TermMode::REPORT_EVENT_TYPES)
                    && !view
                        .held_keys
                        .contains_key(&KeyIdentity::of(&event.keystroke.key))
                {
                    return;
                }
                if !event.prefer_character_input {
                    view.key(
                        &event.keystroke,
                        if event.is_held {
                            Action::Repeat
                        } else {
                            Action::Press
                        },
                        cx,
                    );
                }
            }))
            .on_key_up(cx.listener(|view, event: &KeyUpEvent, _, cx| {
                view.key(&event.keystroke, Action::Release, cx);
            }));
        // The Workspace supplies the theme background, wallpaper, and window translucency.
        let root = if self.standalone {
            root.bg(self.ink.bg)
        } else if self.ink.bg != self.theme.background {
            root.bg(self.ink.bg.alpha(self.settings.background_opacity))
        } else {
            root
        };
        let look = match remote_look(&self.settings, self.settings.font_size, &self.ink, window) {
            Ok(look) => look,
            Err(error) => {
                return FocusScope::new(&self.focus_scope)
                    .root()
                    .size_full()
                    .child(root.child(format!("{error:#}")));
            }
        };
        let grid = remote_grid(
            cx.entity(),
            self.frame.clone(),
            cursor,
            self.marked.clone(),
            look,
            self.pictures.remote(
                self.viewport
                    .as_ref()
                    .map_or(&[], |(header, _)| header.images.as_slice()),
                &self.pixels,
            ),
        );
        let bar = self.toolbar(cx);
        let scrollbar = self.viewport.as_ref().and_then(|(header, cells)| {
            // History can survive a screen clear or a full-screen application.
            // Keep wheel access to it without drawing a thumb over an unfilled live view.
            let fills_screen = header.cursor.point.line >= header.lines as i32 - 1
                || cells
                    .rchunks(header.columns)
                    .next()
                    .is_some_and(|row| row.iter().any(|cell| !cell.is_empty()));
            if header.display_offset == 0 && !fills_screen {
                return None;
            }
            scrollbar::bar(
                Span::new(header.history_size, header.lines, header.display_offset),
                self.focus.clone(),
                Self::scroll_thumb,
                window,
                cx,
            )
        });
        let grid = self
            .interactive_grid(grid, cx)
            .relative()
            .children(scrollbar);
        FocusScope::new(&self.focus_scope)
            .root()
            .size_full()
            .child(root.child(bar).child(grid))
            .children(self.clipboard_prompt(cx))
            .children(self.notice.iter().map(|notice| {
                div()
                    .absolute()
                    .left(px(10.))
                    .bottom(px(8.))
                    .bg(self.ink.bg)
                    .child(notice.clone())
            }))
    }
}

impl RemoteTerminal {
    fn scroll_thumb(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.send(Command::ScrollTo(offset), cx);
    }

    fn can_run_action(&self, window: &Window) -> bool {
        self.focus.is_focused(window) && self.paste.is_none()
    }

    fn run_terminal_action(&mut self, command: Command, window: &Window, cx: &mut Context<Self>) {
        if self.can_run_action(window) {
            self.send(command, cx);
        } else {
            cx.propagate();
        }
    }
}

impl GridView for RemoteTerminal {
    fn grid_layout(
        &mut self,
        bounds: Bounds<Pixels>,
        cell: Size<Pixels>,
        caret: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.geometry = Some((bounds, cell));
        self.caret = caret.map(|(row, column)| {
            Bounds::new(
                bounds.origin + point(cell.width * column as f32, cell.height * row as f32),
                cell,
            )
        });
        let columns = ((bounds.size.width / cell.width) as usize).clamp(2, MAX_COLUMNS);
        let rows = ((bounds.size.height / cell.height) as usize)
            .clamp(1, MAX_LINES.min(MAX_CELLS / columns));
        let physical = |value| ((f32::from(value) * window.scale_factor()).round() as u16).max(1);
        let size = (
            columns as u16,
            rows as u16,
            physical(cell.width),
            physical(cell.height),
        );
        if self.size != Some(size)
            && self.send(
                Command::Resize(GridSize {
                    columns: size.0,
                    rows: size.1,
                    cell_width: size.2,
                    cell_height: size.3,
                }),
                cx,
            )
        {
            self.size = Some(size);
        }
    }

    fn grid_focus(&self) -> &FocusHandle {
        &self.focus
    }

    fn grid_cursor(&self, (row, column): (usize, usize)) -> (f32, f32) {
        (row as f32, column as f32)
    }
}

impl EntityInputHandler for RemoteTerminal {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self
            .marked
            .as_ref()
            .map_or(0, |text| text.encode_utf16().count());
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            self.send(Command::Input(text.as_bytes().to_vec()), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.finished.is_some() {
            return;
        }
        self.marked = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.caret
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
