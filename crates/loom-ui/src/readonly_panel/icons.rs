//! Semantic file-type icon mapping backed by `ely-gpui-component` (MIT/Apache).
use crate::theme::ThemeTokens;
use ely_gpui_component::primitives::IconName;
use std::path::Path;

/// Picks a crisp icon and subtle tint for a tree row based on folder state or extension.
pub(crate) fn entry_icon(
    path: &Path,
    is_dir: bool,
    expanded: bool,
    theme: ThemeTokens,
) -> (IconName, u32) {
    if is_dir {
        return (
            if expanded {
                IconName::FolderOpen
            } else {
                IconName::Folder
            },
            if theme.is_dark { 0x94A3B8 } else { 0x64748B },
        );
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "go" | "java" | "c" | "cc" | "cpp" | "h"
        | "hpp" | "cs" | "swift" | "kt" | "rb" | "php" | "lua" | "sql" | "html" | "css"
        | "scss" | "vue" | "svelte" => (IconName::FileCode, theme.accent_primary),
        "json" | "jsonc" => (IconName::FileJson, theme.state_blocked),
        "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "env" | "lock" => {
            (IconName::FileCog, theme.text_secondary)
        }
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "psm1" | "bat" | "cmd" => {
            (IconName::FileTerminal, theme.state_done)
        }
        "md" | "mdx" | "txt" | "rst" | "log" => (IconName::FileText, theme.text_secondary),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" => (
            IconName::FileImage,
            if theme.is_dark { 0xC678DD } else { 0x7C3AED },
        ),
        "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "rar" => {
            (IconName::FileArchive, theme.state_blocked)
        }
        "mp3" | "wav" | "ogg" | "flac" | "m4a" => (IconName::FileAudio, theme.state_working),
        "mp4" | "webm" | "mov" | "mkv" | "avi" => (IconName::FileVideoCamera, theme.state_working),
        "csv" | "tsv" | "xlsx" | "xls" => (IconName::FileSpreadsheet, theme.state_done),
        _ if name == "dockerfile" || name == "makefile" || name.starts_with(".git") => {
            (IconName::FileCog, theme.text_secondary)
        }
        _ => (IconName::File, theme.text_secondary),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_extensions_and_folder_states() {
        let t = ThemeTokens::dark();
        assert_eq!(
            entry_icon(Path::new("src"), true, false, t).0,
            IconName::Folder
        );
        assert_eq!(
            entry_icon(Path::new("src"), true, true, t).0,
            IconName::FolderOpen
        );
        assert_eq!(
            entry_icon(Path::new("main.rs"), false, false, t).0,
            IconName::FileCode
        );
        assert_eq!(
            entry_icon(Path::new("pkg.json"), false, false, t).0,
            IconName::FileJson
        );
        assert_eq!(
            entry_icon(Path::new("run.ps1"), false, false, t).0,
            IconName::FileTerminal
        );
        assert_eq!(
            entry_icon(Path::new("README.md"), false, false, t).0,
            IconName::FileText
        );
        assert_eq!(
            entry_icon(Path::new("logo.png"), false, false, t).0,
            IconName::FileImage
        );
    }
}
