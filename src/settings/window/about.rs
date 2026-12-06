use std::sync::{Arc, LazyLock};

use ely_gpui_component::{
    buttons::Button,
    i18n::text,
    primitives::IconName,
    settings::{SettingsRow, SettingsSection},
    theme::ControlSize,
};
use gpui::{
    App, Image, ImageFormat, IntoElement, ParentElement, SharedString, Styled, div, img, px,
};

use crate::product::UPSTREAM_VERSION;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const COPYRIGHTS: &str = concat!(
    env!("CARGO_PKG_REPOSITORY"),
    "/blob/v",
    env!("CARGO_PKG_VERSION"),
    "/LICENSE"
);
const NOTICES: &str = concat!(
    env!("CARGO_PKG_REPOSITORY"),
    "/releases/download/v",
    env!("CARGO_PKG_VERSION"),
    "/THIRD-PARTY-LICENSES.txt"
);
const UPSTREAM: &str = "https://github.com/ELY-Open-Source/ELYTerminal";
static ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("../../../assets/icons/loomterm.svg").to_vec(),
    ))
});

pub(super) fn page(cx: &App) -> impl IntoElement {
    let word = |key| text(cx, key, &[]);
    let header = div()
        .flex()
        .items_center()
        .gap_4()
        .child(img(ICON.clone()).size(px(48.)).flex_shrink_0())
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_xl().child("Loomterm"))
                .child(text(
                    cx,
                    "et.about.version",
                    &[("version", env!("CARGO_PKG_VERSION"))],
                )),
        );
    let links = SettingsSection::new(word("et.about.project"))
        .row(SettingsRow::new(word("et.about.maintainer")).control(link(
            "about-maintainer",
            "Mahjong404",
            "https://github.com/Mahjong404",
        )))
        .row(SettingsRow::new(word("et.about.repository")).control(link(
            "about-repository",
            "GitHub",
            REPOSITORY,
        )))
        .row(SettingsRow::new(word("et.about.upstream")).control(link(
            "about-upstream",
            format!("ELYTerminal {UPSTREAM_VERSION}"),
            UPSTREAM,
        )))
        .row(SettingsRow::new(word("et.about.license")).control(link(
            "about-license",
            "MIT",
            COPYRIGHTS,
        )))
        .row(SettingsRow::new(word("et.about.third_party")).control(link(
            "about-notices",
            word("et.about.notices"),
            NOTICES,
        )));
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(header)
        .child(word("et.about.description"))
        .child(links)
}

fn link(id: &'static str, label: impl Into<SharedString>, url: &'static str) -> Button {
    Button::new(id, label)
        .size(ControlSize::Sm)
        .icon(IconName::ArrowUpRight)
        .on_click(move |_, _, cx| cx.open_url(url))
}
