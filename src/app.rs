use crate::{
    control::{DEFAULT_DECK, Deck, Permissions, Slot},
    media::{CAPACITY, Export, Inbox, Kind, Mailbox, Picture},
    server::{self, Network, Server, Stage, Status},
};
use pulse_ui::{
    self as ui, Latest, Shell, eframe,
    egui::{self, Align, Color32, Context, Key, Layout, Modifiers, RichText, TextureHandle, Ui},
};
use std::{
    fs::File,
    io::Read,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const CONNECT: usize = 0;
const CAPTURES: usize = 1;
const TABLET: usize = 2;
const CODES: usize = 3;
const CONTROLS: usize = 4;
const PAGES: &[(&str, &str)] = &[
    ("\u{e701}", "Connection"),
    ("\u{e91b}", "Captures"),
    ("\u{e70f}", "Live tablet"),
    ("\u{e8c8}", "Code reader"),
    ("\u{e9e9}", "Controls"),
];

enum Confirm {
    Remove(Arc<Picture>),
    Close,
}

pub struct Portal {
    shell: Shell,
    page: usize,
    networks: Vec<Network>,
    selected: Option<usize>,
    discovery: Arc<Latest<Result<Vec<Network>, String>>>,
    refreshing: bool,
    server: Option<Server>,
    qr: Option<TextureHandle>,
    reviewing: bool,
    offline: String,
    deck: Deck,
    saved_deck: Deck,
    inbox: Mailbox,
    showed_tablet: bool,
    index: usize,
    preview: Option<(Arc<Picture>, TextureHandle)>,
    fit_width: bool,
    export: Arc<Latest<Result<Option<PathBuf>, String>>>,
    exporting: bool,
    error: Option<String>,
    confirm: Option<Confirm>,
    closing: bool,
}

fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Portal {
    pub fn new(cc: &eframe::CreationContext<'_>, shell: Shell) -> Self {
        let deck = File::open(shell.dir.join("deck.json"))
            .ok()
            .and_then(|file| serde_json::from_reader(file.take(4096)).ok())
            .unwrap_or(DEFAULT_DECK);
        let mut app = Self {
            shell,
            page: CONNECT,
            networks: Vec::new(),
            selected: None,
            discovery: Latest::new(&cc.egui_ctx),
            refreshing: false,
            server: None,
            qr: None,
            reviewing: false,
            offline: "No listening port · Start only on a trusted network.".into(),
            deck,
            saved_deck: deck,
            inbox: Mailbox::default(),
            showed_tablet: false,
            index: 0,
            preview: None,
            fit_width: false,
            export: Latest::new(&cc.egui_ctx),
            exporting: false,
            error: None,
            confirm: None,
            closing: false,
        };
        app.refresh();
        app
    }

    fn refresh(&mut self) {
        if self.refreshing || self.server.is_some() {
            return;
        }
        self.refreshing = true;
        self.selected = None;
        self.networks.clear();
        let result = Arc::clone(&self.discovery);
        thread::spawn(move || result.post(server::networks().map_err(|e| e.to_string())));
    }

    fn start(&mut self, ctx: &Context) {
        let Some(network) = self.selected.and_then(|i| self.networks.get(i)) else {
            return;
        };
        if self.server.is_some() {
            return;
        }
        match Server::open(
            network.clone(),
            self.deck,
            Arc::clone(&self.inbox),
            ctx.clone(),
        ) {
            Ok(server) => {
                let size = [server.qr.width() as usize, server.qr.height() as usize];
                self.qr = Some(ctx.load_texture(
                    "One-time invitation",
                    egui::ColorImage::from_gray(size, &server.qr),
                    egui::TextureOptions::NEAREST,
                ));
                self.server = Some(server);
                self.showed_tablet = false;
                self.error = None;
                ctx.request_repaint();
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn disconnect(&self) {
        if let Some(server) = &self.server {
            server.stop("Disconnected by the PC. No listening port.");
        }
    }

    fn update_session(&mut self, ctx: &Context) -> Option<Status> {
        let status = self.server.as_ref()?.status();
        if status.stage != Stage::Inviting {
            self.qr = None;
        }
        if let Stage::Closed(reason) = status.stage {
            self.server = None;
            self.reviewing = false;
            self.offline = reason.to_owned();
            self.shell.notice(reason);
            return None;
        }
        let waiting = matches!(status.stage, Stage::Waiting { .. });
        if waiting && !self.reviewing {
            self.page = CONNECT;
        }
        self.reviewing = waiting;
        ctx.request_repaint_after(Duration::from_millis(500));
        Some(status)
    }

    fn receive(&mut self) -> Inbox {
        if let Some(result) = self.discovery.take() {
            self.refreshing = false;
            match result {
                Ok(list) => self.networks = list,
                Err(e) => self.error = Some(format!("Could not list local adapters: {e}")),
            }
        }
        if let Some(result) = self.export.take() {
            self.exporting = false;
            match result {
                Ok(Some(path)) => self.shell.notice(format!("Saved to {}", path.display())),
                Ok(None) => {}
                Err(e) => self.error = Some(e),
            }
        }
        let snapshot = {
            let mut inbox = self.inbox.lock().unwrap();
            let data = inbox.clone();
            inbox.notice = None;
            data
        };
        if let Some(kind) = snapshot.notice {
            let page = match kind {
                Kind::Ink if self.showed_tablet => return snapshot,
                Kind::Ink => {
                    self.showed_tablet = true;
                    TABLET
                }
                Kind::Code => CODES,
                _ => {
                    self.index = snapshot.captures.len().saturating_sub(1);
                    CAPTURES
                }
            };
            if self.page == CONNECT && !self.reviewing {
                self.page = page;
            } else if self.page != page {
                self.shell
                    .notice(format!("{} received · Open {}", kind.name(), PAGES[page].1));
            }
        }
        snapshot
    }

    fn save(&mut self, picture: Arc<Picture>, format: Export) {
        if self.exporting {
            return;
        }
        self.exporting = true;
        let result = Arc::clone(&self.export);
        thread::spawn(move || {
            let ext = format.extension();
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            let name = format!("Portal-{}-{}.{ext}", picture.kind.name(), now.as_secs());
            let Some(mut path) = rfd::FileDialog::new()
                .set_title("Save a new copy")
                .add_filter(ext.to_uppercase(), &[ext])
                .set_file_name(name)
                .save_file()
            else {
                result.post(Ok(None));
                return;
            };
            path.set_extension(ext);
            result.post(
                picture
                    .save(&path, format)
                    .map(|()| Some(path))
                    .map_err(|e| format!("{e:#}")),
            );
        });
    }

    fn status_bar(&mut self, view: &mut Ui, status: Option<Status>) {
        let t = self.shell.t;
        let (label, detail) = match status {
            Some(state) => match state.stage {
                Stage::Inviting => (
                    "Pairing",
                    format!("Invitation expires in {}", clock(state.seconds)),
                ),
                Stage::Waiting { peer, .. } => {
                    ("Check phone", format!("Approval needed for {peer}"))
                }
                Stage::Linked { peer } => {
                    let keys = match (state.permissions.slides, state.permissions.media) {
                        (false, false) => "Keys locked",
                        (true, false) => "Slides on",
                        (false, true) => "Deck on",
                        (true, true) => "Slides + deck on",
                    };
                    (
                        "Linked",
                        format!("{peer}  ·  {} left  ·  {keys}", clock(state.seconds)),
                    )
                }
                Stage::Closed(reason) => ("Offline", reason.to_owned()),
            },
            None => ("Offline", self.offline.clone()),
        };
        view.horizontal(|view| {
            ui::badge(view, t, label);
            view.with_layout(Layout::right_to_left(Align::Center), |view| {
                if status.is_some()
                    && view
                        .button(RichText::new("Disconnect").color(t.danger))
                        .on_hover_text("Stop listening and revoke access (Ctrl+D)")
                        .clicked()
                {
                    self.disconnect();
                }
                if self.reviewing
                    && self.page != CONNECT
                    && ui::primary(view, t, "Review").clicked()
                {
                    self.page = CONNECT;
                }
                if self.exporting || self.server.as_ref().is_some_and(Server::receiving) {
                    view.spinner();
                    view.label(if self.exporting {
                        "Saving…"
                    } else {
                        "Receiving…"
                    });
                }
                view.with_layout(Layout::left_to_right(Align::Center), |view| {
                    view.add(egui::Label::new(ui::small(t, &detail)).truncate())
                        .on_hover_text(detail);
                });
            });
        });
        view.separator();
    }

    fn connection(&mut self, view: &mut Ui, status: Option<Status>) {
        let t = self.shell.t;
        match (status, self.server.as_ref()) {
            (Some(state), Some(server)) if state.stage == Stage::Inviting => {
                ui::header(view, "Scan with your phone", |_| {});
                ui::panel(view, t, |view| {
                    view.horizontal_top(|view| {
                        if let Some(qr) = &self.qr {
                            view.image(qr);
                        }
                        view.add_space(10.);
                        view.vertical(|view| {
                            view.label(ui::section("One phone · One invitation"));
                            view.label("1. Join the same trusted Wi-Fi as this PC.");
                            view.label("2. Scan with the phone’s camera and open the local page.");
                            view.label("3. Compare the digits before approving.");
                            view.label(ui::small(t, format!("Local HTTP  ·  {}", server.addr)));
                            ui::meter(view, t, state.seconds as f32 / 120., t.accent);
                            view.label(ui::small(
                                t,
                                format!(
                                    "Expires in {}  ·  Keep this code private.",
                                    clock(state.seconds)
                                ),
                            ));
                        });
                    });
                });
                view.label(ui::small(t, "If the page will not open, check the chosen adapter, Windows firewall and Wi-Fi client isolation. Never forward this port."));
            }
            (
                Some(Status {
                    stage: Stage::Waiting { peer, check },
                    ..
                }),
                Some(server),
            ) => {
                ui::header(view, "Approve this phone?", |_| {});
                ui::panel(view, t, |view| {
                    view.vertical_centered(|view| {
                        view.label(ui::section(format!("Request from {peer}")));
                        view.label(RichText::new(format!("{check:06}")).font(egui::FontId::monospace(44.)).color(t.accent));
                        view.label("Compare all six digits on your phone. Decline if they don’t match.");
                        view.label(ui::small(t, "Approval allows photos, scans, ink and code reading for up to 30 minutes. Remote keys start locked."));
                        view.add_space(6.);
                        if ui::primary(view, t, "Digits match · Approve").clicked() {
                            server.approve();
                        }
                        if view.button("Decline and stop listening").clicked() {
                            server.stop("Request declined. No listening port.");
                        }
                    });
                });
            }
            (
                Some(
                    state @ Status {
                        stage: Stage::Linked { peer },
                        ..
                    },
                ),
                Some(server),
            ) => {
                ui::header(view, "Phone connected", |_| {});
                ui::panel(view, t, |view| {
                    ui::property(view, t, "Phone", &peer.to_string());
                    ui::property(view, t, "This PC", &server.addr.to_string());
                    ui::property(
                        view,
                        t,
                        "Last contact",
                        &format!("{} seconds ago", state.silence),
                    );
                    ui::property(view, t, "Time remaining", &clock(state.seconds));
                    view.label(ui::small(t, "Leave the phone page open. The link also closes after 2½ minutes without contact."));
                    if state.silence > 15 {
                        view.colored_label(
                            t.warning,
                            "Waiting for the phone. Is the page still open?",
                        );
                    }
                });
                self.shortcuts(view);
            }
            _ => {
                ui::header(view, "Connect a phone", |_| {});
                ui::panel(view, t, |view| {
                    view.label(ui::section("Choose this PC’s LAN address"));
                    view.label("Select the Wi-Fi or Ethernet adapter on your phone’s network. Only that address will listen.");
                    view.horizontal_wrapped(|view| {
                        let chosen = self
                            .selected
                            .map(|i| self.networks[i].ip.to_string())
                            .unwrap_or_else(|| "Select an address".into());
                        egui::ComboBox::from_id_salt("network")
                            .width(225.)
                            .selected_text(chosen)
                            .show_ui(view, |view| {
                                for (i, network) in self.networks.iter().enumerate() {
                                    view.selectable_value(
                                        &mut self.selected,
                                        Some(i),
                                        format!("{} · {}", network.ip, network.name),
                                    );
                                }
                            });
                        if ui::glyph_button(view, "\u{e72c}", "Refresh adapters (Ctrl+R)").clicked()
                        {
                            self.refresh();
                        }
                        view.add_enabled_ui(self.selected.is_some(), |view| {
                            if ui::primary(view, t, "Show pairing QR").clicked() {
                                self.start(view.ctx());
                            }
                        });
                        if self.refreshing {
                            view.spinner();
                        }
                    });
                    if self.networks.is_empty() && !self.refreshing {
                        view.colored_label(
                            t.warning,
                            "No active private IPv4 adapter. Join a trusted LAN, then refresh.",
                        );
                    }
                    view.label(ui::small(t, "Uses unencrypted HTTP · Trusted private networks only. One-use QR expires in 2 minutes. You approve the phone before it can send anything."));
                });
                self.shortcuts(view);
            }
        }
    }

    fn shortcuts(&mut self, view: &mut Ui) {
        let t = self.shell.t;
        view.add_space(4.);
        view.label(ui::section("Phone tools"));
        ui::panel(view, t, |view| {
            for (page, title, detail) in [
                (
                    CAPTURES,
                    "Photos & scans",
                    "Review stills and cropped pages · Save PNG, JPEG or PDF",
                ),
                (
                    TABLET,
                    "Live tablet",
                    "Sketch or sign on the phone · Export transparent ink",
                ),
                (
                    CODES,
                    "Barcode & QR reader",
                    "Read a photographed code locally · Copy as text",
                ),
                (
                    CONTROLS,
                    "Presenter & media deck",
                    "Enable slide keys and choose six media controls",
                ),
            ] {
                if ui::item(view, t, title, detail, false).clicked() {
                    self.page = page;
                }
            }
        });
    }

    fn pictures(&mut self, view: &mut Ui, inbox: &Inbox) {
        let t = self.shell.t;
        let tablet = self.page == TABLET;
        let count = inbox.captures.len();
        let title = PAGES[self.page].1;
        ui::header(view, title, |view| {
            if !tablet {
                ui::badge(view, t, &format!("{count} of {CAPACITY}"));
            }
        });
        if !tablet && count > 1 {
            view.horizontal_wrapped(|view| {
                for (index, photo) in inbox.captures.iter().enumerate() {
                    view.selectable_value(
                        &mut self.index,
                        index,
                        format!("{} · {}", index + 1, photo.kind.name()),
                    );
                }
            });
        }
        self.index = self.index.min(count.saturating_sub(1));
        let picture = if tablet {
            inbox.tablet.as_ref()
        } else {
            inbox.captures.get(self.index)
        };
        let Some(picture) = picture else {
            let hint = if tablet {
                "Open Tablet on your paired phone and draw. The latest frame will appear here."
            } else {
                "Use Photo, Scan or Keep a snapshot on the paired phone. Nothing is written to disk until you save."
            };
            ui::empty(view, t, PAGES[self.page].0, "Waiting for your phone", hint);
            return;
        };
        ui::panel(view, t, |view| {
            view.horizontal_wrapped(|view| {
                view.label(ui::section(picture.kind.name()));
                view.label(ui::small(t, picture.dimensions()));
                view.checkbox(&mut self.fit_width, "Fit width");
                view.add_enabled_ui(!self.exporting, |view| {
                    if ui::primary(view, t, "Save PNG")
                        .on_hover_text("Save a new PNG (Ctrl+S)")
                        .clicked()
                    {
                        self.save(Arc::clone(picture), Export::Png);
                    }
                    if !picture.kind.is_ink() {
                        if view.button("JPEG").clicked() {
                            self.save(Arc::clone(picture), Export::Jpeg);
                        }
                        if view
                            .button("PDF")
                            .on_hover_text("Single-page scan")
                            .clicked()
                        {
                            self.save(Arc::clone(picture), Export::Pdf);
                        }
                    }
                });
                if !tablet && view.button("Remove").clicked() {
                    self.confirm = Some(Confirm::Remove(Arc::clone(picture)));
                }
            });
            if self
                .preview
                .as_ref()
                .is_none_or(|(old, _)| !Arc::ptr_eq(old, picture))
            {
                let texture = view.ctx().load_texture(
                    "Phone preview",
                    Arc::clone(&picture.preview),
                    egui::TextureOptions::LINEAR,
                );
                self.preview = Some((Arc::clone(picture), texture));
            }
            let texture = self.preview.as_ref().unwrap().1.clone();
            let size = texture.size_vec2();
            let mut scale = view.available_width() / size.x;
            if !self.fit_width {
                let h = (view.ctx().content_rect().height() - 325.).max(215.);
                scale = scale.min(h / size.y);
            }
            view.vertical_centered(|view| {
                let mut image = egui::Image::new(&texture).fit_to_exact_size(size * scale);
                if picture.kind.is_ink() {
                    image = image.bg_fill(Color32::WHITE);
                }
                view.add(image.sense(egui::Sense::click()))
                    .context_menu(|view| {
                        if view.button("Save PNG").clicked() {
                            self.save(Arc::clone(picture), Export::Png);
                            view.close();
                        }
                        if !tablet && view.button("Remove from Captures").clicked() {
                            self.confirm = Some(Confirm::Remove(Arc::clone(picture)));
                            view.close();
                        }
                    });
            });
        });
        let hint = if tablet {
            "Latest frame only · Ink exports on a transparent background. Keep a snapshot on the phone before clearing."
        } else if count == CAPACITY {
            "Captures full · Save and remove a capture to receive another. Existing files are never replaced."
        } else {
            "In memory only · Save before closing. Use ← / → to browse and Delete to remove."
        };
        view.label(ui::small(t, hint));
    }

    fn codes(&mut self, view: &mut Ui, inbox: &Inbox) {
        let t = self.shell.t;
        ui::header(view, "Code reader", |_| {});
        if let Some(code) = &inbox.code {
            ui::panel(view, t, |view| {
                view.horizontal(|view| {
                    ui::badge(view, t, &code.format);
                    if ui::primary(view, t, "Copy text")
                        .on_hover_text("Copy the entire result (Ctrl+C)")
                        .clicked()
                    {
                        view.ctx().copy_text(code.text.clone());
                        self.shell.notice("Copied code text");
                    }
                });
                view.add(
                    egui::Label::new(RichText::new(&code.text).monospace())
                        .selectable(true)
                        .wrap(),
                );
            });
            view.label(ui::small(t, "Latest result only · Treat this text as untrusted. Portal never opens links or runs scanned content."));
        } else {
            ui::empty(
                view,
                t,
                PAGES[CODES].0,
                "Read a code from an image",
                "Use Codes on the phone. Frame one QR code or common linear barcode, with a clear border. The PC decodes it and returns plain text.",
            );
        }
    }

    fn controls(&mut self, view: &mut Ui, status: Option<Status>) {
        let t = self.shell.t;
        let linked = status.is_some_and(|s| matches!(s.stage, Stage::Linked { .. }));
        let mut permissions = status
            .map(|s| s.permissions)
            .unwrap_or_else(|| Permissions::locked(self.deck));
        ui::header(view, "Controls", |_| {});
        ui::panel(view, t, |view| {
            view.label(ui::section("Access for this session"));
            view.label(ui::small(
                t,
                if linked {
                    "Turn off a permission to revoke it immediately. Both reset when disconnected."
                } else {
                    "Approve a phone before enabling remote keys. Both permissions start off."
                },
            ));
            view.add_enabled_ui(linked, |view| {
                view.checkbox(&mut permissions.slides, "Presentation · Page Up and Page Down");
                view.label(ui::small(t, "Keys go to the foreground app, not a specific slideshow. Focus your presentation before use."));
                view.checkbox(&mut permissions.media, "Media deck · Use the assigned system keys below");
            });
            if let Some(state) = status
                && let Some(action) = state.last_action
            {
                view.label(ui::small(
                    t,
                    format!(
                        "Last key: {}  ·  {} sent this session",
                        action.label(),
                        state.actions
                    ),
                ));
            }
        });
        ui::panel(view, t, |view| {
            view.label(ui::section("Media layout"));
            view.label(ui::small(t, "Choose a system media key or Off. Edits apply now; save to remember them for next time."));
            view.columns(2, |columns| {
                for (index, slot) in self.deck.iter_mut().enumerate() {
                    columns[index % 2].horizontal(|view| {
                        ui::badge(view, t, &(index + 1).to_string());
                        egui::ComboBox::from_id_salt(("deck", index))
                            .width(176.)
                            .selected_text(slot.label())
                            .show_ui(view, |view| {
                                for choice in std::iter::once(Slot::Off).chain(DEFAULT_DECK) {
                                    view.selectable_value(slot, choice, choice.label());
                                }
                            });
                    });
                }
            });
            view.horizontal(|view| {
                view.add_enabled_ui(self.deck != self.saved_deck, |view| {
                    if ui::primary(view, t, "Save layout").clicked() {
                        let bytes = serde_json::to_vec(&self.deck).expect("media slot names");
                        match ui::save(&self.shell.dir.join("deck.json"), bytes) {
                            Ok(()) => {
                                self.saved_deck = self.deck;
                                self.shell.notice("Media layout saved");
                            }
                            Err(e) => self.error = Some(format!("Could not save layout: {e}")),
                        }
                    }
                });
                if view.button("Use defaults").clicked() {
                    self.deck = DEFAULT_DECK;
                }
            });
        });
        if linked && let Some(server) = &self.server {
            permissions.deck = self.deck;
            server.set_permissions(permissions);
        }
    }

    fn keyboard(&mut self, ctx: &Context, inbox: &Inbox) {
        let pressed = |mods, key| ctx.input_mut(|i| i.consume_key(mods, key));
        if pressed(Modifiers::CTRL, Key::D) {
            self.disconnect();
        }
        if self.confirm.is_some() {
            return;
        }
        for (page, key) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5]
            .into_iter()
            .enumerate()
        {
            if pressed(Modifiers::CTRL, key) {
                self.page = page;
            }
        }
        match self.page {
            CONNECT if pressed(Modifiers::CTRL, Key::R) => self.refresh(),
            CAPTURES | TABLET => {
                if self.page == CAPTURES {
                    if pressed(Modifiers::NONE, Key::ArrowLeft) {
                        self.index = self.index.saturating_sub(1);
                    }
                    if pressed(Modifiers::NONE, Key::ArrowRight) {
                        self.index = (self.index + 1).min(inbox.captures.len().saturating_sub(1));
                    }
                }
                let selected = if self.page == TABLET {
                    inbox.tablet.as_ref()
                } else {
                    inbox.captures.get(self.index)
                };
                if let Some(picture) = selected {
                    if pressed(Modifiers::CTRL, Key::S) {
                        self.save(Arc::clone(picture), Export::Png);
                    }
                    if self.page == CAPTURES && pressed(Modifiers::NONE, Key::Delete) {
                        self.confirm = Some(Confirm::Remove(Arc::clone(picture)));
                    }
                }
            }
            CODES if pressed(Modifiers::CTRL, Key::C) => {
                if let Some(code) = &inbox.code {
                    ctx.copy_text(code.text.clone());
                    self.shell.notice("Copied code text");
                }
            }
            _ => {}
        }
    }

    fn confirmation(&mut self, ctx: &Context) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        let t = self.shell.t;
        let (question, detail, action) = match &confirm {
            Confirm::Remove(_) => (
                "Remove this capture?",
                "The in-memory image will be discarded. Files you saved are not affected.",
                "Remove",
            ),
            Confirm::Close => (
                "Close Portal?",
                "This disconnects the phone and clears all in-memory images, live ink and code text. Save anything you need first.",
                "Close Portal",
            ),
        };
        let mut accepted = false;
        let dismissed = ui::dialog(ctx, t, question, |view| {
            view.label(detail);
            view.horizontal(|view| {
                let cancel = view.button("Cancel").clicked();
                accepted = view.button(RichText::new(action).color(t.danger)).clicked();
                cancel || accepted
            })
            .inner
        });
        if accepted {
            match confirm {
                Confirm::Remove(picture) => {
                    self.inbox
                        .lock()
                        .unwrap()
                        .captures
                        .retain(|p| !Arc::ptr_eq(p, &picture));
                    self.preview = None;
                }
                Confirm::Close => {
                    self.disconnect();
                    self.closing = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        } else if !dismissed {
            self.confirm = Some(confirm);
        }
    }
}

impl eframe::App for Portal {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        let status = self.update_session(ctx);
        let inbox = self.receive();
        if !self.closing && ctx.input(|i| i.viewport().close_requested()) {
            if self.exporting {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.shell
                    .notice("Finish or cancel the save dialog before closing.");
            } else if status.is_some()
                || !inbox.captures.is_empty()
                || inbox.tablet.is_some()
                || inbox.code.is_some()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm = Some(Confirm::Close);
            }
        }
        self.keyboard(ctx, &inbox);
        self.shell.nav(
            ctx,
            &mut self.page,
            PAGES,
            "Ctrl+1–5  Switch tool\nCtrl+D  Disconnect",
        );
        ui::body(self.shell.t).show(ctx, |view| {
            self.status_bar(view, status);
            if let Some(error) = &self.error {
                let dismissed = view
                    .horizontal(|view| {
                        let dismiss = view.small_button("Dismiss").clicked();
                        view.colored_label(self.shell.t.danger, error);
                        dismiss
                    })
                    .inner;
                if dismissed {
                    self.error = None;
                }
            }
            egui::ScrollArea::vertical()
                .id_salt(self.page)
                .auto_shrink([false, false])
                .show(view, |view| match self.page {
                    CONNECT => self.connection(view, status),
                    CAPTURES | TABLET => self.pictures(view, &inbox),
                    CODES => self.codes(view, &inbox),
                    CONTROLS => self.controls(view, status),
                    _ => unreachable!(),
                });
        });
        self.confirmation(ctx);
        self.shell.finish(ctx);
    }
}
