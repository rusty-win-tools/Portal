use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageEncoder, ImageFormat, codecs::png::PngEncoder};
use rusty_portal_engine::{
    control::{self, DEFAULT_DECK, Deck, Permissions, Slot},
    media::{CAPACITY, Export, Kind, Mailbox, Picture},
    preview,
    server::{self, Server, Stage},
};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Cursor, ErrorKind, Read},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    QueryDosDeviceW,
};

#[derive(Default)]
pub struct Engine {
    server: Option<Server>,
    lease: Option<File>,
    session: u64,
    signal: preview::Context,
    offline: Option<&'static str>,
    deck: Option<Deck>,
    gallery: Gallery,
}

#[derive(Clone)]
struct Asset {
    id: u64,
    picture: Arc<Picture>,
}

impl Asset {
    fn describe(&self) -> Value {
        json!({"id":self.id,"title":self.picture.kind.name(),"dimensions":self.picture.dimensions(),
            "ink":self.picture.kind.is_ink()})
    }

    fn png(&self) -> Result<Value> {
        let image = &self.picture.preview;
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes).write_image(
            &image.pixels,
            image.size[0] as u32,
            image.size[1] as u32,
            image::ExtendedColorType::Rgba8,
        )?;
        Ok(json!(STANDARD.encode(bytes)))
    }
}

#[derive(Default)]
struct Gallery {
    inbox: Mailbox,
    serial: u64,
    captures: Vec<Asset>,
    tablet: Option<Asset>,
    displayed_ink: Option<Asset>,
}

impl Gallery {
    fn refresh(&mut self) -> Value {
        let inbox = {
            let mut locked = self.inbox.lock().unwrap();
            let snapshot = locked.clone();
            locked.notice = None;
            snapshot
        };
        self.captures.retain(|asset| {
            inbox
                .captures
                .iter()
                .any(|p| Arc::ptr_eq(p, &asset.picture))
        });
        for picture in inbox.captures {
            if !self
                .captures
                .iter()
                .any(|asset| Arc::ptr_eq(&asset.picture, &picture))
            {
                self.serial += 1;
                self.captures.push(Asset {
                    id: self.serial,
                    picture,
                });
            }
        }
        if let Some(picture) = inbox.tablet
            && self
                .tablet
                .as_ref()
                .is_none_or(|a| !Arc::ptr_eq(&a.picture, &picture))
        {
            self.serial += 1;
            self.tablet = Some(Asset {
                id: self.serial,
                picture,
            });
        }
        json!({
            "captures":self.captures.iter().map(Asset::describe).collect::<Vec<_>>(),
            "tablet":self.tablet.as_ref().map(Asset::describe),
            "hasCode":inbox.code.is_some(),"notice":inbox.notice.map(Kind::name)
        })
    }

    fn preview(&mut self, id: u64) -> Result<Value> {
        if let Some(asset) = self.tablet.as_ref().filter(|asset| asset.id == id) {
            self.displayed_ink = Some(asset.clone());
            return asset.png();
        }
        self.capture(id)?.png()
    }

    fn capture(&self, id: u64) -> Result<&Asset> {
        self.captures
            .iter()
            .find(|asset| asset.id == id)
            .context("Select an available capture.")
    }

    fn snapshot_ink(&mut self, id: u64) -> Result<()> {
        let frame = self
            .displayed_ink
            .as_ref()
            .filter(|asset| asset.id == id)
            .context("Wait for a live tablet frame.")?;
        let mut inbox = self.inbox.lock().unwrap();
        ensure!(
            inbox.captures.len() < CAPACITY,
            "Save and remove a capture first."
        );
        ensure!(
            !inbox
                .captures
                .iter()
                .any(|p| Arc::ptr_eq(p, &frame.picture)),
            "This drawing is already in Captures."
        );
        inbox.captures.push(frame.picture.clone());
        inbox.notice = Some(Kind::Signature);
        Ok(())
    }

    fn remove(&mut self, id: u64) -> Result<()> {
        let asset = self.capture(id)?;
        self.inbox
            .lock()
            .unwrap()
            .captures
            .retain(|p| !Arc::ptr_eq(p, &asset.picture));
        self.captures.retain(|asset| asset.id != id);
        Ok(())
    }

