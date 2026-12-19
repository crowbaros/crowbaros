use super::validate::{is_loopback_http, scrub_secret, validate_base_url};
use super::{ImageGenError, ImageGenErrorKind};
use std::io::Read;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

pub(crate) const MAX_HTTP_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_HTTP_ERROR_BYTES: usize = 64 * 1024;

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

#[derive(Default)]
struct CancelState {
    cancelled: bool,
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
        self.state.lock().unwrap_or_else(PoisonError::into_inner).cancelled
    }

    pub(crate) fn cancel(&self) {
        let agent = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.cancelled = true;
            state.agent.take()
        };
        if let Some(agent) = agent {
            agent.shutdown();
        }
    }

    fn register_agent(&self, agent: ureq::Agent) -> Result<(), ImageGenError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.cancelled {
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

    pub(crate) fn with_publish_gate<T>(
        &self,
        publish: impl FnOnce() -> Result<T, ImageGenError>,
    ) -> Result<T, ImageGenError> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.cancelled {
            return Err(ImageGenError::cancelled());
        }
        publish()
    }
}

pub(crate) struct HttpResponse {
    pub(crate) status: u16,
    pub(crate) body: Vec<u8>,
}

pub(crate) struct HttpPostRequest<'a> {
    pub(crate) url: &'a str,
    pub(crate) allow_insecure_http: bool,
    pub(crate) content_type: &'a str,
    pub(crate) auth_header: Option<(&'a str, &'a str)>,
    pub(crate) secret_to_scrub: Option<&'a str>,
    pub(crate) body: &'a [u8],
}

pub(crate) fn post_bytes(
    request: &HttpPostRequest<'_>,
    timeouts: HttpTimeouts,
    cancel: &CancelHandle,
) -> Result<HttpResponse, ImageGenError> {
    let url = request.url;
    let allow_insecure_http = request.allow_insecure_http;
    let content_type = request.content_type;
    let auth_header = request.auth_header;
    let secret_to_scrub = request.secret_to_scrub;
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

    let result = (|| -> Result<HttpResponse, ImageGenError> {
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
                let msg = scrub_secret(&err.to_string(), secret_to_scrub);
                return Err(ImageGenError::provider(format!("Provider HTTP request failed: {msg}")));
            }
        };

        let status = response.status().as_u16();
        let limit = if (200..300).contains(&status) {
            MAX_HTTP_RESPONSE_BYTES
        } else {
            MAX_HTTP_ERROR_BYTES
        };

        if let Some(declared) = response.body().content_length()
            && declared > limit as u64
            && (200..300).contains(&status)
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
                Err(err) => {
                    if cancel.is_cancelled() {
                        return Err(ImageGenError::cancelled());
                    }
                    let msg = scrub_secret(&err.to_string(), secret_to_scrub);
                    return Err(ImageGenError::provider(format!(
                        "Failed reading Provider response: {msg}"
                    )));
                }
            };
            if out.len().saturating_add(n) > limit {
                if (200..300).contains(&status) {
                    return Err(ImageGenError::provider(format!(
                        "Provider response exceeded the {limit}-byte limit."
                    )));
                }
                let take = limit.saturating_sub(out.len());
                out.extend_from_slice(&chunk[..take]);
                break;
            }
            out.extend_from_slice(&chunk[..n]);
        }

        if cancel.is_cancelled() {
            return Err(ImageGenError::cancelled());
        }
        if (300..400).contains(&status) {
            return Err(ImageGenError::new(
                ImageGenErrorKind::ProviderError,
                format!("Provider endpoint returned unexpected HTTP redirect ({status}); redirects are disabled."),
            ));
        }
        Ok(HttpResponse { status, body: out })
    })();

    cancel.clear_agent();
    result
}
