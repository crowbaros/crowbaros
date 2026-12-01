// SPDX-License-Identifier: MIT
//! How wide the Agent's surface is.

/// How wide the Agent's surface is on a display: about a third of it.
pub fn agent_surface_width(display_width: f32) -> f32 {
    (display_width / 3.).round()
}

#[cfg(test)]
mod tests {
    use super::agent_surface_width;

    #[test]
    fn the_agents_surface_is_a_third_of_its_display() {
        assert_eq!(agent_surface_width(1280.), 427.);
        assert_eq!(agent_surface_width(2560.), 853.);
        assert_eq!(agent_surface_width(1024.), 341.);
    }
}