    fn clear_code(&mut self, expected: &Value) -> Result<()> {
        let mut inbox = self.inbox.lock().unwrap();
        ensure!(
            inbox.code.is_some() && json!(inbox.code) == *expected,
            "The latest code changed. Review the current reading first."
        );
        inbox.code = None;
        Ok(())
    }

    fn export(&self, id: u64, r: &Value) -> Result<Value> {
        let asset = match self.displayed_ink.as_ref().filter(|asset| asset.id == id) {
            Some(asset) => asset,
            None => self.capture(id)?,
        };
        let format = match text(r, "format")? {
            "png" => Export::Png,
            "jpg" => Export::Jpeg,
            "pdf" => Export::Pdf,
            _ => bail!("Choose PNG, JPEG or PDF."),
        };
        let path = export_path(Path::new(text(r, "folder")?), text(r, "name")?, format)?;
        let _pins = pin_export_folder(path.parent().context("Choose a local folder.")?)?;
        asset.picture.save(&path, format)?;
        Ok(json!(path))
    }
}

fn export_path(folder: &Path, name: &str, format: Export) -> Result<PathBuf> {
    let name = name.trim();
    ensure!(
        crate::store::local(folder)
            && folder.to_str().is_some_and(|p| !p.contains('/')
                && !p
                    .split('\\')
                    .any(|s| matches!(s, "." | "..") || s.ends_with(['.', ' ']))),
        "Choose a local destination folder."
    );
    ensure!(
        !name.is_empty()
            && name.encode_utf16().count() <= 128
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || " _-".contains(c)),
        "Use a short name with letters, digits, spaces, hyphens or underscores."
    );
    Ok(folder.join(format!("Portal-{name}.{}", format.extension())))
}

fn pin_export_folder(folder: &Path) -> Result<Vec<File>> {
    let letter = folder
        .to_str()
        .context("Choose a local folder.")?
        .as_bytes()[0];
    let drive = [u16::from(letter.to_ascii_uppercase()), u16::from(b':'), 0];
    let mut device = [0u16; 2048];
    let count =
        unsafe { QueryDosDeviceW(drive.as_ptr(), device.as_mut_ptr(), device.len() as u32) };
    ensure!(count > 0, "Cannot identify the selected drive.");
    let target = String::from_utf16(device.split(|unit| *unit == 0).next().unwrap_or_default())?;
    ensure!(
        target
            .strip_prefix(r"\Device\HarddiskVolume")
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())),
        "For private exports, choose a local disk, not a mapped or redirected drive."
    );
    // Keep each folder pinned through create_new, including when reusing a previous destination.
    let mut pins = Vec::new();
    let mut parts = folder.ancestors().collect::<Vec<_>>();
    parts.reverse();
    for part in parts {
        let file = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(
                FILE_FLAG_OPEN_REPARSE_POINT
                    | FILE_FLAG_BACKUP_SEMANTICS
                    | FILE_FLAG_OPEN_NO_RECALL,
            )
            .open(part)
            .context("Cannot use this folder. Choose a new local destination.")?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_dir()
                && meta.file_attributes()
                    & (FILE_ATTRIBUTE_REPARSE_POINT
                        | FILE_ATTRIBUTE_OFFLINE
                        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                        | FILE_ATTRIBUTE_RECALL_ON_OPEN)
                    == 0,
            "Choose an ordinary local folder without links or cloud placeholders."
        );
        pins.push(file);
    }
    Ok(pins)
}

fn read_layout(dir: &Path) -> Result<Deck> {
    let mut data = Vec::new();
    let file = match File::open(dir.join("deck.json")) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(DEFAULT_DECK),
        Err(err) => return Err(err.into()),
    };
    file.take(4097).read_to_end(&mut data)?;
    ensure!(data.len() <= 4096, "The saved deck is too large.");
    serde_json::from_slice(&data).context("Cannot read the saved media layout.")
}

fn save_layout(dir: &Path, previous: &Value, deck: &Deck) -> Result<()> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("layout.lock"))?;
    lock.try_lock()
        .context("Media layout is being saved. Try again.")?;
    ensure!(
        *previous == json!(read_layout(dir)?),
        "The media layout changed in another window. Reload the saved layout before editing."
    );
    crate::store::save(&dir.join("deck.json"), serde_json::to_vec(deck)?)?;
    Ok(())
}

