//! Winc-style About & Updates page using unified 12px glass cards and consistent
//! 8px buttons across Hero, Updates, and Links.
use super::SettingsWindow;
use crate::{
    i18n::Key,
    settings::Updates,
    theme::{LayeredGlass, ThemeTokens},
    ui_tokens::{RADIUS_CTRL, TEXT_BASE, TEXT_MD, TEXT_SM, unified_card},
};
use ely_gpui_component::{
    forms::Switch,
    primitives::{Icon, IconName},
    theme::{ActiveTheme, IconSize},
};
use gpui::{
    App, Context, Div, Image, ImageFormat, InteractiveElement, ParentElement,
    StatefulInteractiveElement, Styled, div, img, prelude::FluentBuilder, px, rgb,
};
use std::sync::{Arc, OnceLock};

const ICONS: [[&[u8]; 3]; 2] = [
    [
        include_bytes!("../../../../assets/icons/loomterm.svg"),
        include_bytes!("../../../../assets/icons/loomterm-precise.svg"),
        include_bytes!("../../../../assets/icons/loomterm-soft.svg"),
    ],
    [
        include_bytes!("../../../../assets/icons/loomterm-dark.svg"),
        include_bytes!("../../../../assets/icons/loomterm-dark-precise.svg"),
        include_bytes!("../../../../assets/icons/loomterm-dark-soft.svg"),
    ],
];
static IMAGES: [[OnceLock<Arc<Image>>; 3]; 2] = [const { [const { OnceLock::new() }; 3] }; 2];

fn app_icon(cx: &App) -> Arc<Image> {
    let theme = cx.theme();
    let appearance = usize::from(theme.is_dark());
    let corner = if theme.radius_scale < 1.0 {
        1
    } else if theme.radius_scale > 1.0 {
        2
    } else {
        0
    };
    IMAGES[appearance][corner]
        .get_or_init(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                ICONS[appearance][corner].into(),
            ))
        })
        .clone()
}

fn unified_link_btn(
    id: &'static str,
    label: &'static str,
    url: &'static str,
    theme: ThemeTokens,
    glass: LayeredGlass,
) -> impl gpui::IntoElement {
    div()
        .id(id)
        .cursor_pointer()
        .px_2p5()
        .py_1()
        .rounded(px(RADIUS_CTRL))
        .border_1()
        .border_color(glass.border_subtle(theme))
        .bg(glass.bg_window(theme))
        .text_size(px(TEXT_MD))
        .text_color(rgb(theme.text_primary))
        .flex()
        .items_center()
        .gap_1()
        .hover(move |s| s.bg(glass.hover_overlay(theme)))
        .child(label)
        .child(
            Icon::new(IconName::ArrowUpRight)
                .size(IconSize::Xs)
                .color(rgb(theme.text_secondary)),
        )
        .on_click(move |_, _, cx| cx.open_url(url))
}

