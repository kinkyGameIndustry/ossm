//! Status policy, independent of indicator hardware and scheduling.
//!
//! The machine status picks the color. Network [`Hints`] only add short
//! blips of another color while the machine stands still, or make the LED
//! breathe while an app is in control; they never change the color of an
//! active state. Faults are shown by the runtime before this policy runs.
//! Keep the README's "Status LED colors" table in sync.

use crate::hints::{Hints, Link};
use crate::{ColorIndicator, RGB8};
use ossm::MotionPhase;
use pattern_engine::EnginePhase;
use smart_leds::brightness;

pub const POLL_INTERVAL_MS: u64 = 50;
pub use crate::MAX_BRIGHTNESS;

pub const BLUE: RGB8 = RGB8::new(0, 0, 255);
pub const DIM_WHITE: RGB8 = RGB8::new(10, 10, 10);
pub const GREEN: RGB8 = RGB8::new(0, 255, 0);
pub const ORANGE: RGB8 = RGB8::new(255, 80, 0);
pub const PURPLE: RGB8 = RGB8::new(128, 0, 255);
pub const YELLOW: RGB8 = RGB8::new(255, 255, 0);
/// WiFi hints.
pub const CYAN: RGB8 = RGB8::new(0, 255, 255);
/// The WiFi setup window.
pub const WHITE: RGB8 = RGB8::new(255, 255, 255);

/// One blip of a hint color, and the gap before the next one in a group.
pub const BLIP_MS: u64 = 120;
pub const BLIP_GAP_MS: u64 = 180;
/// WiFi connecting: one cyan blip every second.
pub const CONNECTING_PERIOD_MS: u64 = 1000;
/// Home WiFi unavailable: two cyan blips every three seconds.
pub const UNAVAILABLE_PERIOD_MS: u64 = 3000;
/// WiFi setup window open: one white blip every two seconds.
pub const SETUP_PERIOD_MS: u64 = 2000;
/// Steady cyan this long when the WiFi has just connected.
pub const CONNECTED_FLASH_MS: u64 = 1000;
/// App in control: the LED breathes between this fraction of 255 and full.
pub const BREATHE_PERIOD_MS: u64 = 2000;
pub const BREATHE_FLOOR: u8 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Booting,
    Idle,
    Homing,
    Stopping,
    Playing,
    Paused,
    Ready,
}

/// Apply the shared brightness level without changing the palette's hues.
pub fn color(status: Status) -> RGB8 {
    dim(match status {
        Status::Booting => DIM_WHITE,
        Status::Idle => BLUE,
        Status::Homing => PURPLE,
        Status::Stopping => ORANGE,
        Status::Playing | Status::Ready => GREEN,
        Status::Paused => YELLOW,
    })
}

fn dim(rgb: RGB8) -> RGB8 {
    brightness([rgb].into_iter(), MAX_BRIGHTNESS)
        .next()
        .unwrap()
}

/// Resolve independently sampled observers in priority order. Engine playing
/// covers pattern delays and zero-speed holds even when motion is stationary.
pub fn select(engine: EnginePhase, motion: MotionPhase) -> Status {
    match (engine, motion) {
        (EnginePhase::Homing, _) => Status::Homing,
        (_, MotionPhase::Disabled | MotionPhase::Enabled) => Status::Idle,
        (_, MotionPhase::Stopping) => Status::Stopping,
        (_, MotionPhase::Moving) | (EnginePhase::Playing(_), _) => Status::Playing,
        (EnginePhase::Paused(_), _) | (_, MotionPhase::Paused) => Status::Paused,
        // Manual control holding a position looks like ready, moving like playing
        (EnginePhase::Ready | EnginePhase::Manual, _) => Status::Ready,
        (EnginePhase::Idle, MotionPhase::Ready) => Status::Idle,
    }
}

/// States in which the machine stands still, so hints may briefly take over
/// the LED. Homing, stopping and playing always show their own color.
fn is_calm(status: Status) -> bool {
    matches!(status, Status::Idle | Status::Ready | Status::Paused)
}

/// Whether `now` falls in one of `count` blips at the start of each period.
fn in_blip(now_ms: u64, period_ms: u64, count: u64) -> bool {
    let t = now_ms % period_ms;
    let slot = BLIP_MS + BLIP_GAP_MS;
    t < slot * count && t % slot < BLIP_MS
}

