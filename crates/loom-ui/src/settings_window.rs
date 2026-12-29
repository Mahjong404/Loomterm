//! Independent Winc-style Settings auxiliary window (six-section left nav with
//! floating-capsule active styling + unified 12px cards + smooth page transitions),
//! synced live with `WorkspaceView`.
use crate::{
    WorkspaceView,
    i18n::{Key, translate},
    theme::resolve_window_background,
    ui_tokens::{PAGE_MS, RADIUS_CARD, TEXT_BASE, TEXT_MD, apply_floating_capsule, ease_out_cubic},
};
use ely_gpui_component::{
    primitives::{Icon, IconName},
    shell::{ResizeBorder, WindowControls, drag_region},
    theme::IconSize,
};
use gpui::{
    Animation, AnimationExt, App, AppContext, Bounds, Context, Entity, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, StatefulInteractiveElement, Styled,
    TitlebarOptions, Window, WindowBounds, WindowDecorations, WindowOptions, div,
    prelude::FluentBuilder, px, rgb, size,
};
use std::time::Duration;

mod about;
mod sections;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SettingsSectionId {
    #[default]
    Appearance,
    Terminal,
    Layout,
    Shortcuts,
    Provider,
    About,
}

const NAV: [(SettingsSectionId, Key, IconName); 6] = [
    (
        SettingsSectionId::Appearance,
        Key::AppearanceAndMaterial,
        IconName::Palette,
    ),
    (
        SettingsSectionId::Terminal,
        Key::TerminalAndShell,
        IconName::Terminal,
    ),
    (
        SettingsSectionId::Layout,
        Key::LayoutAndInteraction,
        IconName::Columns2,
    ),
    (
        SettingsSectionId::Shortcuts,
        Key::Shortcuts,
        IconName::Keyboard,
    ),
    (
        SettingsSectionId::Provider,
        Key::ProviderAndSecurity,
        IconName::Shield,
    ),
    (
        SettingsSectionId::About,
        Key::AboutAndUpdates,
        IconName::Info,
    ),
];

struct OpeningSettings;
impl gpui::Global for OpeningSettings {}

pub struct SettingsWindow {
    workspace: Entity<WorkspaceView>,
    section: SettingsSectionId,
    last_backdrop: Option<gpui::WindowBackgroundAppearance>,
}

impl SettingsWindow {
    fn new(workspace: Entity<WorkspaceView>, cx: &mut Context<Self>) -> Self {
        cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
        Self {
            workspace,
            section: SettingsSectionId::Appearance,
            last_backdrop: None,
        }
    }

    fn tr(&self, cx: &App, key: Key) -> &'static str {
        translate(self.workspace.read(cx).prefs.chinese, key)
    }

    fn sync_backdrop(&mut self, window: &mut Window, cx: &App) {
        let ws = self.workspace.read(cx);
        let desired = resolve_window_background(
            ws.prefs.background_opacity,
            ws.prefs.background_blur,
            ws.prefs.backdrop,
            ws.env.supports_mica,
        );
        if self.last_backdrop != Some(desired) {
            self.last_backdrop = Some(desired);
            window.set_background_appearance(desired);
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            window.remove_window();
            cx.stop_propagation();
        }
    }
}

