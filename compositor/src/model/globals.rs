use std::borrow::Cow;

use fulcrum_wire::InterfaceInfo;

/// What a global is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlobalKind {
    /// A `wl_output`, for the output with this number.
    Output(u64),
    Compositor,
    Subcompositor,
    Shm,
    XdgWmBase,
    DecorationManager,
    KdeDecorationManager,
    LayerShell,
    Seat,
    DataDeviceManager,
    Viewporter,
    Dmabuf,
    FractionalScaleManager,
    Presentation,
    ExplicitSync,
    PrimarySelection,
    PointerGestures,
    IdleInhibitManager,
    CursorShapeManager,
    Exporter,
    Importer,
    Activation,
    AgentManager,
    AgentContext,
    AgentOps,
    AgentTreeBridge,
    AppTree,
    Windows,
    ForeignToplevelList,
    VirtualKeyboardManager,
    VirtualPointerManager,
    WlrToplevelManager,
    OutputCaptureSourceManager,
    ToplevelCaptureSourceManager,
    RecorderSourceManager,
    XdgOutputManager,
    ScreencopyManager,
    CopyCaptureManager,
    /// A global a test added, of an interface Fulcrum may not even know.
    #[cfg(any(test, feature = "test-support"))]
    Planted,
}

#[derive(Debug)]
pub(crate) struct Global {
    pub name: u32,
    pub interface: Cow<'static, str>,
    pub info: Option<&'static InterfaceInfo>,
    pub version: u32,
    pub kind: GlobalKind,
}

#[derive(Debug, Default)]
pub(crate) struct Globals {
    pub list: Vec<Global>,
    pub(crate) next_name: u32,
}

impl Globals {
    pub(crate) fn get(&self, name: u32) -> Option<&Global> {
        self.list.iter().find(|global| global.name == name)
    }
}
