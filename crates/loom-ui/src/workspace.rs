use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, WindowAppearance, div, px, rgb,
};

use crate::{
    AboutCard, AgentFilter, Breakpoints, SecurityEntry, TerminalGrid, TerminalInput, ThemeTokens,
    UpdateStatus, group_panes, repository::RepositoryGroup, terminal_canvas::terminal_canvas,
};
use std::sync::mpsc;

pub struct WorkspaceView {
    show_sidebar: bool,
    show_files: bool,
    show_status: bool,
    settings_open: bool,
    theme: ThemeTokens,
    provider_status: String,
    terminal: TerminalGrid,
    terminal_input: Option<mpsc::Sender<TerminalInput>>,
    focus: FocusHandle,
    repository_groups: Vec<RepositoryGroup>,
    agent_filter: AgentFilter,
    security: SecurityEntry,
    about: AboutCard,
}

impl WorkspaceView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme = if matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ) {
            ThemeTokens::dark()
        } else {
            ThemeTokens::light()
        };
        let focus = cx.focus_handle().tab_stop(true);
        window.focus(&focus, cx);
        cx.notify();
        Self {
            show_sidebar: true,
            show_files: false,
            show_status: true,
            settings_open: false,
            theme,
            provider_status: "Connecting to provider…".into(),
            terminal: TerminalGrid {
                rows: vec!["Waiting for a terminal view.".into()],
                ..Default::default()
            },
            terminal_input: None,
            focus,
            repository_groups: group_panes([("loomterm-desktop-main".into(), None)]),
            agent_filter: AgentFilter::All,
            security: SecurityEntry::default(),
            about: AboutCard::new(env!("CARGO_PKG_VERSION"), std::env::consts::ARCH),
        }
    }

    pub fn set_terminal_input(&mut self, input: mpsc::Sender<TerminalInput>) {
        self.terminal_input = Some(input);
    }

    pub fn set_repository_groups(&mut self, groups: Vec<RepositoryGroup>) {
        self.repository_groups = groups;
    }

    pub fn set_agent_filter(&mut self, filter: AgentFilter) {
        self.agent_filter = filter;
    }

    pub fn set_security_state(
        &mut self,
        trusted: Vec<(String, u64)>,
        pending: usize,
        draining: bool,
    ) {
        self.security.revoke_all();
        for (terminal_id, lease_epoch) in trusted {
            self.security.trust(terminal_id, lease_epoch);
        }
        self.security.set_pending_approvals(pending);
        self.security.set_draining(draining);
    }

    pub fn set_about_card(&mut self, about: AboutCard) {
        self.about = about;
    }

    pub fn set_terminal_snapshot(
        &mut self,
        provider_status: impl Into<String>,
        terminal: TerminalGrid,
        cx: &mut Context<Self>,
    ) {
        let provider_status = provider_status.into();
        if self.provider_status == provider_status && self.terminal == terminal {
            return;
        }
        self.provider_status = provider_status;
        self.terminal = terminal;
        cx.notify();
    }

    fn button(
        label: impl Into<SharedString>,
        color: u32,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = label.into();
        div()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .bg(rgb(color))
            .cursor_pointer()
            .id(label.clone())
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
    }

    fn topbar(&self, narrow: Breakpoints, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.theme;
        div()
            .h(px(40.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(10.0))
            .text_color(rgb(tokens.text_primary))
            .child(Self::button(
                "☰",
                tokens.accent_selected,
                move |this, _, cx| {
                    this.show_sidebar = !this.show_sidebar;
                    if narrow.sidebar_overlay && this.show_sidebar {
                        this.show_files = false;
                    }
                    cx.notify();
                },
                cx,
            ))
            .child(Self::button(
                "Settings",
                tokens.accent_selected,
                |this, _, cx| {
                    this.settings_open = !this.settings_open;
                    cx.notify();
                },
                cx,
            ))
            .child(Self::button(
                "Files / Git",
                tokens.accent_selected,
                move |this, _, cx| {
                    this.show_files = !this.show_files;
                    if narrow.sidebar_overlay && this.show_files {
                        this.show_sidebar = false;
                    }
                    cx.notify();
                },
                cx,
            ))
            .child(Self::button(
                "Status",
                tokens.accent_selected,
                |this, _, cx| {
                    this.show_status = !this.show_status;
                    cx.notify();
                },
                cx,
            ))
            .child(div().flex_1())
            .child(div().text_color(rgb(tokens.text_secondary)).child(format!(
                "Safety · {} trusted · {} approvals{}",
                self.security.trusted().len(),
                self.security.pending_approvals(),
                if self.security.is_draining() {
                    " · Draining(Wait)"
                } else {
                    ""
                }
            )))
    }

    fn repository_surface(&self, tokens: ThemeTokens) -> impl IntoElement {
        let groups = self.repository_groups.iter().map(|group| {
            div().text_color(rgb(tokens.text_secondary)).child(format!(
                "{} · {} panes",
                group.label,
                group.panes.len()
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child("Repository · Agent · Terminals")
            .child(format!("Agent filter · {:?}", self.agent_filter))
            .children(groups)
    }

    fn files_surface(&self, tokens: ThemeTokens) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .text_color(rgb(tokens.text_primary))
            .child("Files / Git · read only")
            .child("Directory navigation stays within the selected root")
            .child("Git status · loading on demand")
    }

    fn surface(&self, title: &'static str, body: impl IntoElement) -> impl IntoElement {
        div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .rounded(px(11.0))
            .border_1()
            .border_color(rgb(self.theme.border_subtle))
            .bg(rgb(self.theme.bg_surface))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().text_color(rgb(self.theme.text_primary)).child(title))
            .child(body)
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let narrow = Breakpoints::for_width(f32::from(viewport.width));
        let tokens = self.theme;
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(6.0))
            .bg(rgb(tokens.bg_window))
            .text_color(rgb(tokens.text_primary))
            .track_focus(&self.focus)
            .child(self.topbar(narrow, cx))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                if this.settings_open {
                    return;
                }
                let modifiers = event.keystroke.modifiers;
                let bits = u8::from(modifiers.shift)
                    | (u8::from(modifiers.alt) << 1)
                    | (u8::from(modifiers.control) << 2)
                    | (u8::from(modifiers.platform) << 3);
                if let Some(input) = &this.terminal_input {
                    let _ = input.send(TerminalInput::Key {
                        key: event.keystroke.key.clone(),
                        modifiers: bits,
                    });
                }
            }));

        let mut content = div().flex_1().min_h(px(0.0)).flex().gap(px(7.0));
        if narrow.vertical_split {
            content = content.flex_col();
        }
        let show_sidebar = self.show_sidebar && !narrow.sidebar_overlay;
        let show_files = self.show_files && !narrow.files_overlay;
        if show_sidebar {
            content = content.child(
                div()
                    .w(px(266.0))
                    .flex_shrink_0()
                    .h_full()
                    .rounded(px(11.0))
                    .bg(rgb(tokens.bg_surface))
                    .p(px(12.0))
                    .child(self.repository_surface(tokens)),
            );
        }
        content = content.child(
            self.surface(
                "Terminal workspace",
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .rounded(px(7.0))
                    .overflow_hidden()
                    .child(terminal_canvas(
                        self.terminal.clone(),
                        tokens.bg_terminal,
                        tokens.text_primary,
                        self.terminal_input.clone(),
                    )),
            ),
        );
        if show_files {
            content = content.child(
                div()
                    .w(px(215.0))
                    .flex_shrink_0()
                    .h_full()
                    .rounded(px(11.0))
                    .bg(rgb(tokens.bg_surface))
                    .p(px(12.0))
                    .child(self.files_surface(tokens)),
            );
        }
        root = root.child(content);
        if self.show_sidebar && narrow.sidebar_overlay {
            root = root.child(
                div()
                    .absolute()
                    .top(px(46.0))
                    .left(px(6.0))
                    .bottom(px(if self.show_status { 38.0 } else { 6.0 }))
                    .w(px(266.0))
                    .rounded(px(11.0))
                    .border_1()
                    .border_color(rgb(tokens.border_subtle))
                    .bg(rgb(tokens.bg_surface))
                    .p(px(12.0))
                    .shadow_lg()
                    .child(self.repository_surface(tokens)),
            );
        }
        if self.show_files && narrow.files_overlay {
            root = root.child(
                div()
                    .absolute()
                    .top(px(46.0))
                    .right(px(6.0))
                    .bottom(px(if self.show_status { 38.0 } else { 6.0 }))
                    .w(px(215.0))
                    .rounded(px(11.0))
                    .border_1()
                    .border_color(rgb(tokens.border_subtle))
                    .bg(rgb(tokens.bg_surface))
                    .p(px(12.0))
                    .shadow_lg()
                    .child(self.files_surface(tokens)),
            );
        }
        if self.show_status {
            root = root.child(
                div()
                    .h(px(32.0))
                    .flex_shrink_0()
                    .rounded(px(9.0))
                    .bg(rgb(tokens.bg_surface))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .child(self.provider_status.clone()),
            );
        }
        if self.settings_open {
            root = root.child(
                div()
                    .absolute()
                    .top(px(48.0))
                    .left(px(16.0))
                    .w(px(320.0))
                    .rounded(px(11.0))
                    .border_1()
                    .border_color(rgb(tokens.border_subtle))
                    .bg(rgb(tokens.bg_surface))
                    .p(px(16.0))
                    .shadow_lg()
                    .child(format!(
                        "Settings · About · {} {} · Automatic update check · {}",
                        self.about.product,
                        self.about.version,
                        match self.about.update_status {
                            UpdateStatus::Idle => "ready",
                            UpdateStatus::Checking => "checking",
                            UpdateStatus::Available => "available",
                            UpdateStatus::UpToDate => "up to date",
                            UpdateStatus::Failed => "failed",
                        }
                    )),
            );
        }
        root
    }
}
