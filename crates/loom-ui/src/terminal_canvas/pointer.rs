use super::*;
use loom_api::{ModeSnapshot, MouseButton as Button, MouseGesture, MouseInput};

pub(super) fn reports(m: ModeSnapshot, control: bool, shift: bool, wheel: bool) -> bool {
    control && !shift && (m.mouse_tracking != 0 || (wheel && m.alt_screen && m.alternate_scroll))
}

pub(super) fn button(b: MouseButton) -> Option<Button> {
    match b {
        MouseButton::Left => Some(Button::Left),
        MouseButton::Middle => Some(Button::Middle),
        MouseButton::Right => Some(Button::Right),
        _ => None,
    }
}

pub(super) fn motion(
    tracking: u8,
    pressed: &[Button],
    held: Option<MouseButton>,
) -> Option<MouseGesture> {
    let b = held.and_then(button).filter(|b| pressed.contains(b));
    (tracking == 4 || tracking == 3 && b.is_some()).then_some(MouseGesture::Motion(b))
}

impl WorkspaceView {
    pub(super) fn report_mouse(
        &self,
        f: &Frame,
        pos: CellPos,
        m: gpui::Modifiers,
        gesture: MouseGesture,
    ) {
        let modifiers = u8::from(m.alt) * 2 + u8::from(m.control) * 4 + u8::from(m.platform) * 8;
        self.send.send(Command::Input(
            f.target.clone(),
            TerminalInput::Mouse(MouseInput {
                revision: f.grid.revision,
                column: pos.col.min(f.grid.columns.saturating_sub(1)) as u16,
                row: pos.row as u16,
                modifiers,
                gesture,
            }),
        ));
    }

    pub(super) fn release_mouse(
        &mut self,
        f: &Frame,
        cell: Size<Pixels>,
        event: &gpui::MouseUpEvent,
    ) {
        let Some(b) = button(event.button) else {
            return;
        };
        let Some(pane) = self.ime.panes.get_mut(&f.target) else {
            return;
        };
        let Some(i) = pane.pressed.iter().position(|p| *p == b) else {
            return;
        };
        pane.pressed.swap_remove(i);
        pane.last_motion = None;
        if !self.blocked()
            && reports(f.grid.modes, f.control, event.modifiers.shift, false)
            && let Some(bounds) = self.ime.last_grid_bounds.get(&f.target)
        {
            let pos = hit_cell(event.position, *bounds, cell, f.grid.columns, f.grid.lines);
            self.report_mouse(f, pos, event.modifiers, MouseGesture::Release(b));
        }
    }
}

#[test]
fn tracking_control_and_shift_choose_only_one_route() {
    let mut m = ModeSnapshot::default();
    assert!(!reports(m, true, false, true));
    m.alt_screen = true;
    m.alternate_scroll = true;
    assert!(reports(m, true, false, true));
    assert!(!reports(m, true, false, false));
    assert!(!reports(m, true, true, true));
    m.mouse_tracking = 3;
    for wheel in [false, true] {
        assert!(reports(m, true, false, wheel));
        assert!(!reports(m, true, true, wheel));
        assert!(!reports(m, false, false, wheel));
    }
    assert!(motion(3, &[], Some(MouseButton::Left)).is_none());
    assert_eq!(
        motion(3, &[Button::Left], Some(MouseButton::Left)),
        Some(MouseGesture::Motion(Some(Button::Left)))
    );
    assert_eq!(motion(4, &[], None), Some(MouseGesture::Motion(None)));
}