impl WorkspaceView {
    /// Opens the single-instance independent Winc Settings window or brings it forward.
    pub(crate) fn open_settings_window(&self, cx: &mut Context<Self>) {
        let existing = cx
            .windows()
            .into_iter()
            .find_map(|w| w.downcast::<SettingsWindow>());
        if let Some(handle) = existing {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            return;
        }
        if cx.has_global::<OpeningSettings>() {
            return;
        }
        cx.set_global(OpeningSettings);
        let workspace = cx.entity();
        let title = self.tr(Key::Settings);
        let bounds = Bounds::centered(None, size(px(880.0), px(640.0)), cx);
        let bg = resolve_window_background(
            self.prefs.background_opacity,
            self.prefs.background_blur,
            self.prefs.backdrop,
            self.env.supports_mica,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(640.0), px(460.0))),
            window_background: bg,
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                appears_transparent: true,
                traffic_light_position: cfg!(target_os = "macos")
                    .then(|| gpui::point(px(14.), px(16.))),
            }),
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            window.set_app_id("io.loomterm.Loomterm");
            cx.new(|cx| SettingsWindow::new(workspace, cx))
        });
        cx.spawn(async move |_, cx| {
            let _ = opening.await;
            let _ = cx.update(|cx| cx.remove_global::<OpeningSettings>());
        })
        .detach();
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_backdrop(window, cx);
        let (theme, glass, chinese, reduced) = {
            let ws = self.workspace.read(cx);
            (
                ws.theme,
                ws.glass(),
                ws.prefs.chinese,
                ws.prefs.reduced_motion || cx.reduce_motion(),
            )
        };
        let title_bar = div()
            .h(px(40.))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .px_3()
            .gap_2()
            .when(cfg!(target_os = "macos"), |s| s.pl(px(74.)))
            .child(
                div()
                    .text_size(px(TEXT_MD))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(translate(chinese, Key::Settings)),
            )
            .child(
                drag_region("settings-drag", window, cx)
                    .h_full()
                    .flex_1()
                    .min_w(px(12.)),
            )
            .when(!cfg!(target_os = "macos"), |s| {
                s.child(
                    WindowControls::new("settings-window-controls")
                        .on_close(|window, _| window.remove_window()),
                )
            });

        let mut nav = div()
            .w(px(208.))
            .flex_none()
            .h_full()
            .rounded(px(RADIUS_CARD))
            .border_1()
            .border_color(glass.border_subtle(theme))
            .bg(glass.bg_rail(theme))
            .p_2()
            .flex()
            .flex_col()
            .gap_1();
        for (id, label_key, icon) in NAV {
            let active = self.section == id;
            nav = nav.child(
                apply_floating_capsule(div(), theme, glass, active)
                    .id(format!("set-nav-{id:?}"))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .px_2p5()
                    .py_2()
                    .cursor_pointer()
                    .text_size(px(TEXT_MD))
                    .when(active, |d| {
                        d.text_color(rgb(theme.accent_primary))
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .when(!active, |d| {
                        d.text_color(rgb(theme.text_primary))
                            .hover(move |s| s.bg(glass.hover_overlay(theme)))
                    })
                    .child(Icon::new(icon).size(IconSize::Sm).color(rgb(if active {
                        theme.accent_primary
                    } else {
                        theme.text_secondary
                    })))
                    .child(translate(chinese, label_key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.section = id;
                        cx.notify();
                    })),
            );
        }

        let section = self.section;
        let content = match section {
            SettingsSectionId::Appearance => self.appearance_page(theme, glass, cx),
            SettingsSectionId::Terminal => self.terminal_page(theme, glass, cx),
            SettingsSectionId::Layout => self.layout_page(theme, glass, cx),
            SettingsSectionId::Shortcuts => self.shortcuts_page(theme, glass, cx),
            SettingsSectionId::Provider => self.provider_page(theme, glass, cx),
            SettingsSectionId::About => self.about_page(theme, glass, cx),
        };
        let animated_content = if !reduced {
            content
                .with_animation(
                    format!("settings-page-{section:?}"),
                    Animation::new(Duration::from_millis(PAGE_MS)),
                    |d, t| {
                        let e = ease_out_cubic(t);
                        d.opacity(e).ml(px(12.0 * (1.0 - e)))
                    },
                )
                .into_any_element()
        } else {
            content.into_any_element()
        };

        let body = div()
            .id("settings-window-root")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(if window.is_maximized() { 4. } else { 16. }))
            .border_1()
            .border_color(glass.border_strong(theme))
            .bg(glass.bg_window(theme))
            .text_color(rgb(theme.text_primary))
            .text_size(px(TEXT_BASE))
            .on_key_down(cx.listener(Self::on_key))
            .child(title_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_2p5()
                    .px_2p5()
                    .pb_2p5()
                    .child(nav)
                    .child(
                        div()
                            .id("settings-content-scroll")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .rounded(px(RADIUS_CARD))
                            .border_1()
                            .border_color(glass.border_subtle(theme))
                            .bg(glass.bg_rail(theme))
                            .p_5()
                            .overflow_y_scroll()
                            .child(animated_content),
                    ),
            );

        ResizeBorder::new()
            .when(!glass.opaque, ResizeBorder::glass)
            .child(body)
    }
}