/// Scale a color between [`BREATHE_FLOOR`] and full along a triangle wave,
/// keeping its hue.
fn breathe(rgb: RGB8, now_ms: u64) -> RGB8 {
    let half = BREATHE_PERIOD_MS / 2;
    let t = now_ms % BREATHE_PERIOD_MS;
    let rising = if t < half { t } else { BREATHE_PERIOD_MS - t };
    let floor = BREATHE_FLOOR as u64;
    let level = floor + (255 - floor) * rising / half;
    let scale = |c: u8| (c as u64 * level / 255) as u8;
    RGB8::new(scale(rgb.r), scale(rgb.g), scale(rgb.b))
}

/// Combines the machine status with network hints over time. Keeps the one
/// piece of state the policy needs: when the WiFi last connected.
#[derive(Debug, Default)]
pub struct Lights {
    last_link: Link,
    flash_until_ms: Option<u64>,
}

impl Lights {
    pub const fn new() -> Self {
        Self {
            last_link: Link::Off,
            flash_until_ms: None,
        }
    }

    /// The color to show at `now_ms` (any monotonic millisecond clock).
    /// Without hints this is exactly [`color`] of `status`.
    pub fn frame(&mut self, status: Status, hints: Hints, now_ms: u64) -> RGB8 {
        if hints.link == Link::Connected && self.last_link != Link::Connected {
            self.flash_until_ms = Some(now_ms + CONNECTED_FLASH_MS);
        }
        if hints.link != Link::Connected {
            self.flash_until_ms = None;
        }
        self.last_link = hints.link;

        if status == Status::Booting {
            return color(status);
        }

        if is_calm(status) {
            let flashing = self.flash_until_ms.is_some_and(|until| now_ms < until);
            let blip = if flashing {
                Some(CYAN)
            } else {
                match hints.link {
                    Link::Connecting if in_blip(now_ms, CONNECTING_PERIOD_MS, 1) => Some(CYAN),
                    Link::Unavailable if in_blip(now_ms, UNAVAILABLE_PERIOD_MS, 2) => Some(CYAN),
                    // The WiFi hints above own their periods' quiet time too,
                    // so their rhythm stays readable.
                    Link::Connecting | Link::Unavailable => None,
                    Link::Off | Link::Connected => {
                        (hints.setup_open && in_blip(now_ms, SETUP_PERIOD_MS, 1)).then_some(WHITE)
                    }
                }
            };
            if let Some(rgb) = blip {
                return dim(rgb);
            }
        }

        let base = color(status);
        if hints.app_control {
            breathe(base, now_ms)
        } else {
            base
        }
    }
}

/// Applies changed colors and explicitly turns on an initially-off indicator.
/// The caller schedules retries: errors never mark output as applied.
pub struct Output<I> {
    indicator: I,
    applied: Option<RGB8>,
    on: bool,
}

impl<I: ColorIndicator> Output<I> {
    pub fn new(indicator: I) -> Self {
        Self {
            indicator,
            applied: None,
            on: false,
        }
    }

    /// Release the indicator, for example to show a diagnostic code.
    pub fn into_inner(self) -> I {
        self.indicator
    }

    pub fn apply(&mut self, status: Status) -> Result<(), I::Error> {
        self.apply_color(color(status))
    }

