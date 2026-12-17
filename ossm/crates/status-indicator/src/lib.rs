#![no_std]

//! Immediate indicator capabilities, steady status policy, diagnostic blink
//! codes, and portable runtime.

#[cfg(test)]
extern crate std;

use core::fmt::Debug;
pub use smart_leds::RGB8;

mod smartled;
pub use smartled::SmartLed;

pub mod hints;

#[cfg(feature = "runtime")]
pub mod diagnostic;
#[cfg(feature = "runtime")]
pub mod policy;
#[cfg(feature = "runtime")]
pub mod runtime;

/// Brightness applied uniformly to normal colors and panic red. Set
/// `OSSM_LED_BRIGHTNESS` (1 to 255) at build time to dim the LED.
pub const MAX_BRIGHTNESS: u8 = parse_brightness(option_env!("OSSM_LED_BRIGHTNESS"));
pub const PANIC_COLOR: RGB8 = RGB8::new(MAX_BRIGHTNESS, 0, 0);

/// Immediate on/off output. Turning off preserves the selected color, if any.
pub trait Indicator {
    type Error: Debug;

    fn set_on(&mut self, on: bool) -> Result<(), Self::Error>;
}

/// Color capability for indicators that remember their color while off.
pub trait ColorIndicator: Indicator {
    /// Apply immediately when on; otherwise remember without lighting up.
    fn set_color(&mut self, color: RGB8) -> Result<(), Self::Error>;
}

/// `1..=255`; anything else (missing, empty, 0, too large, not a number)
/// means full brightness, so a typo never turns the LED off.
const fn parse_brightness(value: Option<&str>) -> u8 {
    let bytes = match value {
        Some(text) => text.as_bytes(),
        None => return 255,
    };
    if bytes.is_empty() {
        return 255;
    }
    let mut level: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let digit = bytes[i];
        if !digit.is_ascii_digit() || level > 255 {
            return 255;
        }
        level = level * 10 + (digit - b'0') as u32;
        i += 1;
    }
    if level == 0 || level > 255 {
        255
    } else {
        level as u8
    }
}

#[cfg(test)]
mod tests {
    use super::parse_brightness;

    #[test]
    fn brightness_defaults_to_full() {
        assert_eq!(parse_brightness(None), 255);
        assert_eq!(parse_brightness(Some("")), 255);
        assert_eq!(parse_brightness(Some("0")), 255);
        assert_eq!(parse_brightness(Some("256")), 255);
        assert_eq!(parse_brightness(Some("99999999999")), 255);
        assert_eq!(parse_brightness(Some("-5")), 255);
        assert_eq!(parse_brightness(Some("half")), 255);
    }

    #[test]
    fn brightness_accepts_levels() {
        assert_eq!(parse_brightness(Some("1")), 1);
        assert_eq!(parse_brightness(Some("64")), 64);
        assert_eq!(parse_brightness(Some("255")), 255);
    }
}
