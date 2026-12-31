use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{ConnectInfo, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use tower_http::services::{ServeDir, ServeFile};

use crate::{
    Error,
    pairing::{COOKIE, COOKIE_AGE, Finish, Pairing, PairingRequest},
};

#[derive(Clone)]
pub struct Network {
    pub address: SocketAddr,
    pub prefix: u8,
}

impl Network {
    fn allows(&self, peer: IpAddr) -> bool {
        match (self.address.ip(), peer, self.prefix) {
            (IpAddr::V4(address), IpAddr::V4(peer), 1..=32) => {
                let mask = u32::MAX << (32 - self.prefix);
                u32::from(address) & mask == u32::from(peer) & mask
            }
            _ => false,
        }
    }
}

#[derive(Default)]
struct Frames {
    active: bool,
    generation: u64,
    sequence: u64,
    latest: Option<(u64, Bytes)>,
}

#[derive(Clone)]
pub struct Lan {
    network: Network,
    pairing: Arc<Mutex<Pairing>>,
    frames: Arc<Mutex<Frames>>,
    changed: tokio::sync::watch::Sender<()>,
}

impl Lan {
    pub fn new(network: Network, devices: &Path) -> Result<Self, Error> {
        Ok(Self {
            network,
            pairing: Arc::new(Mutex::new(Pairing::load(devices)?)),
            frames: Arc::default(),
            changed: tokio::sync::watch::channel(()).0,
        })
    }

    pub fn invite(&self) -> Result<String, Error> {
        let token = self.pairing.lock().unwrap().invite(Instant::now())?;
        Ok(format!("https://{}/#pair={token}", self.network.address))
    }

    pub fn pending(&self) -> Option<PairingRequest> {
        self.pairing.lock().unwrap().pending(Instant::now())
    }

    pub fn decide(&self, code: &str, allow: bool) -> bool {
        self.pairing
            .lock()
            .unwrap()
            .decide(code, allow, Instant::now())
    }

    pub fn devices(&self) -> Vec<String> {
        self.pairing.lock().unwrap().devices()
    }

    pub fn revoke(&self, id: &str) -> Result<(), Error> {
        self.pairing.lock().unwrap().revoke(id)?;
        self.changed.send_replace(());
        Ok(())
    }

    pub fn begin(&self) -> u64 {
        let mut frames = self.frames.lock().unwrap();
        frames.generation += 1;
        frames.active = true;
        frames.latest = None;
        self.changed.send_replace(());
        frames.generation
    }

    pub fn stop(&self) {
        let mut frames = self.frames.lock().unwrap();
        frames.active = false;
        frames.latest = None;
        self.changed.send_replace(());
    }

    pub fn end(&self, generation: u64) {
        let mut frames = self.frames.lock().unwrap();
        if frames.generation == generation {
            frames.active = false;
            frames.latest = None;
            self.changed.send_replace(());
        }
    }

    pub fn publish(&self, generation: u64, jpeg: Vec<u8>) {
        let mut frames = self.frames.lock().unwrap();
        if frames.active && frames.generation == generation {
            frames.sequence += 1;
            frames.latest = Some((frames.sequence, jpeg.into()));
            self.changed.send_replace(());
        }
    }

    pub fn sharing(&self) -> bool {
        self.frames.lock().unwrap().active
    }
}

#[derive(Deserialize)]
struct PairToken {
    token: String,
}

#[derive(Serialize)]
struct PairTicket {
    ticket: String,
    code: String,
}

async fn claim(State(lan): State<Lan>, Json(body): Json<PairToken>) -> Response {
    match lan
        .pairing
        .lock()
        .unwrap()
        .claim(&body.token, Instant::now())
    {
        Ok(Some((ticket, code))) => Json(PairTicket { ticket, code }).into_response(),
        Ok(None) => StatusCode::GONE.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn finish(State(lan): State<Lan>, Json(body): Json<PairToken>) -> Response {
    match lan
        .pairing
        .lock()
        .unwrap()
        .finish(&body.token, Instant::now())
    {
        Ok(Finish::Approved(token)) => {
            let cookie = format!(
                "{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={COOKIE_AGE}"
            );
            (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
        }
        Ok(Finish::Pending) => StatusCode::ACCEPTED.into_response(),
        Ok(Finish::Expired) => StatusCode::GONE.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[derive(Deserialize)]
struct FrameQuery {
    after: Option<u64>,
}

async fn frame(
    State(lan): State<Lan>,
    headers: HeaderMap,
    Query(query): Query<FrameQuery>,
) -> Response {
    let token = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .find_map(|(name, token)| (name == COOKIE).then_some(token));
    let mut changes = lan.changed.subscribe();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(180);
    loop {
        if let Some(response) = frame_response(&lan, token, query.after) {
            return response;
        }
        if tokio::time::timeout_at(deadline, changes.changed())
            .await
            .is_err()
        {
            return frame_response(&lan, token, query.after)
                .unwrap_or_else(|| StatusCode::NO_CONTENT.into_response());
        }
    }
}

fn frame_response(lan: &Lan, token: Option<&str>, after: Option<u64>) -> Option<Response> {
    // Keep the authorization lock until the frame has been selected.
    let pairing = lan.pairing.lock().unwrap();
    if !token.is_some_and(|token| pairing.authorized(token)) {
        return Some(StatusCode::UNAUTHORIZED.into_response());
    }
    let frames = lan.frames.lock().unwrap();
    if !frames.active {
        return Some(StatusCode::CONFLICT.into_response());
    }
    frames
        .latest
        .as_ref()
        .filter(|(sequence, _)| after != Some(*sequence))
        .map(|(sequence, jpeg)| {
            (
                [
                    (header::CONTENT_TYPE.as_str(), "image/jpeg".to_string()),
                    ("x-frame-sequence", sequence.to_string()),
                ],
                jpeg.clone(),
            )
                .into_response()
        })
}

async fn boundary(State(lan): State<Lan>, request: Request, next: Next) -> Response {
    let authority = lan.network.address.to_string();
    let host = request
        .uri()
        .authority()
        .map(|value| value.as_str())
        .or_else(|| {
            request
                .headers()
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
        });
    let allowed_peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|peer| lan.network.allows(peer.0.ip()));
    if !allowed_peer || host != Some(authority.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.method() == Method::POST {
        let expected = format!("https://{authority}");
        if request
            .headers()
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            != Some(expected.as_str())
        {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; connect-src 'self'; manifest-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
    ));
    response
}

pub async fn start_https(
    network: Network,
    devices: &Path,
    assets: PathBuf,
    certificate: Vec<u8>,
    key: Vec<u8>,
) -> Result<(Lan, axum_server::Handle<SocketAddr>), Error> {
    if !matches!(network.address.ip(), IpAddr::V4(ip) if ip != Ipv4Addr::UNSPECIFIED)
        || !(1..=32).contains(&network.prefix)
    {
        return Err("A specific IPv4 address and valid subnet are required".into());
    }
    let lan = Lan::new(network.clone(), devices)?;
    let app = Router::new()
        .route("/api/pair/claim", post(claim))
        .route("/api/pair/finish", post(finish))
        .route("/api/frame", get(frame))
        .fallback_service(
            ServeDir::new(&assets).not_found_service(ServeFile::new(assets.join("404.html"))),
        )
        .layer(axum::extract::DefaultBodyLimit::max(1024))
        .layer(middleware::from_fn_with_state(lan.clone(), boundary))
        .with_state(lan.clone());
    // The ring provider keeps the Windows build independent of an AWS-LC toolchain.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let tls = axum_server::tls_rustls::RustlsConfig::from_der(vec![certificate], key).await?;
    let listener = std::net::TcpListener::bind(network.address)?;
    listener.set_nonblocking(true)?;
    let handle = axum_server::Handle::new();
    let server = axum_server::from_tcp_rustls(listener, tls)?.handle(handle.clone());
    let task = tokio::spawn(server.serve(app.into_make_service_with_connect_info::<SocketAddr>()));
    if handle.listening().await.is_none() {
        task.await??;
        return Err("HTTPS listener did not start".into());
    }
    Ok((lan, handle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ipv4_peers_in_the_selected_subnet_are_allowed() {
        let network = Network {
            address: "192.168.1.20:8443".parse().unwrap(),
            prefix: 24,
        };
        assert!(network.allows("192.168.1.200".parse().unwrap()));
        assert!(!network.allows("192.168.2.20".parse().unwrap()));
        assert!(!network.allows("203.0.113.20".parse().unwrap()));
        assert!(!network.allows("::1".parse().unwrap()));
    }
}
