use crate::{
    control::{self, Action, Deck, Permissions, Slot},
    media::{self, Delivery, Kind, Mailbox},
};
use anyhow::{Context, Result, ensure};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response,
    body::{Bytes, Incoming},
    header,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use image::{GrayImage, ImageFormat, Luma};
use pulse_ui::egui;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tokio::sync::{Notify, Semaphore};

mod gate;
use gate::Gate;
pub use gate::{Stage, Status};
#[cfg(test)]
mod tests;

type Reply = Response<Full<Bytes>>;
type SendKey = fn(Action) -> Result<(), &'static str>;

#[derive(Clone)]
pub struct Network {
    pub name: String,
    pub ip: Ipv4Addr,
    mask: Ipv4Addr,
}

pub fn networks() -> Result<Vec<Network>> {
    let mut choices = Vec::new();
    for iface in if_addrs::get_if_addrs()? {
        if !iface.is_oper_up() || iface.is_p2p() {
            continue;
        }
        if let if_addrs::IfAddr::V4(addr) = iface.addr
            && addr.ip.is_private()
            && addr.prefixlen > 0
        {
            choices.push(Network {
                name: iface.name,
                ip: addr.ip,
                mask: addr.netmask,
            });
        }
    }
    choices.sort_by_key(|n| n.ip);
    choices.dedup_by_key(|n| n.ip);
    Ok(choices)
}

impl Network {
    fn accepts(&self, peer: Ipv4Addr) -> bool {
        (peer.is_private() || (cfg!(test) && peer.is_loopback()))
            && (peer.to_bits() ^ self.ip.to_bits()) & self.mask.to_bits() == 0
    }
}

struct Shared {
    authority: String,
    gate: Mutex<Gate>,
    inbox: Mailbox,
    uploads: Arc<Semaphore>,
    stop: Notify,
    ctx: egui::Context,
    send: SendKey,
}

