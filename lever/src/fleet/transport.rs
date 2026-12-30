use super::{Failure, Result};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use crowbar_protocol::lever::{FleetPair, MachineId, SecretValue};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::net::{AddressFamily, SocketFlags, SocketType};
use serde::{Serialize, de::DeserializeOwned};
use snow::resolvers::{CryptoResolver, DefaultResolver};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;
use zeroize::Zeroizing;

const OFFER: &str = "Noise_XXpsk0_25519_ChaChaPoly_SHA256";
const PAIRED: &str = "Noise_KK_25519_ChaChaPoly_SHA256";
const PAIR_CONTEXT: &[u8] = b"CrowbarOS fleet pairing v1";
const IO_LIMIT: Duration = Duration::from_secs(10);
const MAX_HANDSHAKE: usize = 512;
pub(super) const MAX_BODY: usize = 48 * 1024;

pub(super) type Key = Zeroizing<[u8; 32]>;

pub(super) fn random() -> Result<Key> {
    let mut bytes = Key::default();
    getrandom::fill(&mut *bytes).map_err(|_| Failure::Verification)?;
    Ok(bytes)
}

pub(super) fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(super) fn decode(text: &str) -> Result<Key> {
    let mut bytes = Key::default();
    if text.len() != 43 || URL_SAFE_NO_PAD.decode_slice(text, &mut *bytes) != Ok(32) {
        return Err(Failure::Verification);
    }
    Ok(bytes)
}

pub(super) fn create_identity() -> Result<(MachineId, SecretValue)> {
    let keys = snow::Builder::new(OFFER.parse()?).generate_keypair()?;
    let private = Zeroizing::new(keys.private);
    Ok((MachineId(encode(&keys.public)), SecretValue::new(encode(&private))))
}

pub(super) fn public_key(private: &Key) -> Result<MachineId> {
    let mut dh = DefaultResolver
        .resolve_dh(&snow::params::DHChoice::Curve25519)
        .ok_or(Failure::Verification)?;
    dh.set(&**private);
    Ok(MachineId(encode(dh.pubkey())))
}

pub(super) fn now() -> Duration {
    rustix::time::clock_gettime(rustix::time::ClockId::Boottime)
        .try_into()
        .unwrap_or(Duration::MAX)
}

pub(super) fn remaining(until: Duration) -> Result<Duration> {
    until
        .checked_sub(now())
        .filter(|left| !left.is_zero())
        .ok_or(Failure::Expired)
}

fn wait(stop: &UnixStream, socket: &impl AsFd, events: PollFlags, until: Option<Duration>) -> Result<()> {
    let mut fds = [PollFd::new(stop, PollFlags::IN), PollFd::new(socket, events)];
    loop {
        let timeout = until
            .map(remaining)
            .transpose()?
            .map(|left| Timespec::try_from(left).map_err(|_| Failure::Unavailable))
            .transpose()?;
        match poll(&mut fds, timeout.as_ref()) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => return Err(Failure::Unavailable),
            Ok(0) => return Err(Failure::Expired),
            Ok(_) if !fds[0].revents().is_empty() => return Err(Failure::Cancelled),
            Ok(_) => return Ok(()),
        }
    }
}

