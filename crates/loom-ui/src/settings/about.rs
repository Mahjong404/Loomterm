use super::{Setting, Updates};
use crate::WorkspaceView;
use ely_gpui_component::{
    buttons::Button,
    primitives::IconName,
    settings::{SettingsRow, SettingsSection},
    theme::{ActiveTheme, ControlSize},
};
use gpui::{App, Context, Div, Image, ImageFormat, ParentElement, Styled, div, img, px, rgb};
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

fn icon(cx: &App) -> Arc<Image> {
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

fn link(id: &'static str, label: &'static str, url: &'static str) -> Button {
    Button::new(id, label)
        .size(ControlSize::Sm)
        .icon(IconName::ArrowUpRight)
        .on_click(move |_, _, cx| cx.open_url(url))
}

impl WorkspaceView {
    pub(super) fn about_page(&self, cx: &mut Context<Self>) -> Div {
        let heading = self
            .sheet_card()
            .items_center()
            .child(img(icon(cx)).size(px(62.)).flex_shrink_0())
            .child(div().text_xl().child("Loomterm"))
            .child(format!(
                "{} {} · {}",
                self.tr(crate::i18n::Key::Version),
                env!("CARGO_PKG_VERSION"),
                std::env::consts::ARCH
            ));
        let title = self.tr(crate::i18n::Key::SoftwareUpdate);
        let status = match &self.updates {
            Updates::Idle => self.tr(crate::i18n::Key::NotChecked).to_owned(),
            Updates::Checking => self.tr(crate::i18n::Key::Checking).to_owned(),
            Updates::Current => self.tr(crate::i18n::Key::UpToDate).to_owned(),
            Updates::Available(download) => {
                format!(
                    "{} {}",
                    self.tr(crate::i18n::Key::Available),
                    download.version
                )
            }
            Updates::Applying => self.tr(crate::i18n::Key::UpdateApplying).to_owned(),
            Updates::Failed => self
                .tr(crate::i18n::Key::CheckFailedVerifyNetworkAccess)
                .to_owned(),
        };
        let mut update = self
            .sheet_card()
            .child(div().text_lg().child(self.tr(crate::i18n::Key::Updates)))
            .child(self.setting_row(
                Setting::Updates,
                self.tr(crate::i18n::Key::AutomaticallyCheckForUpdates),
                self.prefs.automatic_updates,
                cx,
            ))
            .child(
                div()
                    .text_color(rgb(self.theme.text_secondary))
                    .child(self.tr(crate::i18n::Key::CheckAtStartupAndOnce)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().flex().flex_col().child(title).child(status))
                    .child(self.sheet_button(
                        "check-releases",
                        self.tr(crate::i18n::Key::CheckForUpdates),
                        cx,
                        |this, cx| this.check_updates(false, cx),
                    )),
            );
        if let Updates::Available(download) = &self.updates {
            let url = download.url.clone();
            update = update
                .child(
                    div()
                        .text_color(rgb(self.theme.text_secondary))
                        .child(format!(
                            "{} {}",
                            self.tr(crate::i18n::Key::UpdateHash),
                            download.sha256
                        )),
                )
                .child(div().flex().items_center().gap_2().child(self.sheet_button(
                    "open-update-package",
                    self.tr(crate::i18n::Key::OpenDownload),
                    cx,
                    move |_, cx| cx.open_url(&url),
                )))
                .child(
                    div()
                        .text_color(rgb(self.theme.text_secondary))
                        .child(self.tr(crate::i18n::Key::VerifyDownloadHash)),
                );
            #[cfg(windows)]
            {
                update = update
                    .child(
                        div()
                            .text_color(rgb(self.theme.text_secondary))
                            .child(self.tr(crate::i18n::Key::UpdateDrainNotice)),
                    )
                    .child(self.sheet_button(
                        "install-update-package",
                        self.tr(crate::i18n::Key::InstallUpdate),
                        cx,
                        |this, cx| this.apply_update(cx),
                    ));
            }
        }
        let links = SettingsSection::new(self.tr(crate::i18n::Key::Links))
            .row(
                SettingsRow::new(self.tr(crate::i18n::Key::Maintainer)).control(link(
                    "maintainer",
                    "Mahjong404",
                    "https://github.com/Mahjong404",
                )),
            )
            .row(
                SettingsRow::new(self.tr(crate::i18n::Key::Repository)).control(link(
                    "project",
                    "GitHub",
                    "https://github.com/Mahjong404/Loomterm",
                )),
            )
            .row(
                SettingsRow::new(self.tr(crate::i18n::Key::Upstream)).control(link(
                    "upstream",
                    "ELYTerminal 0.2.8",
                    "https://github.com/ELY-Open-Source/ELYTerminal",
                )),
            )
            .row(
                SettingsRow::new(self.tr(crate::i18n::Key::License)).control(link(
                    "license",
                    "MIT",
                    "https://github.com/Mahjong404/Loomterm/blob/main/LICENSE",
                )),
            )
            .row(
                SettingsRow::new(self.tr(crate::i18n::Key::ThirdPartyLicenses)).control(link(
                    "notices",
                    self.tr(crate::i18n::Key::Notices),
                    concat!(
                        "https://github.com/Mahjong404/Loomterm/releases/download/v",
                        env!("CARGO_PKG_VERSION"),
                        "/THIRD-PARTY-LICENSES.txt"
                    ),
                )),
            );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_lg().child(self.tr(crate::i18n::Key::About)))
            .child(heading)
            .child(update)
            .child(links)
    }
}
