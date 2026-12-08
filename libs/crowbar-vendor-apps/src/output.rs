use crowbar_ipc::root_helper::OutputStream;

pub(crate) enum Output<'a> {
    Discard,
    Captured(&'a mut dyn FnMut(OutputStream, &str)),
}

impl Output<'_> {
    pub(crate) fn chunk(&mut self, stream: OutputStream, text: &str) {
        match self {
            Self::Discard => {}
            Self::Captured(sink) => sink(stream, text),
        }
    }

    pub(crate) fn out_line(&mut self, line: &str) {
        self.chunk(OutputStream::Stdout, &format!("{line}\n"));
    }

    pub(crate) fn err_line(&mut self, line: &str) {
        self.chunk(OutputStream::Stderr, &format!("{line}\n"));
    }
}