pub(super) fn listen(address: SocketAddr) -> Result<TcpListener> {
    validate(address, true)?;
    let listener = TcpListener::bind(address)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn validate(address: SocketAddr, listening: bool) -> Result<()> {
    let ip = address.ip();
    if ip.is_unspecified() || ip.is_multicast() || !listening && address.port() == 0 {
        return Err(Failure::Address);
    }
    Ok(())
}

pub(super) fn accept(listener: &TcpListener, stop: &UnixStream, until: Option<Duration>) -> Result<TcpStream> {
    loop {
        wait(stop, listener, PollFlags::IN, until)?;
        match listener.accept() {
            Ok((stream, _)) => return Ok(stream),
            Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

pub(super) fn connect(address: SocketAddr, stop: &UnixStream) -> Result<TcpStream> {
    validate(address, false)?;
    let family = if address.is_ipv4() {
        AddressFamily::INET
    } else {
        AddressFamily::INET6
    };
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let socket = rustix::net::socket_with(family, SocketType::STREAM, flags, None).map_err(io::Error::from)?;
    match rustix::net::connect(&socket, &address) {
        Ok(()) | Err(rustix::io::Errno::INPROGRESS) => (),
        Err(_) => return Err(Failure::Unavailable),
    }
    let stream = TcpStream::from(socket);
    match wait(stop, &stream, PollFlags::OUT, Some(now().saturating_add(IO_LIMIT))) {
        Ok(()) if stream.take_error()?.is_none() => Ok(stream),
        Ok(()) | Err(Failure::Expired) => Err(Failure::Unavailable),
        Err(reason) => Err(reason),
    }
}

#[cfg(test)]
#[test]
fn a_cancelled_connection_does_not_wait_for_a_peer() {
    let listener = listen((std::net::Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let (cancel, stop) = UnixStream::pair().unwrap();
    drop(cancel);
    assert!(matches!(
        connect(listener.local_addr().unwrap(), &stop),
        Err(Failure::Cancelled)
    ));
}

struct Frames<'a> {
    stream: TcpStream,
    stop: &'a UnixStream,
    until: Duration,
    pairing: Option<Duration>,
}

impl Frames<'_> {
    fn ready(&self, interest: PollFlags) -> Result<()> {
        match wait(self.stop, &self.stream, interest, Some(self.until)) {
            Err(Failure::Expired) if self.pairing.is_none_or(|end| end > now()) => Err(Failure::Unavailable),
            result => result,
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let len = u16::try_from(bytes.len()).map_err(|_| Failure::Size)?;
        for mut part in [&len.to_be_bytes()[..], bytes] {
            while !part.is_empty() {
                self.ready(PollFlags::OUT)?;
                match self.stream.write(part) {
                    Ok(0) => return Err(Failure::Unavailable),
                    Ok(n) => part = &part[n..],
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => continue,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(())
    }

    fn exact(&mut self, mut bytes: &mut [u8]) -> Result<()> {
        while !bytes.is_empty() {
            self.ready(PollFlags::IN)?;
            match self.stream.read(bytes) {
                Ok(0) => return Err(Failure::Unavailable),
                Ok(n) => bytes = &mut bytes[n..],
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn read(&mut self, max: usize) -> Result<Vec<u8>> {
        let mut size = [0; 2];
        self.exact(&mut size)?;
        let len = usize::from(u16::from_be_bytes(size));
        if !(16..=max).contains(&len) {
            return Err(Failure::Verification);
        }
        let mut bytes = vec![0; len];
        self.exact(&mut bytes)?;
        Ok(bytes)
    }
}

pub(super) struct Channel<'a> {
    frames: Frames<'a>,
    state: snow::TransportState,
}

pub(super) enum Role {
    Initiator,
    Responder,
}

impl<'a> Channel<'a> {
    pub(super) fn pairing(
        stream: TcpStream,
        stop: &'a UnixStream,
        role: Role,
        private: &Key,
        code: &Key,
        expires: Duration,
    ) -> Result<(Self, MachineId, String)> {
        let builder = snow::Builder::new(OFFER.parse()?)
            .local_private_key(&**private)?
            .psk(0, code)?
            .prologue(PAIR_CONTEXT)?;
        Self::open(stream, stop, role, builder, Some(expires))
    }

    pub(super) fn paired(
        stream: TcpStream,
        stop: &'a UnixStream,
        role: Role,
        private: &Key,
        pair: &FleetPair,
    ) -> Result<Self> {
        let peer = decode(&pair.peer.id.0)?;
        let context = format!("CrowbarOS fleet v1 {}", pair.pairing);
        let builder = snow::Builder::new(PAIRED.parse()?)
            .local_private_key(&**private)?
            .remote_public_key(&*peer)?
            .prologue(context.as_bytes())?;
        let (channel, remote, _) = Self::open(stream, stop, role, builder, None)?;
        if remote != pair.peer.id {
            return Err(Failure::Verification);
        }
        Ok(channel)
    }

    fn open(
        stream: TcpStream,
        stop: &'a UnixStream,
        role: Role,
        builder: snow::Builder<'_>,
        pairing: Option<Duration>,
    ) -> Result<(Self, MachineId, String)> {
        stream.set_nonblocking(true)?;
        stream.set_nodelay(true)?;
        let until = now().saturating_add(IO_LIMIT).min(pairing.unwrap_or(Duration::MAX));
        let mut frames = Frames {
            stream,
            stop,
            until,
            pairing,
        };
        let mut state = match role {
            Role::Initiator => builder.build_initiator()?,
            Role::Responder => builder.build_responder()?,
        };
        let mut buffer = [0; MAX_HANDSHAKE];
        while !state.is_handshake_finished() {
            if state.is_my_turn() {
                let n = state.write_message(&[], &mut buffer)?;
                frames.write(&buffer[..n])?;
            } else if state.read_message(&frames.read(MAX_HANDSHAKE)?, &mut buffer)? != 0 {
                return Err(Failure::Verification);
            }
        }
        let remote = MachineId(encode(state.get_remote_static().ok_or(Failure::Verification)?));
        let binding = encode(state.get_handshake_hash());
        Ok((
            Self {
                frames,
                state: state.into_transport_mode()?,
            },
            remote,
            binding,
        ))
    }

    pub(super) fn transfer_step(&mut self, deadline: Duration) {
        self.frames.until = now().saturating_add(IO_LIMIT).min(deadline);
    }

    pub(super) fn await_confirmation(&mut self) {
        if let Some(expires) = self.frames.pairing {
            self.frames.until = expires;
        }
    }

    pub(super) fn send(&mut self, value: &impl Serialize) -> Result<()> {
        let body = Zeroizing::new(serde_json::to_vec(value).map_err(|_| Failure::Verification)?);
        self.send_bytes(&body)
    }

    pub(super) fn send_bytes(&mut self, body: &[u8]) -> Result<()> {
        if body.len() > MAX_BODY {
            return Err(Failure::Size);
        }
        let mut bytes = vec![0; body.len() + 16];
        let len = self.state.write_message(body, &mut bytes)?;
        self.frames.write(&bytes[..len])
    }

    pub(super) fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        let body = self.receive_bytes()?;
        serde_json::from_slice(&body).map_err(|_| Failure::Verification)
    }

    pub(super) fn receive_bytes(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        let encrypted = self.frames.read(MAX_BODY + 16)?;
        let mut body = Zeroizing::new(vec![0; encrypted.len()]);
        let len = self.state.read_message(&encrypted, &mut body)?;
        body.truncate(len);
        Ok(body)
    }
}
