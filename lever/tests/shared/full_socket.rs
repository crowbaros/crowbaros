use fulcrum_wire::client::{Connect, connect};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

pub(crate) fn bind(path: &Path) -> (UnixListener, UnixStream) {
    let listener = UnixListener::bind(path).unwrap();
    rustix::net::listen(&listener, 0).unwrap();
    let held = connect(path, Connect::NonBlocking).unwrap();
    assert_eq!(
        connect(path, Connect::NonBlocking).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    (listener, held)
}