pub struct Server {
    pub addr: SocketAddr,
    pub qr: GrayImage,
    shared: Arc<Shared>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Server {
    pub fn open(network: Network, deck: Deck, inbox: Mailbox, ctx: egui::Context) -> Result<Self> {
        ensure!(network.ip.is_private(), "Choose a private LAN address.");
        Self::start(network, deck, inbox, ctx, control::send)
    }

    fn start(
        network: Network,
        deck: Deck,
        inbox: Mailbox,
        ctx: egui::Context,
        send: SendKey,
    ) -> Result<Self> {
        #[cfg(test)]
        ensure!(network.ip.is_loopback(), "Tests may only bind loopback.");
        let token = gate::secret()?;
        let listener = TcpListener::bind((network.ip, 0))
            .context("Cannot listen on that adapter. Refresh the address list.")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let qr = qrcode::QrCode::new(format!("http://{addr}/#{token}"))?
            .render::<Luma<u8>>()
            .module_dimensions(6, 6)
            .build();
        let shared = Arc::new(Shared {
            authority: addr.to_string(),
            gate: Mutex::new(Gate::new(token, deck, Instant::now())),
            inbox,
            uploads: Arc::new(Semaphore::new(1)),
            stop: Notify::new(),
            ctx,
            send,
        });
        let state = Arc::clone(&shared);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()?;
        let worker = thread::Builder::new()
            .name("Portal · local session".into())
            .spawn(move || {
                if runtime.block_on(listen(listener, network, &state)).is_err() {
                    state
                        .gate
                        .lock()
                        .unwrap()
                        .close("Listener failed. Refresh the adapter list and try again.");
                }
                runtime.shutdown_background();
                state.ctx.request_repaint();
            })?;
        Ok(Self {
            addr,
            qr,
            shared,
            worker: Some(worker),
        })
    }

    pub fn status(&self) -> Status {
        self.shared.gate.lock().unwrap().status(Instant::now())
    }

    pub fn receiving(&self) -> bool {
        self.shared.uploads.available_permits() == 0
    }

    pub fn approve(&self) {
        self.shared.gate.lock().unwrap().approve(Instant::now());
    }

    pub fn set_permissions(&self, permissions: Permissions) {
        self.shared.gate.lock().unwrap().permissions(permissions);
    }

    pub fn stop(&self, reason: &'static str) {
        self.shared.gate.lock().unwrap().close(reason);
        self.shared.stop.notify_one();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop("Disconnected by the PC.");
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

async fn listen(
    listener: TcpListener,
    network: Network,
    state: &Arc<Shared>,
) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let slots = Arc::new(Semaphore::new(6));
    let mut clock = tokio::time::interval(Duration::from_millis(250));
    let mut window = Instant::now();
    let mut attempts = 0;
    loop {
        let (stream, remote) = tokio::select! {
            _ = state.stop.notified() => break,
            _ = clock.tick() => {
                let status = state.gate.lock().unwrap().status(Instant::now());
                if matches!(status.stage, Stage::Closed(_)) {
                    break;
                }
                continue;
            }
            connection = listener.accept() => connection?,
        };
        let IpAddr::V4(peer) = remote.ip() else {
            continue;
        };
        if !network.accepts(peer) {
            continue;
        }
        if window.elapsed() >= Duration::from_secs(1) {
            attempts = 0;
            window = Instant::now();
        }
        if attempts >= 40 {
            continue;
        }
        attempts += 1;
        let Ok(permit) = Arc::clone(&slots).try_acquire_owned() else {
            continue;
        };
        let state = Arc::clone(state);
        tokio::spawn(async move {
            let _permit = permit;
            serve(stream, state, peer).await;
        });
    }
    Ok(())
}

async fn serve(
    stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    state: Arc<Shared>,
    peer: Ipv4Addr,
) {
    let handler = service_fn(move |request| {
        let state = Arc::clone(&state);
        async move { Ok::<_, Infallible>(route(&state, peer, request).await) }
    });
    let connection = http1::Builder::new()
        .keep_alive(false)
        .max_headers(40)
        .max_buf_size(16 * 1024)
        .serve_connection(TokioIo::new(stream), handler);
    let _ = tokio::time::timeout(Duration::from_secs(20), connection).await;
}

fn reply(code: u16, mime: &str, content: impl Into<Bytes>) -> Reply {
    let content = content.into();
    Response::builder()
        .status(code)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, content.len())
        .header(header::CACHE_CONTROL, "no-store, no-transform")
        .header("Referrer-Policy", "same-origin")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .header("X-Content-Type-Options", "nosniff")
        .header("X-Frame-Options", "DENY")
        .header("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob: data:; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'")
        .body(Full::new(content))
        .expect("static response headers")
}

fn ok(body: Value) -> Reply {
    reply(200, "application/json", body.to_string())
}

fn error(code: u16, message: &str) -> Reply {
    reply(
        code,
        "application/json",
        json!({"error": message}).to_string(),
    )
}

fn asset(path: &str) -> Reply {
    match path {
        "/" => reply(
            200,
            "text/html; charset=utf-8",
            include_str!(r"phone\index.html"),
        ),
        "/portal.css" => reply(
            200,
            "text/css; charset=utf-8",
            include_str!(r"phone\portal.css"),
        ),
        "/portal.js" => reply(
            200,
            "text/javascript; charset=utf-8",
            include_str!(r"phone\portal.js"),
        ),
        _ => error(404, "Unknown page."),
    }
}

async fn route(state: &Shared, peer: Ipv4Addr, request: Request<Incoming>) -> Reply {
    let (parts, body) = request.into_parts();
    let headers = &parts.headers;
    let get = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok());
    if get(header::HOST) != Some(state.authority.as_str())
        || headers.get_all(header::HOST).iter().count() != 1
        || parts.uri.authority().is_some()
        || parts.uri.query().is_some()
        || headers.contains_key(header::TRANSFER_ENCODING)
        || headers.contains_key(header::CONTENT_ENCODING)
    {
        return error(400, "Unsupported request.");
    }
    let path = parts.uri.path();
    let length = get(header::CONTENT_LENGTH)
        .unwrap_or("0")
        .parse::<usize>()
        .unwrap_or(usize::MAX);
    if parts.method == Method::GET && length == 0 {
        return asset(path);
    }
    if parts.method != Method::POST
        || get(header::ORIGIN).and_then(|v| v.strip_prefix("http://")) != Some(&state.authority)
        || headers.get_all(header::ORIGIN).iter().count() != 1
    {
        return error(403, "Open the link on the same network.");
    }
    let Some(token) = get(header::AUTHORIZATION).and_then(|v| v.strip_prefix("Bearer ")) else {
        return error(401, "Scan a new invitation.");
    };
    let upload = Kind::from_path(path);
    if length > upload.map_or(0, Kind::limit) {
        return error(413, "Image or request too large.");
    }
    let now = Instant::now();
    let kind = {
        let mut gate = state.gate.lock().unwrap();
        if path == "/pair" {
            return match gate.pair(peer, token, now) {
                Ok((token, check)) => {
                    state.ctx.request_repaint();
                    ok(json!({"token":token, "check":format!("{check:06}")}))
                }
                Err(_) => error(
                    401,
                    "Invitation expired or already used. Scan a new QR code.",
                ),
            };
        }
        let Some(stage) = gate.authenticate(peer, token, now) else {
            return error(401, "This session has ended.");
        };
        if path == "/leave" {
            gate.close("Disconnected by the phone.");
            state.ctx.request_repaint();
            return ok(json!({}));
        }
        let linked = matches!(stage, Stage::Linked { .. });
        if path == "/status" {
            let status = gate.status(now);
            let p = status.permissions;
            let deck = p
                .media
                .then(|| p.deck.map(|slot| (slot != Slot::Off).then(|| slot.label())));
            return ok(json!({
                "ready":linked, "seconds":status.seconds, "slides":p.slides, "deck":deck
            }));
        }
        if !linked {
            return error(403, "Waiting for PC approval.");
        }
        let Some(kind) = upload else {
            let response = gate.control(path, state.send, now);
            state.ctx.request_repaint();
            return response;
        };
        if !gate.admit_upload(kind, now) {
            return error(429, "Wait a moment before sending another image.");
        }
        kind
    };
    let format = match get(header::CONTENT_TYPE) {
        Some("image/jpeg") if !kind.is_ink() => ImageFormat::Jpeg,
        Some("image/png") if kind.is_ink() || kind == Kind::Code => ImageFormat::Png,
        _ => return error(415, "Unsupported image type."),
    };
    if length == 0 {
        return error(400, "An image is required.");
    }
    let Ok(permit) = Arc::clone(&state.uploads).try_acquire_owned() else {
        return error(429, "The PC is still processing an image.");
    };
    state.ctx.request_repaint();
    let Ok(data) = Limited::new(body, length).collect().await else {
        return error(400, "Incomplete image.");
    };
    let decoded = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        media::decode(kind, format, &data.to_bytes())
    })
    .await;
    let delivery = match decoded {
        Ok(Ok(item)) => item,
        Ok(Err(message)) => return error(422, message),
        Err(_) => return error(422, "The PC could not read this image."),
    };
    // Approval can be revoked while the body is in flight or being decoded.
    let mut gate = state.gate.lock().unwrap();
    if !matches!(
        gate.authenticate(peer, token, Instant::now()),
        Some(Stage::Linked { .. })
    ) {
        return error(401, "This session has ended.");
    }
    let response = match &delivery {
        Delivery::Picture(_) => ok(json!({})),
        Delivery::Code(reading) => ok(json!(reading)),
    };
    if let Err(message) = state.inbox.lock().unwrap().deliver(delivery) {
        return error(409, message);
    }
    state.ctx.request_repaint();
    response
}
