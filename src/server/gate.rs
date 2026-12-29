use super::*;
use subtle::ConstantTimeEq;

const INVITATION: Duration = Duration::from_secs(120);
const SESSION: Duration = Duration::from_secs(30 * 60);
const IDLE: Duration = Duration::from_secs(150);

pub(super) fn secret() -> Result<String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("Windows randomness unavailable."))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Stage {
    Inviting,
    Waiting { peer: Ipv4Addr, check: u32 },
    Linked { peer: Ipv4Addr },
    Closed(&'static str),
}

#[derive(Clone, Copy)]
pub struct Status {
    pub stage: Stage,
    pub seconds: u64,
    pub silence: u64,
    pub permissions: Permissions,
    pub last_action: Option<Action>,
    pub actions: u32,
}

pub(super) struct Gate {
    stage: Stage,
    token: String,
    expires: Instant,
    seen: Instant,
    permissions: Permissions,
    last_key: Option<Instant>,
    last_photo: Option<Instant>,
    last_ink: Option<Instant>,
    last_action: Option<Action>,
    actions: u32,
}

impl Gate {
    pub fn new(token: String, deck: Deck, now: Instant) -> Self {
        Self {
            stage: Stage::Inviting,
            token,
            expires: now + INVITATION,
            seen: now,
            permissions: Permissions::locked(deck),
            last_key: None,
            last_photo: None,
            last_ink: None,
            last_action: None,
            actions: 0,
        }
    }

    pub fn close(&mut self, reason: &'static str) {
        if !matches!(self.stage, Stage::Closed(_)) {
            self.stage = Stage::Closed(reason);
            self.token.clear();
            self.permissions = Permissions::locked(self.permissions.deck);
        }
    }

    pub fn status(&mut self, now: Instant) -> Status {
        let silence = now.saturating_duration_since(self.seen);
        let linked = matches!(self.stage, Stage::Linked { .. });
        if now >= self.expires {
            self.close(if linked {
                "Session expired. Start again for a fresh QR code."
            } else {
                "Invitation expired. Start again for a fresh QR code."
            });
        } else if linked && silence >= IDLE {
            self.close("Disconnected after 2½ minutes without contact.");
        }
        Status {
            stage: self.stage,
            seconds: self
                .expires
                .saturating_duration_since(now)
                .as_secs_f32()
                .ceil() as u64,
            silence: silence.as_secs(),
            permissions: self.permissions,
            last_action: self.last_action,
            actions: self.actions,
        }
    }

    fn matches(&self, token: &str) -> bool {
        self.token.as_bytes().ct_eq(token.as_bytes()).into()
    }

    pub fn pair(&mut self, peer: Ipv4Addr, token: &str, now: Instant) -> Result<(String, u32)> {
        ensure!(
            self.status(now).stage == Stage::Inviting && self.matches(token),
            "Expired link."
        );
        let mut bytes = [0; 4];
        getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("No random data."))?;
        let check = u32::from_be_bytes(bytes) % 1_000_000;
        self.token = secret()?;
        self.stage = Stage::Waiting { peer, check };
        self.seen = now;
        Ok((self.token.clone(), check))
    }

    pub fn approve(&mut self, now: Instant) {
        if let Stage::Waiting { peer, .. } = self.status(now).stage {
            self.stage = Stage::Linked { peer };
            self.expires = now + SESSION;
            self.seen = now;
        }
    }

    pub fn authenticate(&mut self, peer: Ipv4Addr, token: &str, now: Instant) -> Option<Stage> {
        let stage = self.status(now).stage;
        let expected = match stage {
            Stage::Waiting { peer, .. } | Stage::Linked { peer } => peer,
            _ => return None,
        };
        if peer != expected || !self.matches(token) {
            return None;
        }
        self.seen = now;
        Some(stage)
    }

    pub fn permissions(&mut self, settings: Permissions) {
        if matches!(self.stage, Stage::Linked { .. }) {
            self.permissions = settings;
        }
    }

    pub fn admit_upload(&mut self, kind: Kind, now: Instant) -> bool {
        if kind == Kind::Ink {
            allow(&mut self.last_ink, now, 70)
        } else {
            allow(&mut self.last_photo, now, 350)
        }
    }

    pub fn control(&mut self, path: &str, send: SendKey, now: Instant) -> Reply {
        let Some(action) = self.permissions.resolve(path) else {
            return error(403, "This control is disabled on the PC.");
        };
        if !allow(&mut self.last_key, now, 250) {
            return error(429, "Give the previous key a moment.");
        }
        if let Err(message) = send(action) {
            return error(409, message);
        }
        self.last_action = Some(action);
        self.actions += 1;
        ok(json!({"action": action.label()}))
    }
}

fn allow(last: &mut Option<Instant>, now: Instant, millis: u64) -> bool {
    if last.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(millis)) {
        return false;
    }
    *last = Some(now);
    true
}
