use super::*;
use crate::{control::DEFAULT_DECK, media::Inbox};
use image::{DynamicImage, Rgba, RgbaImage};
use std::{
    io::{Cursor, ErrorKind, Read, Write},
    net::TcpStream,
};

static KEYS: Mutex<Vec<Action>> = Mutex::new(Vec::new());

fn host() -> Server {
    let network = Network {
        name: "Loopback only".into(),
        ip: Ipv4Addr::LOCALHOST,
        mask: Ipv4Addr::new(255, 255, 255, 255),
    };
    Server::start(
        network,
        DEFAULT_DECK,
        Mailbox::default(),
        egui::Context::default(),
        |key| {
            KEYS.lock().unwrap().push(key);
            Ok(())
        },
    )
    .unwrap()
}

fn invite(server: &Server) -> String {
    let qr = &server.qr;
    let decoded = rxing::helpers::detect_in_luma_slice(qr, qr.width(), qr.height(), None).unwrap();
    decoded
        .getText()
        .strip_prefix(&format!("http://{}/#", server.addr))
        .unwrap()
        .into()
}

fn request(server: &Server, first_line: &str, headers: &str, data: &[u8]) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    assert!(server.addr.ip().is_loopback());
    let mut request = format!(
        "{first_line} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{headers}\r\n",
        server.addr
    )
    .into_bytes();
    request.extend_from_slice(data);
    // Exercise the same HTTP parser and response writer without host HTTP filters
    // rewriting the phone page or replaying a non-idempotent action.
    let raw = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (mut phone, pc) = tokio::io::duplex(32 * 1024);
            let work = tokio::spawn(serve(pc, Arc::clone(&server.shared), Ipv4Addr::LOCALHOST));
            phone.write_all(&request).await.unwrap();
            let mut raw = String::new();
            phone.read_to_string(&mut raw).await.unwrap();
            work.await.unwrap();
            raw
        });
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head
        .split_ascii_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, body.to_owned())
}

fn post(server: &Server, path: &str, token: &str, mime: &str, bytes: &[u8]) -> (u16, Value) {
    let headers = format!(
        "Origin: http://{}\r\nAuthorization: Bearer {token}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n",
        server.addr,
        bytes.len()
    );
    let (status, body) = request(server, &format!("POST {path}"), &headers, bytes);
    (status, serde_json::from_str(&body).unwrap())
}

fn api(server: &Server, path: &str, token: &str) -> (u16, Value) {
    post(server, path, token, "text/plain", &[])
}

fn pending(server: &Server, invite: &str) -> String {
    let (code, result) = api(server, "/pair", invite);
    assert_eq!(code, 200);
    let Stage::Waiting { check, .. } = server.status().stage else {
        panic!("host did not receive request")
    };
    assert_eq!(result["check"], format!("{check:06}"));
    let ticket = result["token"].as_str().unwrap();
    assert_ne!(ticket, invite);
    ticket.to_owned()
}

fn encode(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}

#[test]
fn phone_bundle_resolves_locally_and_does_not_serve_disk_files() {
    let server = host();
    let (status, page) = request(&server, "GET /", "", &[]);
    assert_eq!(status, 200);
    assert!(!page.contains(&invite(&server)));
    assert!(page.contains("capture=\"environment\""));
    for path in ["/portal.css", "/portal.js"] {
        assert!(page.contains(path));
        let (status, contents) = request(&server, &format!("GET {path}"), "", &[]);
        assert_eq!(status, 200);
        assert!(!contents.is_empty() && !contents.contains("https://"));
    }
    assert_eq!(request(&server, "GET /Cargo.toml", "", &[]).0, 404);
    assert_eq!(request(&server, "GET /../README.md", "", &[]).0, 404);
}

