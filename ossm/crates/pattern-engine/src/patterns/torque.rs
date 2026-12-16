use embedded_hal_async::delay::DelayNs;

use crate::pattern::{Pattern, PatternCtx};

pub struct Torque;

impl Pattern for Torque {
    const NAME: &'static str = "Torque";
    const DESCRIPTION: &'static str = "Same as simple. Sensation controls the torque applied.";

    async fn run(&mut self, ctx: &mut PatternCtx<'_, impl DelayNs>) -> Result<(), ossm::Cancelled> {
        loop {
            ctx.motion().position(1.0).torque_from_sensation().send().await?;
            ctx.motion().position(0.0).torque_from_sensation().send().await?;
        }
    }
}
