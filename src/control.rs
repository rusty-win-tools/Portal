use serde::{Deserialize, Serialize};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::*,
    WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Slot {
    Off,
    VolumeDown,
    Mute,
    VolumeUp,
    PreviousTrack,
    PlayPause,
    NextTrack,
}

pub type Deck = [Slot; 6];
pub const DEFAULT_DECK: Deck = [
    Slot::VolumeDown,
    Slot::Mute,
    Slot::VolumeUp,
    Slot::PreviousTrack,
    Slot::PlayPause,
    Slot::NextTrack,
];

impl Slot {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::VolumeDown => "Volume down",
            Self::Mute => "Mute",
            Self::VolumeUp => "Volume up",
            Self::PreviousTrack => "Previous track",
            Self::PlayPause => "Play / pause",
            Self::NextTrack => "Next track",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Back,
    Forward,
    Media(Slot),
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Back => "Previous slide",
            Self::Forward => "Next slide",
            Self::Media(slot) => slot.label(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Permissions {
    pub slides: bool,
    pub media: bool,
    pub deck: Deck,
}

impl Permissions {
    pub fn locked(deck: Deck) -> Self {
        Self {
            slides: false,
            media: false,
            deck,
        }
    }

    pub fn resolve(self, path: &str) -> Option<Action> {
        match path {
            "/previous" if self.slides => Some(Action::Back),
            "/next" if self.slides => Some(Action::Forward),
            _ if self.media => {
                let [digit @ b'0'..=b'5'] = *path.strip_prefix("/deck/")?.as_bytes() else {
                    return None;
                };
                let slot = self.deck[usize::from(digit - b'0')];
                (slot != Slot::Off).then_some(Action::Media(slot))
            }
            _ => None,
        }
    }
}

pub fn send(action: Action) -> Result<(), &'static str> {
    let key = match action {
        Action::Back => VK_PRIOR,
        Action::Forward => VK_NEXT,
        Action::Media(slot) => match slot {
            Slot::Off => return Err("This slot is off."),
            Slot::VolumeDown => VK_VOLUME_DOWN,
            Slot::Mute => VK_VOLUME_MUTE,
            Slot::VolumeUp => VK_VOLUME_UP,
            Slot::PreviousTrack => VK_MEDIA_PREV_TRACK,
            Slot::PlayPause => VK_MEDIA_PLAY_PAUSE,
            Slot::NextTrack => VK_MEDIA_NEXT_TRACK,
        },
    };
    let event = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: KEYEVENTF_EXTENDEDKEY | flags,
                ..Default::default()
            },
        },
    };
    let pair = [event(0), event(KEYEVENTF_KEYUP)];
    // Do not turn a single allowed key into a shortcut via a held modifier.
    unsafe {
        if [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, key]
            .into_iter()
            .any(|k| GetAsyncKeyState(i32::from(k)) < 0)
        {
            return Err("Release the PC keyboard modifiers and try again.");
        }
        if !matches!(action, Action::Media(_)) {
            let mut pid = 0;
            GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
            if pid == 0 || pid == std::process::id() {
                return Err("Bring your presentation to the front on the PC.");
            }
        }
        if SendInput(2, pair.as_ptr(), size_of::<INPUT>() as i32) != 2 {
            return Err("Windows did not accept the key. Check the foreground app.");
        }
    }
    Ok(())
}
