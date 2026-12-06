//! Hints that the network code gives the status LED: the WiFi link, the
//! window in which remotes may send WiFi settings, and an app in control.
//!
//! The policy in [`crate::policy::Lights`] shows them on top of the machine
//! status, never instead of it. The shared value is a single atomic byte
//! (behind the `hints` feature), so writers on any task or core never block
//! the indicator.

/// The WiFi link to the home network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    /// No home WiFi configured: remotes talk to the machine directly.
    #[default]
    Off,
    /// Joining the home WiFi or waiting for an address.
    Connecting,
    /// Joined, with an address.
    Connected,
    /// The home WiFi could not be joined; direct mode until restart.
    Unavailable,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hints {
    pub link: Link,
    /// Remotes may send WiFi settings over Bluetooth right now.
    pub setup_open: bool,
    /// A WebSocket app controls the machine and can move it.
    pub app_control: bool,
}

const LINK_MASK: u8 = 0b0011;
const SETUP_OPEN: u8 = 0b0100;
const APP_CONTROL: u8 = 0b1000;

impl Hints {
    pub const NONE: Self = Self {
        link: Link::Off,
        setup_open: false,
        app_control: false,
    };

    pub const fn pack(self) -> u8 {
        let link = match self.link {
            Link::Off => 0,
            Link::Connecting => 1,
            Link::Connected => 2,
            Link::Unavailable => 3,
        };
        link | if self.setup_open { SETUP_OPEN } else { 0 }
            | if self.app_control { APP_CONTROL } else { 0 }
    }

    pub const fn unpack(bits: u8) -> Self {
        let link = match bits & LINK_MASK {
            0 => Link::Off,
            1 => Link::Connecting,
            2 => Link::Connected,
            _ => Link::Unavailable,
        };
        Self {
            link,
            setup_open: bits & SETUP_OPEN != 0,
            app_control: bits & APP_CONTROL != 0,
        }
    }
}

#[cfg(feature = "hints")]
static HINTS: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// Publish new hints; the indicator shows them from its next poll.
#[cfg(feature = "hints")]
pub fn set(hints: Hints) {
    HINTS.store(hints.pack(), core::sync::atomic::Ordering::Relaxed);
}

/// The latest hints. Always [`Hints::NONE`] without the `hints` feature, so
/// the LED shows the machine status only.
pub fn current() -> Hints {
    #[cfg(feature = "hints")]
    {
        Hints::unpack(HINTS.load(core::sync::atomic::Ordering::Relaxed))
    }
    #[cfg(not(feature = "hints"))]
    {
        Hints::NONE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_round_trips() {
        for link in [
            Link::Off,
            Link::Connecting,
            Link::Connected,
            Link::Unavailable,
        ] {
            for setup_open in [false, true] {
                for app_control in [false, true] {
                    let hints = Hints {
                        link,
                        setup_open,
                        app_control,
                    };
                    assert_eq!(Hints::unpack(hints.pack()), hints);
                }
            }
        }
    }

    #[test]
    fn zero_is_no_hints() {
        assert_eq!(Hints::unpack(0), Hints::NONE);
        assert_eq!(Hints::default(), Hints::NONE);
    }
}