    /// Like [`Self::apply`], for a color from [`Lights::frame`].
    pub fn apply_color(&mut self, desired: RGB8) -> Result<(), I::Error> {
        if self.applied == Some(desired) {
            return Ok(());
        }
        // A failed write may change physical output, even if the next request
        // returns to the previous color.
        self.applied = None;
        self.indicator.set_color(desired)?;
        if !self.on {
            self.indicator.set_on(true)?;
            self.on = true;
        }
        self.applied = Some(desired);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    const ALL: [Status; 7] = [
        Status::Booting,
        Status::Idle,
        Status::Homing,
        Status::Stopping,
        Status::Playing,
        Status::Paused,
        Status::Ready,
    ];
    const ACTIVE: [Status; 3] = [Status::Homing, Status::Stopping, Status::Playing];
    const CALM: [Status; 3] = [Status::Idle, Status::Ready, Status::Paused];

    fn hints(link: Link, setup_open: bool, app_control: bool) -> Hints {
        Hints {
            link,
            setup_open,
            app_control,
        }
    }

    fn all_hints() -> impl Iterator<Item = Hints> {
        [
            Link::Off,
            Link::Connecting,
            Link::Connected,
            Link::Unavailable,
        ]
        .into_iter()
        .flat_map(|link| {
            [false, true].into_iter().flat_map(move |setup| {
                [false, true]
                    .into_iter()
                    .map(move |app| hints(link, setup, app))
            })
        })
    }

    /// Sample a frame every poll interval for `ms` milliseconds.
    fn frames(lights: &mut Lights, status: Status, hints: Hints, from: u64, ms: u64) -> Vec<RGB8> {
        (from..from + ms)
            .step_by(POLL_INTERVAL_MS as usize)
            .map(|t| lights.frame(status, hints, t))
            .collect()
    }

    /// Same hue: the color is a scaled copy of `base`.
    fn same_hue(rgb: RGB8, base: RGB8) -> bool {
        // Proportional channels, allowing for integer rounding
        let close = |x: u32, y: u32| x.abs_diff(y) <= 255;
        close(rgb.r as u32 * base.g as u32, rgb.g as u32 * base.r as u32)
            && close(rgb.g as u32 * base.b as u32, rgb.b as u32 * base.g as u32)
            && close(rgb.r as u32 * base.b as u32, rgb.b as u32 * base.r as u32)
            && (rgb.r == 0) == (base.r == 0)
            && (rgb.g == 0) == (base.g == 0)
            && (rgb.b == 0) == (base.b == 0)
    }

    #[test]
    fn without_hints_the_led_shows_the_status_color() {
        for status in ALL {
            let mut lights = Lights::new();
            for rgb in frames(&mut lights, status, Hints::NONE, 0, 10_000) {
                assert_eq!(rgb, color(status), "{status:?}");
            }
        }
    }

    #[test]
    fn existing_colors_keep_their_meaning() {
        assert_eq!(color(Status::Booting), dim(DIM_WHITE));
        assert_eq!(color(Status::Idle), dim(BLUE));
        assert_eq!(color(Status::Homing), dim(PURPLE));
        assert_eq!(color(Status::Stopping), dim(ORANGE));
        assert_eq!(color(Status::Playing), dim(GREEN));
        assert_eq!(color(Status::Ready), dim(GREEN));
        assert_eq!(color(Status::Paused), dim(YELLOW));
    }

    #[test]
    fn hint_colors_are_new_colors() {
        for status in ALL {
            assert_ne!(color(status), dim(CYAN));
            assert_ne!(color(status), dim(WHITE));
        }
        assert_ne!(CYAN, crate::PANIC_COLOR);
        assert_ne!(WHITE, crate::PANIC_COLOR);
    }

    #[test]
    fn active_states_never_show_hint_colors() {
        for status in ACTIVE {
            for hints in all_hints() {
                let mut lights = Lights::new();
                for rgb in frames(&mut lights, status, hints, 0, 10_000) {
                    assert!(
                        same_hue(rgb, color(status)),
                        "{status:?} {hints:?}: {rgb:?}"
                    );
                    if !hints.app_control {
                        assert_eq!(rgb, color(status), "{status:?} {hints:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn booting_ignores_hints() {
        for hints in all_hints() {
            let mut lights = Lights::new();
            for rgb in frames(&mut lights, Status::Booting, hints, 0, 5_000) {
                assert_eq!(rgb, color(Status::Booting));
            }
        }
    }

    #[test]
    fn hint_colors_never_look_like_red() {
        for status in ALL {
            for hints in all_hints() {
                let mut lights = Lights::new();
                for rgb in frames(&mut lights, status, hints, 0, 6_000) {
                    let red_only = rgb.r > 0 && rgb.g == 0 && rgb.b == 0;
                    assert!(!red_only, "{status:?} {hints:?}: {rgb:?}");
                }
            }
        }
    }

    #[test]
    fn connecting_blips_cyan_once_a_second() {
        let h = hints(Link::Connecting, false, false);
        for status in CALM {
            let mut lights = Lights::new();
            for second in 0..5 {
                let t = second * 1000;
                assert_eq!(lights.frame(status, h, t), dim(CYAN));
                assert_eq!(lights.frame(status, h, t + BLIP_MS - 1), dim(CYAN));
                assert_eq!(lights.frame(status, h, t + BLIP_MS), color(status));
                assert_eq!(lights.frame(status, h, t + 500), color(status));
            }
        }
    }

    #[test]
    fn unavailable_blips_cyan_twice_every_three_seconds() {
        let h = hints(Link::Unavailable, false, false);
        let mut lights = Lights::new();
        let cyan: Vec<u64> = (0..UNAVAILABLE_PERIOD_MS)
            .step_by(10)
            .filter(|&t| lights.frame(Status::Idle, h, t) == dim(CYAN))
            .collect();
        let slot = BLIP_MS + BLIP_GAP_MS;
        let expected: Vec<u64> = (0..BLIP_MS)
            .step_by(10)
            .chain((slot..slot + BLIP_MS).step_by(10))
            .collect();
        assert_eq!(cyan, expected);
    }

    #[test]
    fn connected_flashes_cyan_once() {
        let mut lights = Lights::new();
        let idle = Status::Idle;
        assert_eq!(
            lights.frame(idle, hints(Link::Connecting, false, false), 4_500),
            color(idle)
        );
        let connected = hints(Link::Connected, false, false);
        for rgb in frames(&mut lights, idle, connected, 5_000, CONNECTED_FLASH_MS) {
            assert_eq!(rgb, dim(CYAN));
        }
        for rgb in frames(
            &mut lights,
            idle,
            connected,
            5_000 + CONNECTED_FLASH_MS,
            20_000,
        ) {
            assert_eq!(rgb, color(idle));
        }

        // A reconnect flashes again
        lights.frame(idle, hints(Link::Connecting, false, false), 30_500);
        assert_eq!(lights.frame(idle, connected, 31_000), dim(CYAN));
        assert_eq!(
            lights.frame(idle, connected, 31_000 + CONNECTED_FLASH_MS),
            color(idle)
        );
    }

    #[test]
    fn connected_while_moving_does_not_flash_later() {
        let mut lights = Lights::new();
        let connected = hints(Link::Connected, false, false);
        for rgb in frames(&mut lights, Status::Playing, connected, 0, 3_000) {
            assert_eq!(rgb, color(Status::Playing));
        }
        for rgb in frames(&mut lights, Status::Idle, connected, 3_000, 5_000) {
            assert_eq!(rgb, color(Status::Idle));
        }
    }

    #[test]
    fn setup_window_blips_white_every_two_seconds() {
        for link in [Link::Off, Link::Connected] {
            let h = hints(link, true, false);
            let mut lights = Lights::new();
            // Past a possible connected flash
            let start = 10_000;
            lights.frame(Status::Idle, h, start - CONNECTED_FLASH_MS);
            for period in 0..3 {
                let t = start + period * SETUP_PERIOD_MS;
                assert_eq!(lights.frame(Status::Idle, h, t), dim(WHITE), "{link:?}");
                assert_eq!(
                    lights.frame(Status::Idle, h, t + BLIP_MS),
                    color(Status::Idle)
                );
                assert_eq!(lights.frame(Status::Idle, h, t + 1000), color(Status::Idle));
            }
        }
    }

    #[test]
    fn wifi_trouble_wins_over_the_setup_window() {
        for link in [Link::Connecting, Link::Unavailable] {
            let mut lights = Lights::new();
            for rgb in frames(
                &mut lights,
                Status::Idle,
                hints(link, true, false),
                0,
                10_000,
            ) {
                assert_ne!(rgb, dim(WHITE), "{link:?}");
            }
        }
    }

    #[test]
    fn app_control_breathes_in_every_state_keeping_the_hue() {
        let h = hints(Link::Off, false, true);
        for status in ALL.into_iter().filter(|&s| s != Status::Booting) {
            let mut lights = Lights::new();
            let seen = frames(&mut lights, status, h, 0, BREATHE_PERIOD_MS);
            let base = color(status);
            for rgb in &seen {
                assert!(same_hue(*rgb, base), "{status:?}: {rgb:?}");
                let max = rgb.r.max(rgb.g).max(rgb.b) as u32;
                let base_max = base.r.max(base.g).max(base.b) as u32;
                assert!(
                    max * 255 >= base_max * BREATHE_FLOOR as u32 - 255,
                    "{status:?} too dark"
                );
            }
            assert!(seen.contains(&base), "{status:?} reaches full color");
            assert!(seen.iter().any(|rgb| *rgb != base), "{status:?} breathes");
        }
    }

    #[test]
    fn app_control_and_wifi_blips_combine() {
        let h = hints(Link::Connecting, false, true);
        let mut lights = Lights::new();
        assert_eq!(lights.frame(Status::Idle, h, 0), dim(CYAN));
        let between = lights.frame(Status::Idle, h, 500);
        assert!(same_hue(between, color(Status::Idle)));
    }
}