fn text<'a>(r: &'a Value, key: &str) -> Result<&'a str> {
    r[key].as_str().with_context(|| format!("Missing {key}."))
}

fn asset_id(r: &Value) -> Result<u64> {
    r["id"].as_u64().context("Select an image first.")
}

fn check_pair(stage: Stage, r: &Value) -> Result<()> {
    let Stage::Waiting { peer, check } = stage else {
        bail!("This pairing request ended.")
    };
    ensure!(
        text(r, "peer")? == peer.to_string() && text(r, "check")? == format!("{check:06}"),
        "Phone or comparison changed. Decline and try again."
    );
    Ok(())
}

fn update_permission(mut current: Permissions, r: &Value) -> Result<Permissions> {
    if r["op"] == "useLayout" {
        ensure!(
            r["confirmed"] == true,
            "Confirm the temporary layout for this session."
        );
        current.deck = serde_json::from_value(r["deck"].clone())?;
        return Ok(current);
    }
    let enable = r["enabled"].as_bool().context("Choose lock or enable.")?;
    ensure!(
        !enable || r["confirmed"] == true,
        "Confirm remote controls for this phone first."
    );
    match text(r, "control")? {
        "slides" => current.slides = enable,
        "media" => current.media = enable,
        _ => bail!("Choose a remote control."),
    }
    Ok(current)
}

impl Engine {
    fn layout(&mut self) -> Result<Deck> {
        if let Some(deck) = self.deck {
            return Ok(deck);
        }
        let deck = read_layout(&crate::data_dir()?)?;
        self.deck = Some(deck);
        Ok(deck)
    }

    fn start(&mut self, r: &Value) -> Result<Value> {
        ensure!(self.server.is_none(), "Disconnect before pairing again.");
        ensure!(
            r["confirmed"] == true,
            "Confirm the selected adapter first."
        );
        let ip = text(r, "ip")?.parse::<std::net::Ipv4Addr>()?;
        let network = server::networks()?
            .into_iter()
            .find(|n| n.ip == ip)
            .context("Choose an available private adapter.")?;
        let pid = u32::try_from(r["pid"].as_u64().context("Missing window identity.")?)?;
        ensure!(pid != 0, "Missing window identity.");
        let lease = File::options()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(crate::data_dir()?.join("session.lock"))?;
        lease
            .try_lock()
            .context("Another preview window is hosting a session.")?;
        control::set_window_pid(pid);
        let deck = self.layout()?;
        let server = Server::open(
            network,
            deck,
            self.gallery.inbox.clone(),
            self.signal.clone(),
        )?;
        let mut image = Cursor::new(Vec::new());
        DynamicImage::ImageLuma8(server.qr.clone()).write_to(&mut image, ImageFormat::Png)?;
        self.offline = None;
        self.session += 1;
        self.lease = Some(lease);
        self.server = Some(server);
        Ok(json!({"session":self.session,"qr":STANDARD.encode(image.into_inner())}))
    }

    fn stop(&mut self, reason: &'static str) {
        if let Some(server) = self.server.take() {
            server.stop(reason);
        }
        self.lease = None;
        self.offline = Some(reason);
        self.signal.request_repaint();
    }

    fn current(&self, r: &Value) -> Result<&Server> {
        self.server
            .as_ref()
            .filter(|_| r["session"] == self.session)
            .context("This session has ended.")
    }

    fn poll(&mut self, r: &Value) -> Value {
        let mut state = json!({"stage":"offline"});
        if let Some(server) = &self.server {
            let status = server.status();
            state = json!({
                "session":self.session,"address":server.addr,"seconds":status.seconds,
                "silence":status.silence,"receiving":server.receiving(),
                "slides":status.permissions.slides,"media":status.permissions.media,
                "deck":status.permissions.deck.map(Slot::label),
                "last":status.last_action.map(|a|a.label()),"actions":status.actions
            });
            match status.stage {
                Stage::Inviting => state["stage"] = json!("inviting"),
                Stage::Waiting { peer, check } => {
                    state["stage"] = json!("waiting");
                    state["peer"] = json!(peer);
                    state["check"] = json!(format!("{check:06}"));
                }
                Stage::Linked { peer } => {
                    state["stage"] = json!("linked");
                    state["peer"] = json!(peer);
                }
                Stage::Closed(reason) => {
                    self.stop(reason);
                    state = json!({"stage":"offline"});
                }
            }
        }
        state["reason"] = json!(self.offline);
        let revision = self.signal.0.load(Ordering::Acquire);
        if r["revision"] != revision {
            state["revision"] = json!(revision);
            state["gallery"] = self.gallery.refresh();
        }
        state
    }

