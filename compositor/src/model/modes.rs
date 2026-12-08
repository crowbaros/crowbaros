#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Floating,
    Maximized,
    Fullscreen,
    /// The left half of the output's usable area.
    Left,
    /// The right half.
    Right,
}
