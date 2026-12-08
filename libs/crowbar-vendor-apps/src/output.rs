use crowbar_ipc::root_helper::OutputStream;

pub(crate) enum Output<'a> {
    Stdio,
    Discard,
    Captured(&'a mut dyn FnMut(OutputStream, &str)),
}

impl Output<'_> {
    pub(crate) fn is_captured(&self) -> bool {
        !matches!(self, Self::Stdio)
    }

    pub(crate) fn chunk(&mut self, stream: OutputStream, text: &str) {
        match self {
            Self::Stdio => match stream {
                OutputStream::Stdout => print!("{text}"),
                OutputStream::Stderr => eprint!("{text}"),
            },
            Self::Discard => {}
            Self::Captured(sink) => sink(stream, text),
        }
    }

    pub(crate) fn out_line(&mut self, line: &str) {
        if self.is_captured() {
            self.chunk(OutputStream::Stdout, &format!("{line}\n"));
        } else {
            println!("{line}");
        }
    }

    pub(crate) fn err_line(&mut self, line: &str) {
        if self.is_captured() {
            self.chunk(OutputStream::Stderr, &format!("{line}\n"));
        } else {
            eprintln!("{line}");
        }
    }
}