#[test]
fn loopback_socket_reports_approval_and_stops_on_disconnect() {
    let server = host();
    let ticket = pending(&server, &invite(&server));
    server.approve();
    let addr = server.addr;
    assert!(addr.ip().is_loopback());
    let query = || -> std::io::Result<String> {
        let mut socket = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        write!(
            socket,
            "POST /status HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nAuthorization: Bearer {ticket}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        let mut reply = String::new();
        socket.read_to_string(&mut reply)?;
        Ok(reply)
    };
    let mut response = query();
    for _ in 0..2 {
        if response
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::ConnectionReset)
        {
            response = query();
        }
    }
    let response = response.unwrap();
    assert!(response.starts_with("HTTP/1.1 200") && response.contains("\"ready\":true"));
    server.stop("Host disconnect");
    drop(server);
    assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(350)).is_err());
}

#[test]
fn qr_link_needs_host_approval_then_only_permitted_keys_are_sent() {
    let server = host();
    let invite = invite(&server);
    assert_eq!(api(&server, "/pair", "wrong").0, 401);
    let cross_origin = format!("Authorization: Bearer {invite}\r\nOrigin: http://127.0.0.1:1\r\n");
    assert_eq!(request(&server, "POST /pair", &cross_origin, &[]).0, 403);
    let ticket = pending(&server, &invite);
    assert_eq!(api(&server, "/pair", &invite).0, 401);
    assert_eq!(api(&server, "/status", &ticket).1["ready"], false);
    assert_eq!(api(&server, "/next", &ticket).0, 403);
    assert_eq!(post(&server, "/photo", &ticket, "image/jpeg", &[1]).0, 403);
    server.approve();
    assert_eq!(api(&server, "/status", &invite).0, 401);
    assert_eq!(api(&server, "/status", &ticket).1["ready"], true);
    assert_eq!(api(&server, "/previous", &ticket).0, 403);
    let mut settings = Permissions::locked(DEFAULT_DECK);
    settings.deck[0] = Slot::PlayPause;
    settings.deck[1] = Slot::Off;
    settings.media = true;
    server.set_permissions(settings);
    let state = api(&server, "/status", &ticket).1;
    assert_eq!(state["deck"][0], "Play / pause");
    assert_eq!(state["deck"][1], Value::Null);
    for path in ["/deck/1", "/deck/6", "/deck/00", "/next", "/anything"] {
        assert_eq!(api(&server, path, &ticket).0, 403);
    }
    assert_eq!(api(&server, "/deck/0", &ticket).0, 200);
    settings.slides = true;
    settings.media = false;
    server.set_permissions(settings);
    assert_eq!(api(&server, "/deck/0", &ticket).0, 403);
    thread::sleep(Duration::from_millis(260));
    assert_eq!(api(&server, "/next", &ticket).0, 200);
    thread::sleep(Duration::from_millis(260));
    assert_eq!(api(&server, "/previous", &ticket).0, 200);
    assert_eq!(
        *KEYS.lock().unwrap(),
        [
            Action::Media(Slot::PlayPause),
            Action::Forward,
            Action::Back
        ]
    );
    assert_eq!(api(&server, "/leave", &ticket).0, 200);
    assert!(matches!(server.status().stage, Stage::Closed(_)));
}