    pub fn handle(&mut self, r: &Value) -> Result<Value> {
        match text(r, "op")? {
            "poll" => return Ok(self.poll(r)),
            "adapters" => {
                ensure!(
                    self.server.is_none(),
                    "Disconnect before changing adapters."
                );
                return Ok(json!(
                    server::networks()?
                        .iter()
                        .map(|n| json!({"name":n.name,"ip":n.ip}))
                        .collect::<Vec<_>>()
                ));
            }
            "start" => return self.start(r),
            "approve" => {
                ensure!(
                    r["confirmed"] == true,
                    "Compare both six-digit codes before approving."
                );
                let server = self.current(r)?;
                check_pair(server.status().stage, r)?;
                server.approve();
                ensure!(
                    matches!(server.status().stage, Stage::Linked { .. }),
                    "The pairing request expired."
                );
                server.set_permissions(Permissions::locked(
                    self.deck.context("Load the saved layout first.")?,
                ));
            }
            "stop" => {
                self.current(r)?;
                self.stop("Disconnected. No listening port.");
            }
            "layout" => {
                if r["reload"] == true {
                    self.deck = Some(read_layout(&crate::data_dir()?)?);
                }
                let slots = std::iter::once(Slot::Off)
                    .chain(DEFAULT_DECK)
                    .map(|s| json!({"id":s,"label":s.label()}))
                    .collect::<Vec<_>>();
                return Ok(json!({"choices":slots,"deck":self.layout()?,"defaults":DEFAULT_DECK}));
            }
            "saveLayout" => {
                let deck: Deck = serde_json::from_value(r["deck"].clone())?;
                if let Some(server) = &self.server
                    && server.status().permissions.media
                {
                    ensure!(
                        r["session"] == self.session && r["confirmed"] == true,
                        "Confirm the change to the live media deck."
                    );
                }
                save_layout(&crate::data_dir()?, &r["previous"], &deck)?;
                self.deck = Some(deck);
                if let Some(server) = &self.server {
                    let status = server.status();
                    if matches!(status.stage, Stage::Linked { .. }) {
                        server.set_permissions(Permissions {
                            deck,
                            ..status.permissions
                        });
                    }
                }
            }
            "permissions" | "useLayout" => {
                let server = self.current(r)?;
                let status = server.status();
                let Stage::Linked { peer } = status.stage else {
                    bail!("Approve the phone first.")
                };
                ensure!(
                    text(r, "peer")? == peer.to_string(),
                    "The approved phone changed."
                );
                server.set_permissions(update_permission(status.permissions, r)?);
            }
            "preview" => return self.gallery.preview(asset_id(r)?),
            "export" => return self.gallery.export(asset_id(r)?, r),
            "remove" => {
                ensure!(
                    r["confirmed"] == true,
                    "Review and confirm the selected capture before removing it."
                );
                self.gallery.remove(asset_id(r)?)?;
            }
            "snapshot" => self.gallery.snapshot_ink(asset_id(r)?)?,
            "code" => return Ok(json!(self.gallery.inbox.lock().unwrap().code)),
            "clearCode" => self.gallery.clear_code(&r["reading"])?,
            _ => bail!("Unknown Portal command."),
        }
        self.signal.request_repaint();
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use rusty_portal_engine::media;

    fn tablet(gallery: &mut Gallery, value: u8) -> u64 {
        let pixels = RgbaImage::from_pixel(4, 3, Rgba([value, 0, 0, 255]));
        let mut data = Cursor::new(Vec::new());
        pixels.write_to(&mut data, ImageFormat::Png).unwrap();
        let delivery = media::decode(Kind::Ink, ImageFormat::Png, data.get_ref()).unwrap();
        gallery.inbox.lock().unwrap().deliver(delivery).unwrap();
        gallery.refresh()["tablet"]["id"].as_u64().unwrap()
    }

    #[test]
    fn confirm_only_the_current_phone_and_six_digits() {
        let state = Stage::Waiting {
            peer: "192.168.0.20".parse().unwrap(),
            check: 7,
        };
        let mut request = json!({"peer":"192.168.0.20","check":"000007"});
        check_pair(state, &request).unwrap();
        assert!(check_pair(Stage::Inviting, &request).is_err());
        request["check"] = json!("7");
        assert!(check_pair(state, &request).is_err());
        request["check"] = json!("000007");
        request["peer"] = json!("192.168.0.21");
        assert!(check_pair(state, &request).is_err());
    }

    #[test]
    fn each_control_and_session_layout_require_separate_consent() -> Result<()> {
        let locked = Permissions::locked(DEFAULT_DECK);
        let mut request = json!({"control":"media","enabled":true});
        assert!(update_permission(locked, &request).is_err());
        request["confirmed"] = json!(true);
        let disabled = [Slot::Off; 6];
        let mut layout = json!({"op":"useLayout","deck":disabled});
        assert!(update_permission(locked, &layout).is_err());
        layout["confirmed"] = json!(true);
        let configured = update_permission(locked, &layout)?;
        assert!(!configured.media && !configured.slides);
        let current = update_permission(configured, &request)?;
        assert!(current.media && !current.slides);
        assert_eq!(current.deck, disabled);
        let current = update_permission(
            current,
            &json!({"control":"slides","enabled":false,"media":false}),
        )?;
        assert!(current.media && !current.slides);
        Ok(())
    }

    #[test]
    fn a_stale_clear_cannot_discard_a_new_code() -> Result<()> {
        let mut gallery = Gallery::default();
        gallery.inbox.lock().unwrap().code = Some(media::Reading {
            text: "new".into(),
            format: "QR".into(),
        });
        assert!(
            gallery
                .clear_code(&json!({"format":"QR","text":"old"}))
                .is_err()
        );
        gallery.clear_code(&json!({"format":"QR","text":"new"}))?;
        assert_eq!(gallery.refresh()["hasCode"], false);
        Ok(())
    }

    #[test]
    fn stale_saved_layout_does_not_replace_another_windows_assignments() -> Result<()> {
        let dir = std::env::current_dir()?.join(format!("portal-layout-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let off = [Slot::Off; 6];
        let initial = read_layout(&dir)?;
        save_layout(&dir, &json!(initial), &off)?;
        let repeated = save_layout(&dir, &json!(initial), &initial);
        let stored = read_layout(&dir)?;
        std::fs::remove_file(dir.join("deck.json"))?;
        std::fs::remove_file(dir.join("layout.lock"))?;
        std::fs::remove_dir(dir)?;
        assert!(repeated.is_err());
        assert_eq!(stored, off);
        Ok(())
    }

    #[test]
    fn snapshot_tracks_displayed_frame_not_latest_upload() {
        let mut gallery = Gallery::default();
        let id = tablet(&mut gallery, 1);
        let displayed = gallery.preview(id).unwrap();
        let latest = tablet(&mut gallery, 2);
        gallery.snapshot_ink(id).unwrap();
        assert!(gallery.snapshot_ink(id).is_err());
        let kept = gallery.refresh()["captures"][0]["id"].as_u64().unwrap();
        assert_eq!(gallery.preview(kept).unwrap(), displayed);
        assert_ne!(gallery.preview(latest).unwrap(), displayed);
        gallery.remove(kept).unwrap();
        assert!(gallery.preview(kept).is_err());
    }

    #[test]
    fn exports_own_one_new_file_without_overwriting() {
        let folder = std::env::current_dir().unwrap();
        let mut gallery = Gallery::default();
        let id = tablet(&mut gallery, 3);
        gallery.preview(id).unwrap();
        let name = format!("fixture-{}", std::process::id());
        let request = json!({"folder":folder,"format":"png","name":name});
        let path = gallery.export(id, &request).unwrap();
        let repeated = gallery.export(id, &request);
        let result = std::fs::read(path.as_str().unwrap()).unwrap();
        std::fs::remove_file(path.as_str().unwrap()).unwrap();
        assert!(repeated.is_err());
        assert_eq!(image::load_from_memory(&result).unwrap().width(), 4);
        assert!(export_path(&folder, r"..\escape", Export::Pdf).is_err());
    }
}
