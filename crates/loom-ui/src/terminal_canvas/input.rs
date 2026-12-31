use super::{Command, TerminalInput, WorkspaceView};
use gpui::{
    Bounds, ClipboardItem, Context, EntityInputHandler, KeyDownEvent, Keystroke, Pixels, Point,
    UTF16Selection, Window,
};
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

fn logical(stroke: &Keystroke) -> Option<TerminalInput> {
    let m = stroke.modifiers;
    let modifiers = u8::from(m.shift)
        | (u8::from(m.alt) << 1)
        | (u8::from(m.control) << 2)
        | (u8::from(m.platform) << 3);
    let resolved = stroke.key_char.as_deref().filter(|text| {
        !m.control
            && !m.alt
            && !m.platform
            && !text.is_empty()
            && !text.chars().any(char::is_control)
    });
    if resolved.is_some_and(|text| text.chars().count() != 1) {
        // Multi-scalar character input is committed by the native handler.
        return None;
    }
    let key = resolved.unwrap_or(&stroke.key);
    if key.is_empty()
        || matches!(
            key,
            "shift" | "control" | "alt" | "platform" | "capslock" | "fn"
        )
    {
        return None;
    }
    Some(TerminalInput::Key {
        key: key.into(),
        modifiers,
    })
}

impl WorkspaceView {
    fn send_terminal(&self, input: TerminalInput) {
        if self.blocked() || self.popup_open() {
            return;
        }
        if let Some(frame) = self.active_frame().filter(|f| f.control) {
            // The provider owns the independent scroll anchor. Typing follows
            // new output, but never invalidate a paste revision before use.
            if (frame.grid.offset > 0 || frame.grid.anchor_lost)
                && matches!(input, TerminalInput::Key { .. })
            {
                self.send.send(Command::Input(
                    frame.target.clone(),
                    TerminalInput::Scroll(0),
                ));
            }
            self.send.send(Command::Input(frame.target.clone(), input));
        }
    }

    pub(crate) fn handle_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.blocked()
            || self.popup_open()
            || !self.focus.is_focused(window)
            || event.prefer_character_input
        {
            return;
        }
        let k = &event.keystroke;
        let m = k.modifiers;
        let paste = (k.key.eq_ignore_ascii_case("v") && (m.platform || m.control) && !m.alt)
            || (k.key == "insert" && m.shift);
        if paste {
            if let Some(item) = cx.read_from_clipboard() {
                self.paste(item, window, cx);
            }
            cx.stop_propagation();
        } else if self.ime.marked.is_empty()
            && let Some(key) = logical(k)
        {
            self.last_keystroke = std::time::Instant::now();
            self.send_terminal(key);
            cx.stop_propagation();
        }
    }
}

fn prefix(s: &str, utf16: usize) -> &str {
    let mut count = 0;
    for (at, ch) in s.char_indices() {
        count += ch.len_utf16();
        if count > utf16 {
            return &s[..at];
        }
    }
    s
}

impl EntityInputHandler for WorkspaceView {
    fn accepts_text_input(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        !self.blocked()
            && !self.popup_open()
            && !self.find_input_focused(window, cx)
            && self.focus.is_focused(window)
            && self
                .active_frame()
                .is_some_and(|f| f.control && self.ime.target.as_ref() == Some(&f.target))
    }
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let value = &self.ime.marked;
        let start = prefix(value, range.start);
        let end = prefix(value, range.end);
        *adjusted = Some(start.encode_utf16().count()..end.encode_utf16().count());
        end.get(start.len()..).map(str::to_owned)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.ime.selected.clone(),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.ime.marked.is_empty()).then(|| 0..self.ime.marked.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.ime.marked.clear();
        self.ime.selected = 0..0;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unmark_text(window, cx);
        if !self.accepts_text_input(window, cx) {
            return;
        }
        self.last_keystroke = std::time::Instant::now();
        for ch in text.chars() {
            let key = match ch {
                '\r' | '\n' => "enter".into(),
                '\t' => "tab".into(),
                ch if ch.is_control() => continue,
                _ => ch.to_string(),
            };
            self.send_terminal(TerminalInput::Key { key, modifiers: 0 });
        }
    }
    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if self.accepts_text_input(window, cx)
            && let Some(frame) = self.active_frame()
            && let Some(text) = item.text().filter(|s| !s.is_empty())
        {
            self.last_keystroke = std::time::Instant::now();
            self.pasting_target = Some((
                frame.target.clone(),
                std::time::Instant::now() + std::time::Duration::from_millis(650),
            ));
            self.send_terminal(TerminalInput::Paste {
                revision: frame.grid.revision,
                text,
            });
            cx.notify();
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_text_input(window, cx) {
            return;
        }
        self.ime.marked = text.to_owned();
        let end = text.encode_utf16().count();
        self.ime.selected = selected
            .filter(|r| r.start <= r.end && r.end <= end)
            .unwrap_or(end..end);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let mut bounds = self.ime.caret?;
        let columns = prefix(&self.ime.marked, range.start).width();
        bounds.origin.x = (bounds.origin.x + bounds.size.width * columns as f32)
            .min(element.right() - bounds.size.width)
            .max(element.left());
        Some(bounds)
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translated_character_beats_physical_key_and_preedit_uses_utf16() {
        let mut k = Keystroke {
            key: "1".into(),
            key_char: Some("!".into()),
            ..Default::default()
        };
        k.modifiers.shift = true;
        assert_eq!(
            logical(&k),
            Some(TerminalInput::Key {
                key: "!".into(),
                modifiers: 1
            })
        );
        k.key_char = Some("中文".into());
        assert_eq!(logical(&k), None);
        assert_eq!(prefix("中😀文", 2), "中");
        assert_eq!(prefix("中😀文", 3), "中😀");
    }
}
