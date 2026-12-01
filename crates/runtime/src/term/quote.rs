use std::path::PathBuf;

use anyhow::Context as _;

/// What a POSIX shell reads specially in a path: Ghostty's list, and zsh's `extendedglob` marks.
const SPECIAL: &str = "\\ ()[]{}<>\"'`!#$&;|*?^~";

/// PowerShell's single quotes, each one doubled inside a quoted string.
const SINGLE: [char; 5] = ['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'];

/// How a session's shell reads a path typed into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quote {
    /// sh, bash, zsh, fish: a backslash before each special character.
    Posix,
    /// Single quotes, which expand nothing.
    PowerShell,
    /// Double quotes, past which cmd still expands `%` and, under `/v:on`, `!`.
    Cmd,
}

/// The text `paths` type, each followed by a space, as `quote` keeps each one literal.
pub fn typed(paths: &[PathBuf], quote: Quote) -> anyhow::Result<String> {
    paths
        .iter()
        .map(|path| {
            let text = (path.to_str())
                .with_context(|| format!("{} is no UTF-8 a session can type", path.display()))?;
            anyhow::ensure!(
                !text.chars().any(char::is_control),
                "{text:?} holds a control character, which would act as typed"
            );
            let mut out = String::with_capacity(text.len() + 3);
            match quote {
                Quote::Posix => text.chars().for_each(|ch| {
                    if SPECIAL.contains(ch) {
                        out.push('\\');
                    }
                    out.push(ch);
                }),
                Quote::PowerShell => {
                    out.push('\'');
                    text.chars().for_each(|ch| {
                        if SINGLE.contains(&ch) {
                            out.push(ch);
                        }
                        out.push(ch);
                    });
                    out.push('\'');
                }
                Quote::Cmd => {
                    anyhow::ensure!(
                        !text.contains(['%', '!', '"']),
                        "{text:?} holds %, ! or \", which cmd reads inside quotes"
                    );
                    // A program reads a backslash before the closing quote as a quote.
                    let trailing = text.len() - text.trim_end_matches('\\').len();
                    out = format!("\"{text}{}\"", "\\".repeat(trailing));
                }
            }
            out.push(' ');
            Ok(out)
        })
        .collect()
}

#[cfg(test)]
#[path = "quote-tests.rs"]
mod tests;
