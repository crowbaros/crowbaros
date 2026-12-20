//! What the modules outside the asks ask of them: whether one shows, whose
//! it is, whether it has the keyboard or the pointer, and what of it is
//! drawn.

use crate::{
    State,
    geometry::Rect,
    image::Image,
    model::ask::{CARD_SHADOW, rect_contains},
};

impl State {
    pub(crate) fn ask_or_cover_active(&self) -> bool {
        self.asks.covered() || self.asks.active().is_some()
    }

    /// Whether an ask can be answered now: the person's, open on the
    /// unlocked desktop, or a thread's, shown over the Agent's surface.
    pub(crate) fn ask_live(&self) -> bool {
        if self.locked() {
            return false;
        }
        match self.asks.active() {
            Some(active) if active.caller.is_thread() => !self.asks.covered() && active.output_number.is_some(),
            Some(_) => true,
            None => false,
        }
    }

    /// Whether the ask has the keyboard: the person's always, a thread's
    /// while the Agent's surface is where the keyboard is on the desktop.
    pub(crate) fn ask_takes_keyboard(&self) -> bool {
        if !self.ask_live() {
            return false;
        }
        match self.asks.active() {
            Some(active) if active.caller.is_thread() => {
                // Let exclusive keyboard layers like the launcher keep focus over a thread ask.
                if self.exclusive_layer_keyboard_focus().is_some() {
                    return false;
                }
                let agent = self.agent_surface();
                agent.is_some() && self.desktop_keyboard_focus().map(|focus| self.root_of(focus)) == agent
            }
            Some(_) => true,
            None => false,
        }
    }

    /// Whether the ask has the pointer: the person's always, a thread's
    /// while the pointer is over the Agent's surface, or a press began on it.
    pub(crate) fn ask_takes_pointer(&self) -> bool {
        if !self.ask_live() {
            return false;
        }
        match self.asks.active() {
            Some(active) if active.caller.is_thread() => {
                let region = Rect::new(
                    active.output_origin.0 + active.region_local.x,
                    active.output_origin.1 + active.region_local.y,
                    active.region_local.width,
                    active.region_local.height,
                );
                let (px, py) = (self.pointer_at().0.floor() as i32, self.pointer_at().1.floor() as i32);
                // Let an in-progress grab, drag, or button press keep the pointer until it ends.
                let busy = self.grab.is_some() || self.dragging() || self.any_button_held();
                active.pressed.is_some() || active.dragging_scrollbar || (rect_contains(region, px, py) && !busy)
            }
            Some(_) => true,
            None => false,
        }
    }

    /// Whether the ask that shows is a thread's.
    pub(crate) fn ask_is_threads(&self) -> bool {
        self.asks.active().is_some_and(|a| a.caller.is_thread())
    }

    /// What an ask draws on the display `output_number`, while one shows on
    /// the unlocked desktop: what it dims, and the card and its serial on the
    /// display it shows on. The person's own ask dims every display; a
    /// thread's dims the Agent's surface alone.
    pub(crate) fn ask_scene_elements(&self, output_number: u64) -> Option<(Rect, Option<(Rect, u64)>)> {
        if self.locked() || self.asks.covered() {
            return None;
        }
        let active = self.asks.active()?;
        let shown_on = active.output_number?;
        if shown_on == output_number {
            let card = active.card_rect_local;
            let shadow = CARD_SHADOW;
            let image = Rect::new(
                card.x - shadow,
                card.y - shadow,
                card.width + 2 * shadow,
                card.height + 2 * shadow,
            );
            return Some((active.region_local, Some((image, active.serial))));
        }
        if active.caller.is_thread() {
            return None;
        }
        let (width, height) = self
            .outputs()
            .iter()
            .find(|output| output.number == output_number)?
            .logical_size();
        Some((Rect::new(0, 0, width, height), None))
    }

    /// Returns the current rendered physical-pixel card image for CPU/GLES drawing.
    pub(crate) fn ask_rendered_image(&self) -> Option<(u64, &Image)> {
        let active = self.asks.active()?;
        let image = active.cached_image.as_ref()?;
        Some((active.serial, image))
    }
}
