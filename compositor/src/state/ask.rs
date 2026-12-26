//! What the modules outside the asks ask of them: whether one shows, whose
//! it is, whether it has the keyboard or the pointer, and what of it is
//! drawn.

use crate::{
    State,
    geometry::Rect,
    image::Image,
    model::{ask::CARD_SHADOW, identity_check::IdentityCheck},
};

fn with_shadow(card: Rect) -> Rect {
    Rect::new(
        card.x - CARD_SHADOW,
        card.y - CARD_SHADOW,
        card.width + 2 * CARD_SHADOW,
        card.height + 2 * CARD_SHADOW,
    )
}

impl State {
    pub(crate) fn ask_or_cover_active(&self) -> bool {
        self.asks.covered() || self.asks.active().is_some() || self.asks.identity_check().is_some()
    }

    pub(crate) fn identity_check(&self) -> Option<&IdentityCheck> {
        self.asks.identity_check()
    }

    pub(crate) fn identity_check_mut(&mut self) -> Option<&mut IdentityCheck> {
        self.asks.identity_check_mut()
    }

    pub(crate) fn set_identity_check(&mut self, check: IdentityCheck) {
        self.asks.set_identity_check(check);
    }

    pub(crate) fn take_identity_check(&mut self) -> Option<IdentityCheck> {
        self.asks.take_identity_check()
    }

    pub(crate) fn identity_check_shows(&self) -> bool {
        !self.locked() && self.asks.active().is_none() && self.asks.identity_check().is_some()
    }

    pub(crate) fn identity_check_is_seen(&self) -> bool {
        self.identity_check_shows()
            && !self.asks.covered()
            && self
                .asks
                .identity_check()
                .and_then(IdentityCheck::place)
                .is_some_and(|place| self.outputs().iter().any(|output| output.number == place.number))
    }

    /// Whether an ask can be answered now: the person's, open on the
    /// unlocked desktop, or a thread's, shown over the Agent's surface. An
    /// identity check counts while no ask is in front of it.
    pub(crate) fn ask_live(&self) -> bool {
        if self.locked() {
            return false;
        }
        match self.asks.active() {
            Some(active) if active.caller.is_thread() => !self.asks.covered() && active.output_number.is_some(),
            Some(_) => true,
            None => self.identity_check_shows(),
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
            _ => true,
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
                active.pressed.is_some() || active.dragging_scrollbar || (region.contains(px, py) && !busy)
            }
            _ => true,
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
        let Some(active) = self.asks.active() else {
            return self.identity_check_elements(output_number);
        };
        let shown_on = active.output_number?;
        if shown_on == output_number {
            let image = with_shadow(active.card_rect_local);
            return Some((active.region_local, Some((image, active.serial))));
        }
        if active.caller.is_thread() {
            return None;
        }
        Some((self.whole_output(output_number)?, None))
    }

    fn whole_output(&self, output_number: u64) -> Option<Rect> {
        let output = self.outputs().iter().find(|output| output.number == output_number)?;
        let (width, height) = output.logical_size();
        Some(Rect::new(0, 0, width, height))
    }

    fn identity_check_elements(&self, output_number: u64) -> Option<(Rect, Option<(Rect, u64)>)> {
        let check = self.asks.identity_check()?;
        let card = check.card()?;
        let image = check
            .place()
            .is_some_and(|place| place.number == output_number)
            .then(|| (with_shadow(card.rect_local), card.serial));
        Some((self.whole_output(output_number)?, image))
    }

    /// Returns the current rendered physical-pixel card image for CPU/GLES drawing.
    pub(crate) fn ask_rendered_image(&self) -> Option<(u64, &Image)> {
        let Some(active) = self.asks.active() else {
            let card = self.asks.identity_check()?.card()?;
            return Some((card.serial, &card.image));
        };
        let image = active.cached_image.as_ref()?;
        Some((active.serial, image))
    }
}
