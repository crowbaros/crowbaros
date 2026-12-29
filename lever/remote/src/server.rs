// SPDX-License-Identifier: MIT

mod lever;
mod output;
mod request;
mod socket;

use crate::{Auth, Error, Outcome, bridge::Bridge, stream::Feed, uploads::Uploads};
use smol::{LocalExecutor, Timer, future, lock::Semaphore, net::TcpStream, prelude::*};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, TcpListener},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_CLIENTS: usize = 32;
const MAX_STREAMS: usize = 16;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const EXPIRY_INTERVAL: Duration = Duration::from_secs(1);

pub(crate) fn bind(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port))
}

pub(crate) struct Authority {
    pub(crate) state: Arc<Mutex<Auth>>,
    uploads: Arc<Uploads>,
    checks: Option<mpsc::SyncSender<Check>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Authority {
    pub(crate) fn start(auth: Auth) -> io::Result<Arc<Self>> {
        let uploads = Arc::clone(&auth.uploads);
        let state = Arc::new(Mutex::new(auth));
        let shared = state.clone();
        let (checks, work) = mpsc::sync_channel(MAX_CLIENTS);
        let worker = thread::Builder::new()
            .name("remote-auth".into())
            .spawn(move || authorize(shared, work))?;
        Ok(Arc::new(Self {
            state,
            uploads,
            checks: Some(checks),
            worker: Some(worker),
        }))
    }
}

impl Drop for Authority {
    fn drop(&mut self) {
        self.checks.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) struct Server {
    stop: async_channel::Sender<()>,
    worker: Option<thread::JoinHandle<io::Result<()>>>,
}

impl Server {
    pub(crate) fn running(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| !worker.is_finished())
    }

    fn join(&mut self) -> io::Result<()> {
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("Remote service stopped"))??;
        }
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.close();
        let _ = self.join();
    }
}

pub(crate) fn serve(listener: TcpListener, auth: Arc<Authority>, bridge: Bridge, feed: Feed) -> io::Result<Server> {
    if listener.local_addr()?.ip() != Ipv4Addr::LOCALHOST {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a loopback listener",
        ));
    }
    let listener = smol::net::TcpListener::try_from(listener)?;
    let (stop, shutdown) = async_channel::bounded(1);
    let worker = thread::Builder::new().name("remote".into()).spawn(move || {
        let host = Host {
            auth,
            bridge,
            feed,
            streams: Semaphore::new(MAX_STREAMS),
        };
        let slots = Semaphore::new(MAX_CLIENTS);
        let clients = LocalExecutor::new();
        let accept = async {
            loop {
                let slot = slots.acquire().await;
                let (stream, peer) = listener.accept().await?;
                let host = &host;
                clients
                    .spawn(async move {
                        let _slot = slot;
                        host.client(stream, peer.ip()).await;
                    })
                    .detach();
                future::yield_now().await;
            }
        };
        let stopped = async {
            let _ = shutdown.recv().await;
            Ok(())
        };
        smol::block_on(clients.run(future::or(stopped, accept)))
    })?;
    Ok(Server {
        stop,
        worker: Some(worker),
    })
}

type Check = Box<dyn FnOnce(&mut Auth, u64) + Send>;

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn authorize(auth: Arc<Mutex<Auth>>, work: mpsc::Receiver<Check>) {
    let mut next = Instant::now();
    loop {
        if Instant::now() >= next {
            let Ok(mut owner) = auth.lock() else { return };
            if owner.expire(now()).is_err() {
                eprintln!("Could not save remote session expiry");
            }
            owner.expire_uploads();
            next = Instant::now() + EXPIRY_INTERVAL;
        }
        match work.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(check) => {
                let Ok(mut owner) = auth.lock() else { return };
                check(&mut owner, now());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

struct Host {
    auth: Arc<Authority>,
    bridge: Bridge,
    feed: Feed,
    streams: Semaphore,
}

impl Host {
    async fn check<T: Send + 'static>(
        &self,
        run: impl FnOnce(&mut Auth, u64) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let (reply, result) = async_channel::bounded(1);
        self.auth
            .checks
            .as_ref()
            .ok_or(Error::Storage)?
            .try_send(Box::new(move |auth, now| {
                let _ = reply.try_send(run(auth, now));
            }))
            .map_err(|_| Error::Storage)?;
        result.recv().await.map_err(|_| Error::Storage)?
    }

    async fn client(&self, mut stream: TcpStream, peer: IpAddr) {
        let request = within(request::read(&mut stream)).await;
        let outcome = match request {
            Some(Ok(request)) => self.check(move |auth, now| request.authorize(peer, auth, now)).await,
            Some(Err(error)) => Err(error),
            None => return,
        };
        let response = match outcome {
            Ok((Outcome::Upgrade(connection), Some(accept))) => {
                if let Some(_slot) = self.streams.try_acquire() {
                    socket::serve(self, stream, connection, accept).await;
                    return;
                }
                Response::empty("503 Service Unavailable")
            }
            Ok((Outcome::Upgrade(_), None)) => Response::empty("400 Bad Request"),
            Ok((Outcome::Lever(request, caller), _)) => {
                let bridge = self.bridge.clone();
                let files = Arc::clone(&self.auth.uploads);
                smol::unblock(move || match lever::answer(&files, &bridge, &caller.device, *request) {
                    Ok(mut reply) => {
                        reply.keep(caller.features);
                        Response::json(reply)
                    }
                    Err(_) => Response::empty("503 Service Unavailable"),
                })
                .await
            }
            Ok((Outcome::Session(session), _)) => Response::json(session),
            Ok((Outcome::Capabilities(capabilities), _)) => Response::json(capabilities),
            Ok((Outcome::Devices(devices), _)) => Response::json(devices),
            Ok((Outcome::Ticket(ticket), _)) => Response::json(ticket),
            Ok((Outcome::Revoked, _)) => Response::empty("204 No Content"),
            Err(error) => Response::empty(match error {
                Error::BadRequest => "400 Bad Request",
                Error::Unauthorized => "401 Unauthorized",
                Error::Forbidden => "403 Forbidden",
                Error::Storage | Error::Random => "503 Service Unavailable",
            }),
        };
        let _ = response.send(stream).await;
    }
}

async fn within<T>(task: impl Future<Output = T>) -> Option<T> {
    future::or(
        async {
            Timer::after(IO_TIMEOUT).await;
            None
        },
        async { Some(task.await) },
    )
    .await
}

struct Response {
    status: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn empty(status: &'static str) -> Self {
        Self {
            status,
            body: Vec::new(),
        }
    }

    fn json(value: impl serde::Serialize) -> Self {
        match serde_json::to_vec(&value) {
            Ok(body) => Self { status: "200 OK", body },
            Err(_) => Self::empty("500 Internal Server Error"),
        }
    }

    async fn send(self, stream: TcpStream) -> io::Result<()> {
        let mut stream = output::Output::new(stream, IO_TIMEOUT);
        let content = if self.status == "204 No Content" {
            String::new()
        } else {
            format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                self.body.len()
            )
        };
        let head = format!(
            "HTTP/1.1 {}\r\nConnection: close\r\nCache-Control: no-store\r\n{content}\r\n",
            self.status
        );
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&self.body).await
    }
}

#[cfg(test)]
mod tests;
