// SPDX-License-Identifier: MIT

use smol::{Timer, prelude::*};
use std::{
    io,
    pin::Pin,
    task::{Context, Poll, ready},
    time::Duration,
};

pub(super) struct Output<S> {
    stream: S,
    idle: Duration,
    stalled: Option<Timer>,
}

impl<S: Unpin> Output<S> {
    pub(super) fn new(stream: S, idle: Duration) -> Self {
        Self {
            stream,
            idle,
            stalled: None,
        }
    }

    fn write_step<T>(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        step: impl FnOnce(Pin<&mut S>, &mut Context<'_>) -> Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        let this = self.get_mut();
        match step(Pin::new(&mut this.stream), cx) {
            Poll::Ready(result) => {
                this.stalled = None;
                Poll::Ready(result)
            }
            Poll::Pending => {
                let timer = this.stalled.get_or_insert_with(|| Timer::after(this.idle));
                ready!(Pin::new(timer).poll(cx));
                Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
            }
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Output<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bytes: &mut [u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_read(cx, bytes)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Output<S> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        self.write_step(cx, |stream, cx| stream.poll_write(cx, bytes))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.write_step(cx, AsyncWrite::poll_flush)
    }

    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.write_step(cx, AsyncWrite::poll_close)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    struct SlowWriter {
        ready: Timer,
        bytes: Vec<u8>,
    }

    impl AsyncWrite for SlowWriter {
        fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
            ready!(Pin::new(&mut self.ready).poll(cx));
            self.ready.set_after(Duration::from_millis(10));
            self.bytes.push(bytes[0]);
            Poll::Ready(Ok(1))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn progress_keeps_a_long_write_alive_but_a_stall_ends_it() {
        let idle = Duration::from_millis(40);
        let start = Instant::now();
        let mut output = Output::new(
            SlowWriter {
                ready: Timer::after(Duration::from_millis(10)),
                bytes: vec![],
            },
            idle,
        );
        smol::block_on(output.write_all(b"abcdefgh")).unwrap();
        assert!(start.elapsed() > idle);
        assert_eq!(output.stream.bytes, b"abcdefgh");
        output.stream.ready = Timer::never();
        let error = smol::block_on(super::super::within(output.write_all(b"x")))
            .expect("stalled writer did not time out")
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }
}
