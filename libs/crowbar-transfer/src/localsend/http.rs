// SPDX-License-Identifier: MIT

use super::{IO_TIMEOUT, MAX_METADATA, invalid};
use std::io::{self, BufRead, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const MAX_HEADER: usize = 16 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) struct Incoming {
    pub socket: TcpStream,
    deadline: Option<Instant>,
}

impl Incoming {
    pub(super) fn new(socket: TcpStream) -> Self {
        Self {
            socket,
            deadline: Some(Instant::now() + REQUEST_TIMEOUT),
        }
    }

    pub(super) fn begin_upload(&mut self) -> io::Result<()> {
        self.deadline = None;
        self.socket.set_read_timeout(Some(IO_TIMEOUT))
    }
}

impl Read for Incoming {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if let Some(deadline) = self.deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.socket.set_read_timeout(Some(remaining))?;
        }
        self.socket.read(buffer)
    }
}

impl Write for Incoming {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.socket.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

pub(super) struct Request {
    pub method: String,
    pub target: String,
    pub body: Body,
    expect_continue: bool,
}

impl Request {
    pub(super) fn begin_body(&self, output: &mut impl Write) -> io::Result<()> {
        if self.expect_continue {
            output.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
            output.flush()?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Body {
    Length(u64),
    Chunked,
    Unspecified,
}

impl Body {
    fn parse(headers: &[httparse::Header<'_>]) -> io::Result<Self> {
        let mut framing = Self::Unspecified;
        for header in headers {
            let field = if header.name.eq_ignore_ascii_case("Content-Length") {
                let value = std::str::from_utf8(header.value).map_err(invalid)?;
                if !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(invalid("Invalid content length"));
                }
                Self::Length(value.parse().map_err(invalid)?)
            } else if header.name.eq_ignore_ascii_case("Transfer-Encoding") {
                if !header.value.eq_ignore_ascii_case(b"chunked") {
                    return Err(invalid("Unsupported transfer encoding"));
                }
                Self::Chunked
            } else {
                continue;
            };
            if !matches!(framing, Self::Unspecified) {
                return Err(invalid("Ambiguous HTTP message length"));
            }
            framing = field;
        }
        Ok(framing)
    }

    pub(super) fn reader<'a>(&self, input: &'a mut impl BufRead) -> io::Result<Box<dyn Read + 'a>> {
        match self {
            Self::Length(length) => Ok(Box::new(input.take(*length))),
            Self::Chunked => Ok(Box::new(Chunks {
                input,
                remaining: 0,
                done: false,
            })),
            Self::Unspecified => Err(invalid("Missing content length")),
        }
    }

    pub(super) fn collect(self, input: &mut impl BufRead) -> io::Result<Vec<u8>> {
        if matches!(self, Self::Length(size) if size > MAX_METADATA as u64) {
            return Err(invalid("LocalSend metadata too large"));
        }
        let mut bytes = Vec::new();
        self.reader(input)?
            .take(MAX_METADATA as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_METADATA || matches!(self, Self::Length(size) if size != bytes.len() as u64) {
            return Err(invalid("Invalid LocalSend metadata length"));
        }
        Ok(bytes)
    }
}

fn line(input: &mut impl BufRead, bytes: &mut Vec<u8>, limit: usize) -> io::Result<usize> {
    let read = input
        .take(limit.saturating_sub(bytes.len()) as u64)
        .read_until(b'\n', bytes)?;
    if read < 2 || !bytes.ends_with(b"\r\n") {
        return Err(invalid("Incomplete or oversized HTTP line"));
    }
    Ok(read)
}

fn head(input: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while line(input, &mut bytes, MAX_HEADER)? != 2 {}
    Ok(bytes)
}

struct Chunks<'a, R> {
    input: &'a mut R,
    remaining: u64,
    done: bool,
}

impl<R: BufRead> Read for Chunks<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            let mut bytes = Vec::new();
            line(self.input, &mut bytes, 1024)?;
            self.remaining = httparse::parse_chunk_size(&bytes)
                .map_err(|_| invalid("Invalid chunk size"))?
                .into_complete()?
                .1;
            if self.remaining == 0 {
                head(self.input)?;
                self.done = true;
                return Ok(0);
            }
        }
        let n = self.input.take(self.remaining).read(buf)?;
        if n == 0 {
            return Err(invalid("Incomplete chunk"));
        }
        self.remaining -= n as u64;
        if self.remaining == 0 {
            let mut ending = [0; 2];
            self.input.read_exact(&mut ending)?;
            if ending != *b"\r\n" {
                return Err(invalid("Invalid chunk delimiter"));
            }
        }
        Ok(n)
    }
}

