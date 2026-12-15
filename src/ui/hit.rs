//! Clickable regions recorded while drawing, and hit testing (pure).

use crate::layout::RectF;
use crate::panels::PanelId;

/// Something the user can do by clicking.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    SelectTab(PanelId),
    /// Put the fetched update in place.
    Update,
    Lofi(crate::lofi::panel::LofiAction),
    Notif(crate::notifications::panel::NotifAction),
    Cal(crate::calendar::panel::CalAction),
    Mail(crate::mail::panel::MailAction),
    Note(crate::notes::panel::NoteAction),
    Shelf(crate::shelf::panel::ShelfAction),
    Claude(crate::claude::panel::ClaudeAction),
    ListenTab(crate::listen::panel::ListenAction),
}

/// A clickable rectangle (DIPs, relative to the island content) and what it does.
#[derive(Clone, Debug, PartialEq)]
pub struct HitRegion {
    pub rect: RectF,
    pub action: Action,
    /// The region can start a drag (slider or shelf drag-out).
    pub drag: bool,
}

/// What a drag on a `drag` region reports at fraction `f` across it;
/// `done` on release.
pub fn drag_action(base: &Action, f: f32, done: bool) -> Action {
    match base {
        Action::Lofi(crate::lofi::panel::LofiAction::VolumeBar) => Action::Lofi(crate::lofi::panel::LofiAction::SetVolume(f, done)),
        other => other.clone(),
    }
}

/// What holding and moving a region does instead of its click: dragging
/// something out of the island.
pub fn drag_out(a: &Action) -> Option<Action> {
    use crate::shelf::panel::ShelfAction;
    match a {
        Action::Shelf(ShelfAction::Show(path)) => Some(Action::Shelf(ShelfAction::Drag(path.clone()))),
        Action::Shelf(ShelfAction::All) => Some(Action::Shelf(ShelfAction::DragAll)),
        _ => None,
    }
}

/// The region under a point; the last drawn (topmost) wins.
pub fn hit_test(regions: &[HitRegion], x: f32, y: f32) -> Option<&HitRegion> {
    regions.iter().rev().find(|r| r.rect.contains(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::RectF;
    use crate::panels::PanelId;

    fn region(x: f32, id: PanelId) -> HitRegion {
        HitRegion { rect: RectF { x, y: 0.0, w: 10.0, h: 10.0 }, action: Action::SelectTab(id), drag: false }
    }

    #[test]
    fn hit_test_last_drawn_wins_and_misses_return_none() {
        let regions = [region(0.0, PanelId::Lofi), region(5.0, PanelId::Notes)];
        assert_eq!(hit_test(&regions, 7.0, 5.0).unwrap().action, Action::SelectTab(PanelId::Notes));
        assert_eq!(hit_test(&regions, 2.0, 5.0).unwrap().action, Action::SelectTab(PanelId::Lofi));
        assert!(hit_test(&regions, 50.0, 5.0).is_none());
    }

    #[test]
    fn dragging_lofi_volume_bar_reports_volume() {
        let lofi_vol = Action::Lofi(crate::lofi::panel::LofiAction::VolumeBar);
        assert_eq!(drag_action(&lofi_vol, 0.5, false), Action::Lofi(crate::lofi::panel::LofiAction::SetVolume(0.5, false)));
        assert_eq!(drag_action(&lofi_vol, 0.8, true), Action::Lofi(crate::lofi::panel::LofiAction::SetVolume(0.8, true)));
    }
}