impl SettingsWindow {
    pub(super) fn about_page(
        &self,
        theme: ThemeTokens,
        glass: LayeredGlass,
        cx: &mut Context<Self>,
    ) -> Div {
        let ws = self.workspace.read(cx);
        let auto_updates = ws.prefs.automatic_updates;
        let status = match &ws.updates {
            Updates::Idle => self.tr(cx, Key::NotChecked).to_owned(),
            Updates::Checking => self.tr(cx, Key::Checking).to_owned(),
            Updates::Current => self.tr(cx, Key::UpToDate).to_owned(),
            Updates::Available(d) => format!("{} {}", self.tr(cx, Key::Available), d.version),
            Updates::Applying => self.tr(cx, Key::UpdateApplying).to_owned(),
            Updates::Failed => self.tr(cx, Key::CheckFailedVerifyNetworkAccess).to_owned(),
        };
        let available = match &ws.updates {
            Updates::Available(d) => Some(d.clone()),
            _ => None,
        };
        let workspace = self.workspace.clone();
        let workspace_check = self.workspace.clone();

        // Winc centered hero card (unified 12px glass card)
        let hero = unified_card(theme, glass)
            .p_6()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .child(img(app_icon(cx)).size(px(64.)).flex_shrink_0())
            .child(
                div()
                    .text_xl()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Loomterm"),
            )
            .child(
                div()
                    .text_size(px(TEXT_MD))
                    .text_color(rgb(theme.text_secondary))
                    .child(format!(
                        "{} {} · {}",
                        self.tr(cx, Key::Version),
                        env!("CARGO_PKG_VERSION"),
                        std::env::consts::ARCH
                    )),
            );

        // Updates card (unified 12px glass card)
        let mut updates = unified_card(theme, glass)
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(TEXT_BASE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.tr(cx, Key::Updates)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(TEXT_MD))
                                    .child(self.tr(cx, Key::AutomaticallyCheckForUpdates)),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .text_color(rgb(theme.text_secondary))
                                    .child(self.tr(cx, Key::CheckAtStartupAndOnce)),
                            ),
                    )
                    .child(Switch::new("auto-updates", auto_updates).on_change(
                        move |on, _, cx| {
                            workspace.update(cx, |v, cx| {
                                v.prefs.automatic_updates = on;
                                if on {
                                    v.check_updates(false, cx);
                                }
                                cx.notify();
                            });
                        },
                    )),
            )
            .child(div().h(px(1.)).bg(glass.border_subtle(theme)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(TEXT_MD))
                                    .child(self.tr(cx, Key::SoftwareUpdate)),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .text_color(rgb(theme.text_secondary))
                                    .child(status),
                            ),
                    )
                    .child(
                        div()
                            .id("check-updates-btn")
                            .cursor_pointer()
                            .px_3()
                            .py_1()
                            .rounded(px(RADIUS_CTRL))
                            .border_1()
                            .border_color(glass.border_strong(theme))
                            .bg(glass.card_bg(theme))
                            .text_size(px(TEXT_MD))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(theme.text_primary))
                            .hover(move |s| s.bg(glass.hover_overlay(theme)))
                            .child(self.tr(cx, Key::CheckForUpdates))
                            .on_click(move |_, _, cx| {
                                workspace_check.update(cx, |v, cx| v.check_updates(false, cx));
                            }),
                    ),
            );

        if let Some(dl) = available {
            let url = dl.url.clone();
            #[cfg(windows)]
            let ws_install = self.workspace.clone();
            updates = updates
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(rgb(theme.text_secondary))
                        .child(format!("{} {}", self.tr(cx, Key::UpdateHash), dl.sha256)),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(rgb(theme.text_secondary))
                        .child(self.tr(cx, Key::VerifyDownloadHash)),
                )
                .when(cfg!(windows), |d| {
                    d.child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(theme.text_secondary))
                            .child(self.tr(cx, Key::UpdateDrainNotice)),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("open-dl-btn")
                                .cursor_pointer()
                                .px_2p5()
                                .py_1()
                                .rounded(px(RADIUS_CTRL))
                                .border_1()
                                .border_color(glass.border_subtle(theme))
                                .text_size(px(TEXT_MD))
                                .child(self.tr(cx, Key::OpenDownload))
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                        .child(
                            #[cfg(windows)]
                            div()
                                .id("install-upd-btn")
                                .cursor_pointer()
                                .px_2p5()
                                .py_1()
                                .rounded(px(RADIUS_CTRL))
                                .border_1()
                                .border_color(glass.border_strong(theme))
                                .bg(glass.selected_fill(theme))
                                .text_size(px(TEXT_MD))
                                .text_color(rgb(theme.accent_primary))
                                .child(self.tr(cx, Key::InstallUpdate))
                                .on_click(move |_, _, cx| {
                                    ws_install.update(cx, |v, cx| v.apply_update(cx));
                                }),
                            #[cfg(not(windows))]
                            div(),
                        ),
                );
        }

        // Links card — EXACT SAME unified 12px glass card & row dividers!
        let mut links = unified_card(theme, glass)
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(TEXT_BASE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.tr(cx, Key::Links)),
            );
        let rows = [
            (
                Key::Maintainer,
                "about-maintainer",
                "Mahjong404",
                "https://github.com/Mahjong404",
            ),
            (
                Key::Repository,
                "about-repo",
                "GitHub",
                "https://github.com/Mahjong404/Loomterm",
            ),
            (
                Key::Upstream,
                "about-upstream",
                "ELYTerminal 0.2.8",
                "https://github.com/ELY-Open-Source/ELYTerminal",
            ),
            (
                Key::License,
                "about-license",
                "MIT",
                "https://github.com/Mahjong404/Loomterm/blob/main/LICENSE",
            ),
            (
                Key::ThirdPartyLicenses,
                "about-notices",
                self.tr(cx, Key::Notices),
                concat!(
                    "https://github.com/Mahjong404/Loomterm/releases/download/v",
                    env!("CARGO_PKG_VERSION"),
                    "/THIRD-PARTY-LICENSES.txt"
                ),
            ),
        ];
        for (i, (label_key, id, btn_label, url)) in rows.into_iter().enumerate() {
            if i > 0 {
                links = links.child(div().h(px(1.)).bg(glass.border_subtle(theme)));
            }
            links = links.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .py_0p5()
                    .child(div().text_size(px(TEXT_MD)).child(self.tr(cx, label_key)))
                    .child(unified_link_btn(id, btn_label, url, theme, glass)),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.tr(cx, Key::AboutAndUpdates)),
            )
            .child(hero)
            .child(updates)
            .child(links)
    }
}