trait Complete<T> {
    fn into_complete(self) -> io::Result<T>;
}

impl<T> Complete<T> for httparse::Status<T> {
    fn into_complete(self) -> io::Result<T> {
        match self {
            Self::Complete(value) => Ok(value),
            Self::Partial => Err(invalid("Incomplete HTTP message")),
        }
    }
}

pub(super) fn request(input: &mut impl BufRead) -> io::Result<Request> {
    let bytes = head(input)?;
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    request.parse(&bytes).map_err(invalid)?.into_complete()?;
    Ok(Request {
        method: request.method.ok_or_else(|| invalid("Missing method"))?.into(),
        target: request.path.ok_or_else(|| invalid("Missing target"))?.into(),
        body: Body::parse(request.headers)?,
        expect_continue: request.headers.iter().any(|header| {
            header.name.eq_ignore_ascii_case("Expect") && header.value.eq_ignore_ascii_case(b"100-continue")
        }),
    })
}

pub(super) fn response(input: &mut impl BufRead, want_body: bool) -> io::Result<(u16, Vec<u8>)> {
    for _ in 0..3 {
        let bytes = head(input)?;
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut reply = httparse::Response::new(&mut headers);
        reply.parse(&bytes).map_err(invalid)?.into_complete()?;
        let status = reply.code.ok_or_else(|| invalid("Missing HTTP status"))?;
        if status == 100 {
            continue;
        }
        let data = if want_body && status == 200 {
            Body::parse(reply.headers)?.collect(input)?
        } else {
            Vec::new()
        };
        return Ok((status, data));
    }
    Err(invalid("Too many interim responses"))
}

pub(super) fn reply(output: &mut impl Write, status: u16, body: &[u8]) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Bad Request",
    };
    write!(output, "HTTP/1.1 {status} {reason}\r\nConnection: close\r\n")?;
    if status != 204 {
        write!(
            output,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        )?;
    }
    output.write_all(b"\r\n")?;
    output.write_all(body)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handshake_and_request_share_a_deadline_but_an_approved_upload_can_keep_streaming() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut incoming = Incoming::new(listener.accept().unwrap().0);
        let initial = incoming.deadline;
        client.write_all(b"ab").unwrap();
        let mut byte = [0];
        incoming.read_exact(&mut byte).unwrap();
        assert_eq!(byte, *b"a");
        assert_eq!(incoming.deadline, initial);
        incoming.deadline = Some(Instant::now());
        assert_eq!(
            incoming.read_exact(&mut byte).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        incoming.begin_upload().unwrap();
        incoming.read_exact(&mut byte).unwrap();
        assert_eq!(byte, *b"b");
    }

    #[test]
    fn all_two_chunk_boundaries_and_reader_sizes_preserve_binary_data() {
        let bytes: Vec<_> = (0_u8..=255).collect();
        for split in 1..bytes.len() {
            let mut encoded = Vec::new();
            for slice in [&bytes[..split], &bytes[split..]] {
                write!(encoded, "{:X}\r\n", slice.len()).unwrap();
                encoded.extend_from_slice(slice);
                encoded.extend_from_slice(b"\r\n");
            }
            encoded.extend_from_slice(b"0\r\n\r\n");
            for size in [1, 2, 7, 31, 256, 1024] {
                let mut stream = io::BufReader::with_capacity(size, encoded.as_slice());
                assert_eq!(Body::Chunked.collect(&mut stream).unwrap(), bytes);
            }
        }
    }

    #[test]
    fn header_and_metadata_limits_cover_partial_and_chunked_bodies() {
        for invalid in [
            "Content-Length: 2\r\nContent-Length: 2",
            "content-length: 2\r\nTRANSFER-ENCODING: chunked",
            "Content-Length: -1",
            "Transfer-Encoding: gzip",
        ] {
            assert!(request(&mut format!("POST / HTTP/1.1\r\n{invalid}\r\n\r\n").as_bytes()).is_err());
        }
        assert!(request(&mut vec![b'A'; MAX_HEADER + 1].as_slice()).is_err());
        assert!(Body::Length(12).collect(&mut &b"short"[..]).is_err());
        assert!(Body::Length(MAX_METADATA as u64 + 1).collect(&mut io::empty()).is_err());
        let mut input = &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1\r\nc\r\n0\r\n\r\n"[..];
        assert_eq!(response(&mut input, true).unwrap(), (200, b"abc".to_vec()));
        assert!(Body::Chunked.collect(&mut &b"1\r\na\r\n"[..]).is_err());
    }
}
