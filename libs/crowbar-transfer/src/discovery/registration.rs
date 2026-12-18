// SPDX-License-Identifier: MIT

use super::{Announcement, DiscoveryError, MAX_ANNOUNCEMENT, REGISTER};
use crate::Identity;
use crowbar_protocol::transfer::Peer;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, LazyBuffers, NextTimeout, TcpConnector, Transport, TransportAdapter,
};

#[derive(Debug)]
struct Pin {
    config: Arc<ClientConfig>,
    ip: IpAddr,
}

impl<T: Transport> Connector<T> for Pin {
    type Out = PinnedStream;

    fn connect(&self, details: &ConnectionDetails<'_>, chained: Option<T>) -> Result<Option<Self::Out>, ureq::Error> {
        if !details.needs_tls() {
            return Err(ureq::Error::Tls("LocalSend requires HTTPS"));
        }
        let socket = chained.ok_or(ureq::Error::ConnectionFailed)?;
        let mut socket = TransportAdapter::new(socket.boxed(), Arc::clone(&details.current_time));
        socket.set_timeout(details.timeout);
        let mut connection = ClientConnection::new(Arc::clone(&self.config), self.ip.into())?;
        connection.complete_io(&mut socket)?;
        Ok(Some(PinnedStream {
            stream: StreamOwned::new(connection, socket),
            buffers: LazyBuffers::new(details.config.input_buffer_size(), details.config.output_buffer_size()),
        }))
    }
}

struct PinnedStream {
    stream: StreamOwned<ClientConnection, TransportAdapter>,
    buffers: LazyBuffers,
}

impl std::fmt::Debug for PinnedStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalSend TLS connection")
    }
}

impl Transport for PinnedStream {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.stream.sock.set_timeout(timeout);
        self.stream.write_all(&self.buffers.output()[..amount])?;
        self.stream.flush()?;
        Ok(())
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.stream.sock.set_timeout(timeout);
        let received = self.stream.read(self.buffers.input_append_buf())?;
        self.buffers.input_appended(received);
        Ok(received != 0)
    }

    fn is_open(&mut self) -> bool {
        self.stream.sock.get_mut().is_open()
    }

    fn is_tls(&self) -> bool {
        true
    }
}

fn failed(error: impl std::fmt::Display) -> DiscoveryError {
    DiscoveryError::Registration(error.to_string())
}

pub fn register(identity: &Identity, peer: &Peer, local: &Announcement) -> Result<Announcement, DiscoveryError> {
    local.validate()?;
    if peer.protocol != "https" || peer.port == 0 {
        return Err(DiscoveryError::Invalid);
    }
    let ip = peer.address.parse::<IpAddr>().map_err(failed)?;
    if ip.is_unspecified() || ip.is_multicast() {
        return Err(DiscoveryError::Invalid);
    }
    let address = SocketAddr::new(ip, peer.port);
    let config = Arc::new(identity.pinned_client_config(&peer.fingerprint).map_err(failed)?);
    let connector = ().chain(TcpConnector::default()).chain(Pin { config, ip });
    let settings = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .max_response_header_size(MAX_ANNOUNCEMENT)
        .timeout_global(Some(Duration::from_secs(5)))
        .build();
    let agent = ureq::Agent::with_parts(settings, connector, DefaultResolver::default());
    let mut request = local.clone();
    request.announce = false;
    let mut response = agent
        .post(format!("https://{address}{REGISTER}"))
        .header("Content-Type", "application/json")
        .send(serde_json::to_vec(&request)?)
        .map_err(failed)?;
    if response.status() != 200 {
        return Err(failed(response.status()));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_ANNOUNCEMENT as u64)
        .read_to_vec()
        .map_err(failed)?;
    let mut value: serde_json::Value = serde_json::from_slice(&bytes)?;
    let fields = value.as_object_mut().ok_or(DiscoveryError::Invalid)?;
    fields.entry("port").or_insert_with(|| peer.port.into());
    fields.entry("protocol").or_insert_with(|| peer.protocol.clone().into());
    fields
        .entry("fingerprint")
        .or_insert_with(|| peer.fingerprint.clone().into());
    let mut remote: Announcement = serde_json::from_value(value)?;
    if !remote.fingerprint.eq_ignore_ascii_case(&peer.fingerprint) {
        return Err(DiscoveryError::Invalid);
    }
    remote.fingerprint.make_ascii_uppercase();
    remote.announce = false;
    remote.validate()?;
    Ok(remote)
}
