use super::ImageGenError;
use super::validate::{is_loopback_http, validate_base_url};
use std::io::Read;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

pub(crate) const MAX_HTTP_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub(crate) struct HttpTimeouts {
    pub(crate) connect: Duration,
    pub(crate) recv_response: Duration,
    pub(crate) recv_body: Duration,
    pub(crate) total: Duration,
}

impl Default for HttpTimeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(15),
            recv_response: Duration::from_secs(120),
            recv_body: Duration::from_secs(60),
            total: Duration::from_secs(180),
        }
    }
}

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Running,
    Cancelled,
    Publishing,
}

#[derive(Default)]
struct CancelState {
    phase: Phase,
    agent: Option<ureq::Agent>,
}

#[derive(Default)]
pub(crate) struct CancelHandle {
    state: Mutex<CancelState>,
}

impl CancelHandle {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).phase == Phase::Cancelled
    }

    pub(crate) fn is_publishing(&self) -> bool {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).phase == Phase::Publishing
    }

    pub(crate) fn cancel(&self) -> bool {
        let agent = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.phase != Phase::Running {
                return false;
            }
            state.phase = Phase::Cancelled;
            state.agent.take()
        };
        if let Some(agent) = agent {
            agent.shutdown();
        }
        true
    }

    fn register_agent(&self, agent: ureq::Agent) -> Result<(), ImageGenError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.phase != Phase::Running {
            drop(state);
            agent.shutdown();
            return Err(ImageGenError::cancelled());
        }
        state.agent = Some(agent);
        Ok(())
    }

    fn clear_agent(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.agent = None;
    }

    pub(crate) fn begin_publish(&self) -> Result<(), ImageGenError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.phase != Phase::Running {
            return Err(ImageGenError::cancelled());
        }
        state.phase = Phase::Publishing;
        Ok(())
    }
}

fn status_error(status: u16) -> ImageGenError {
    let detail = match status {
        300..=399 => "Lever does not follow redirects. Check the Provider's base URL.",
        400 | 422 => "Check the Model, image size and reference images.",
        401 | 403 => "Check the Provider's API key and Model access.",
        404 => "Check the Provider's base URL and Model ID.",
        408 | 504 => "The request timed out.",
        413 => "Try smaller reference images.",
        429 => "Check the Provider's quota or try again later.",
        500..=599 => "The Provider could not complete the request. Try again later.",
        _ => "The Provider refused the request.",
    };
    ImageGenError::provider(format!("Image generation failed with HTTP {status}. {detail}"))
}

pub(crate) struct HttpPostRequest<'a> {
    pub(crate) url: &'a str,
    pub(crate) allow_insecure_http: bool,
    pub(crate) content_type: &'a str,
    pub(crate) auth_header: Option<(&'a str, &'a str)>,
    pub(crate) body: &'a [u8],
}

pub(crate) fn post_bytes(
    request: &HttpPostRequest<'_>,
    timeouts: HttpTimeouts,
    cancel: &CancelHandle,
) -> Result<Vec<u8>, ImageGenError> {
    let url = request.url;
    let allow_insecure_http = request.allow_insecure_http;
    let content_type = request.content_type;
    let auth_header = request.auth_header;
    let body = request.body;
    let _ = validate_base_url(url, allow_insecure_http)?;
    if cancel.is_cancelled() {
        return Err(ImageGenError::cancelled());
    }

    let loopback = is_loopback_http(url);
    let mut builder = ureq::Agent::config_builder()
        .https_only(!loopback && !allow_insecure_http)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(timeouts.connect))
        .timeout_recv_response(Some(timeouts.recv_response))
        .timeout_recv_body(Some(timeouts.recv_body))
        .timeout_global(Some(timeouts.total))
        .user_agent(concat!("crowbar-lever/", env!("CARGO_PKG_VERSION")));
    if loopback {
        builder = builder.proxy(None);
    }
    let agent = builder.build().new_agent();
    cancel.register_agent(agent.clone())?;

    let result = (|| -> Result<Vec<u8>, ImageGenError> {
        let mut req = agent
            .post(url)
            .header("Content-Type", content_type)
            .header("Accept", "application/json");
        if let Some((name, value)) = auth_header {
            req = req.header(name, value);
        }

        let response = match req.send(body) {
            Ok(resp) => resp,
            Err(err) => {
                if cancel.is_cancelled() {
                    return Err(ImageGenError::cancelled());
                }
                return Err(ImageGenError::provider(match err {
                    ureq::Error::Timeout(_) => "The image Provider timed out.",
                    _ => "The image request failed. Check the connection and the Provider's base URL.",
                }));
            }
        };

        let status = response.status().as_u16();
        if status == 206 || response.headers().contains_key("content-range") {
            return Err(ImageGenError::provider(
                "The image Provider returned a partial response.",
            ));
        }
        if !(200..300).contains(&status) {
            return Err(status_error(status));
        }
        let limit = MAX_HTTP_RESPONSE_BYTES;
        if let Some(declared) = response.body().content_length()
            && declared > limit as u64
        {
            return Err(ImageGenError::provider(format!(
                "Provider response exceeds the {limit}-byte limit."
            )));
        }

        let mut reader = response.into_body().into_reader();
        let mut out = Vec::new();
        let mut chunk = [0u8; 64 * 1024];
        loop {
            if cancel.is_cancelled() {
                return Err(ImageGenError::cancelled());
            }
            let n = match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) if cancel.is_cancelled() => return Err(ImageGenError::cancelled()),
                Err(_) => return Err(ImageGenError::provider("Could not read the image Provider's response.")),
            };
            if out.len().saturating_add(n) > limit {
                return Err(ImageGenError::provider(format!(
                    "Provider response exceeded the {limit}-byte limit."
                )));
            }
            out.extend_from_slice(&chunk[..n]);
        }
        Ok(out)
    })();

    cancel.clear_agent();
    result
}
