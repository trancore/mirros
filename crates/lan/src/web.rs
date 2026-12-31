use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::stream;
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

const JPEG_STREAM: &str = "application/vnd.mirrors.frames";

#[derive(Deserialize)]
struct FrameQuery {
    after: Option<u64>,
}

fn viewer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .find_map(|(name, token)| (name == COOKIE).then_some(token))
}

async fn frame(
    State(lan): State<Lan>,
    headers: HeaderMap,
    Query(query): Query<FrameQuery>,
) -> Response {
    let token = viewer_token(&headers);
    let mut changes = lan.changed.subscribe();
    if headers
        .get(header::ACCEPT)
        .is_some_and(|accept| accept == JPEG_STREAM)
    {
        if let Err(status) = latest_frame(&lan, token, None) {
            return status.into_response();
        }
        let Some(token) = token.map(str::to_owned) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        let body = stream::unfold(
            (lan, token, changes, None),
            |(lan, token, mut changes, mut after)| async move {
                let frame = wait_for_frame(
                    &lan,
                    Some(&token),
                    after,
                    &mut changes,
                    Duration::from_millis(500),
                )
                .await;
                let chunk = match frame {
                    Ok(Some((sequence, jpeg))) => {
                        after = Some(sequence);
                        let length = u32::try_from(jpeg.len()).ok()?;
                        let mut packet = Vec::with_capacity(4 + jpeg.len());
                        packet.extend_from_slice(&length.to_be_bytes());
                        packet.extend_from_slice(&jpeg);
                        Bytes::from(packet)
                    }
                    Ok(None) => Bytes::from_static(&[0, 0, 0, 0]),
                    Err(_) => return None,
                };
                Some((
                    Ok::<_, std::convert::Infallible>(chunk),
                    (lan, token, changes, after),
                ))
            },
        );
        return (
            [(header::CONTENT_TYPE, JPEG_STREAM)],
            Body::from_stream(body),
        )
            .into_response();
    }
    match wait_for_frame(
        &lan,
        token,
        query.after,
        &mut changes,
        Duration::from_millis(180),
    )
    .await
    {
        Ok(Some((sequence, jpeg))) => (
            [
                (header::CONTENT_TYPE.as_str(), "image/jpeg".to_string()),
                ("x-frame-sequence", sequence.to_string()),
            ],
            jpeg,
        )
            .into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(status) => status.into_response(),
    }
}

async fn wait_for_frame(
    lan: &Lan,
    token: Option<&str>,
    after: Option<u64>,
    changes: &mut tokio::sync::watch::Receiver<()>,
    timeout: Duration,
) -> Result<Option<(u64, Bytes)>, StatusCode> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(frame) = latest_frame(lan, token, after)? {
            return Ok(Some(frame));
        }
        if tokio::time::timeout_at(deadline, changes.changed())
            .await
            .is_err()
        {
            return latest_frame(lan, token, after);
        }
    }
}

fn latest_frame(
    lan: &Lan,
    token: Option<&str>,
    after: Option<u64>,
) -> Result<Option<(u64, Bytes)>, StatusCode> {
    // Recheck authorization on every frame, including after a stream has opened.
    let pairing = lan.pairing.lock().unwrap();
    if !token.is_some_and(|token| pairing.authorized(token)) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let frames = lan.frames.lock().unwrap();
    if !frames.active {
        return Err(StatusCode::CONFLICT);
    }
    Ok(frames
        .latest
        .as_ref()
        .filter(|(sequence, _)| after != Some(*sequence))
        .cloned())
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
