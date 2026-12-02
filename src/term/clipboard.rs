//! kitty's clipboard protocol, OSC 5522: its packets and answers.

use gpui::ClipboardItem;
#[cfg(test)]
use loomterm_runtime::term::clipboard::{BODY, Pass, long, read};
use loomterm_runtime::term::clipboard::{LIST, Packet, Place, Read, answer, answers};

/// One write's most bytes, the least kitty's spec allows.
#[cfg(not(test))]
pub(super) const LIMIT: usize = 64 * 1024 * 1024;
#[cfg(test)]
pub(super) const LIMIT: usize = 256;

/// What `item` holds of each type; `.` lists its types.
pub(crate) fn found(item: Option<&ClipboardItem>, mimes: &[String]) -> Vec<(String, Vec<u8>)> {
    // Each kind answers once, so repeats cost nothing.
    let mut answered = Vec::new();
    let mut each = |mime: &String| {
        let answers = if mime == LIST {
            Some(LIST)
        } else {
            reads(mime)
        };
        if answers.is_some_and(|it| answered.contains(&it)) {
            log::debug!("clipboard: {mime} read already in this read");
            return None;
        }
        if mime == LIST {
            answered.push(LIST);
            let types = item.map(types).unwrap_or_default();
            let list = if types.is_empty() {
                String::new()
            } else {
                types.join(" ") + "\n"
            };
            return Some((mime.clone(), list.into_bytes()));
        }
        let held = item.and_then(|item| data(item, mime));
        match held {
            Some(_) => answered.extend(answers),
            None => log::debug!("clipboard: no {mime} to read"),
        }
        held.map(|data| (mime.clone(), data))
    };
    mimes.iter().filter_map(&mut each).collect()
}

mod mime;
mod prompt;
mod serve;
mod session;
mod write;

pub(crate) use mime::holds;
use mime::{data, item, reads, types};
pub(crate) use prompt::read_prompt;
pub(crate) use serve::{busy, load, primary, store};
pub(crate) use session::{Asking, Session, Step};
pub(super) use write::{Fail, Write};

#[cfg(test)]
mod tests;