#[test]
fn phone_http_delivers_stills_live_transparent_ink_and_local_code_text() {
    let server = host();
    let token = pending(&server, &invite(&server));
    server.approve();
    let oversized = format!(
        "Authorization: Bearer {token}\r\nOrigin: http://{}\r\nContent-Type: image/jpeg\r\nContent-Length: 6291457\r\n",
        server.addr
    );
    assert_eq!(request(&server, "POST /photo", &oversized, &[]).0, 413);
    let jpeg = encode(&DynamicImage::new_rgb8(160, 100), ImageFormat::Jpeg);
    assert_eq!(post(&server, "/photo", &token, "image/jpeg", &jpeg).0, 200);
    let mut drawing = RgbaImage::new(360, 180);
    drawing.put_pixel(3, 2, Rgba([0, 47, 81, 255]));
    let ink = encode(&drawing.into(), ImageFormat::Png);
    assert_eq!(post(&server, "/ink", &token, "image/png", &ink).0, 200);
    let inbox = Arc::clone(&server.shared.inbox);
    let tablet = inbox.lock().unwrap().tablet.clone().unwrap();
    assert_eq!(tablet.preview[(3, 2)].g(), 47);
    assert_eq!(tablet.preview[(3, 3)].a(), 0);
    thread::sleep(Duration::from_millis(370));
    let cropped = encode(&DynamicImage::new_rgb8(90, 70), ImageFormat::Jpeg);
    assert_eq!(
        post(&server, "/scan", &token, "image/jpeg", &cropped).0,
        200
    );
    thread::sleep(Duration::from_millis(370));
    assert_eq!(
        post(&server, "/signature", &token, "image/png", &ink).0,
        200
    );
    let text = "<b>Local only</b>";
    let code: GrayImage = qrcode::QrCode::new(text)
        .unwrap()
        .render::<Luma<u8>>()
        .module_dimensions(6, 6)
        .build();
    thread::sleep(Duration::from_millis(370));
    let (status, reply) = post(
        &server,
        "/code",
        &token,
        "image/jpeg",
        &encode(&code.into(), ImageFormat::Jpeg),
    );
    assert_eq!(status, 200);
    assert_eq!(reply["text"], text);
    server.stop("Test complete");
    let Inbox { captures, code, .. } = inbox.lock().unwrap().clone();
    assert_eq!(captures.len(), 3);
    assert_eq!(captures[0].kind, Kind::Photo);
    assert_eq!(captures[1].kind, Kind::Scan);
    assert_eq!(captures[1].preview.size, [90, 70]);
    assert_eq!(captures[2].preview[(3, 2)].g(), 47);
    assert_eq!(code.unwrap().text, text);
}

#[test]
fn pending_denial_idle_timeout_and_absolute_expiry_revoke_access() {
    let now = Instant::now();
    let peer = Ipv4Addr::LOCALHOST;
    let start = || Gate::new("invite".into(), DEFAULT_DECK, now);
    let mut gate = start();
    let later = now + Duration::from_secs(121);
    assert!(gate.pair(peer, "invite", later).is_err());
    let mut gate = start();
    let (key, _) = gate.pair(peer, "invite", now).unwrap();
    gate.approve(later);
    assert!(gate.authenticate(peer, &key, later).is_none());
    let mut gate = start();
    let (key, _) = gate.pair(peer, "invite", now).unwrap();
    gate.close("Declined");
    gate.approve(now);
    assert!(gate.authenticate(peer, &key, now).is_none());
    let mut gate = start();
    let (key, _) = gate.pair(peer, "invite", now).unwrap();
    gate.approve(now);
    assert!(
        gate.authenticate(Ipv4Addr::new(127, 0, 0, 2), &key, later)
            .is_none()
    );
    assert!(
        gate.authenticate(peer, &key, now + Duration::from_secs(151))
            .is_none()
    );
    let mut gate = start();
    let (key, _) = gate.pair(peer, "invite", now).unwrap();
    gate.approve(now);
    for heartbeat in 1..18 {
        assert!(
            gate.authenticate(peer, &key, now + Duration::from_secs(heartbeat * 100))
                .is_some()
        );
    }
    assert!(
        gate.authenticate(peer, &key, now + Duration::from_secs(1800))
            .is_none()
    );
}

#[test]
fn only_the_selected_subnet_and_bounded_control_cadence_are_allowed() {
    let network = Network {
        name: "Synthetic".into(),
        ip: Ipv4Addr::new(192, 168, 2, 10),
        mask: Ipv4Addr::new(255, 255, 255, 0),
    };
    assert!(network.accepts(Ipv4Addr::new(192, 168, 2, 11)));
    assert!(!network.accepts(Ipv4Addr::new(192, 168, 3, 11)));
    let now = Instant::now();
    let mut gate = Gate::new("invite".into(), DEFAULT_DECK, now);
    gate.pair(Ipv4Addr::LOCALHOST, "invite", now).unwrap();
    gate.approve(now);
    gate.permissions(Permissions {
        slides: true,
        media: false,
        deck: DEFAULT_DECK,
    });
    assert_eq!(gate.control("/next", |_| Ok(()), now).status(), 200);
    assert_eq!(
        gate.control("/previous", |_| panic!("too soon"), now)
            .status(),
        429
    );
    gate.close("Stop");
    assert_eq!(
        gate.control("/next", |_| panic!("disconnected"), now)
            .status(),
        403
    );
}
