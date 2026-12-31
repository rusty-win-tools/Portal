#[path = r"..\..\..\src\control.rs"]
mod keys;
#[path = r"..\..\..\src"]
mod classic {
    pub mod media;
    pub mod server;
}
pub use classic::{media, server};

// The classic server only needs a change signal and an RGBA thumbnail sink.
// Route those two interfaces to the native preview without a GUI dependency.
extern crate self as pulse_ui;
pub use preview as egui;

pub mod preview {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    #[derive(Clone, Default)]
    pub struct Context(pub Arc<AtomicU64>);
    impl Context {
        pub fn request_repaint(&self) {
            self.0.fetch_add(1, Ordering::Release);
        }
    }

    pub struct ColorImage {
        pub size: [usize; 2],
        pub pixels: Vec<u8>,
        #[cfg(test)]
        samples: Vec<Sample>,
    }
    impl ColorImage {
        pub fn from_rgba_unmultiplied(size: [usize; 2], pixels: &[u8]) -> Self {
            Self {
                size,
                pixels: pixels.to_owned(),
                #[cfg(test)]
                samples: pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| Sample(p[1], p[3]))
                    .collect(),
            }
        }
    }

    // Classic media checks index a thumbnail by coordinate. Keep that adapter
    // out of production, where the PNG encoder consumes contiguous bytes.
    #[cfg(test)]
    pub struct Sample(u8, u8);
    #[cfg(test)]
    impl Sample {
        pub fn g(&self) -> u8 {
            self.0
        }
        pub fn a(&self) -> u8 {
            self.1
        }
    }
    #[cfg(test)]
    impl std::ops::Index<(usize, usize)> for ColorImage {
        type Output = Sample;
        fn index(&self, (x, y): (usize, usize)) -> &Self::Output {
            assert!(x < self.size[0] && y < self.size[1]);
            &self.samples[y * self.size[0] + x]
        }
    }
}

pub mod control {
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    pub use crate::keys::{Action, DEFAULT_DECK, Deck, Permissions, Slot};

    static WINDOW_PID: AtomicU32 = AtomicU32::new(0);
    pub fn set_window_pid(pid: u32) {
        WINDOW_PID.store(pid, Ordering::Release);
    }

    // The WinUI window now runs in a different process from the server.
    pub(crate) fn send(action: Action) -> Result<(), &'static str> {
        if !matches!(action, Action::Media(_)) {
            let mut foreground = 0;
            unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut foreground) };
            let pid = WINDOW_PID.load(Ordering::Acquire);
            if pid == 0 || foreground == 0 || foreground == pid {
                return Err("Bring your presentation to the front on the PC.");
            }
        }
        crate::keys::send(action)
    }
}
