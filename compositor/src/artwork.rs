#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Treatment {
    #[default]
    Outline,
    Solid,
    Duotone,
}

impl Treatment {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Outline => 0,
            Self::Solid => 1,
            Self::Duotone => 2,
        }
    }
}
