//! The judge and the lane arrangement of BMZ Player (GPL-3.0-only), without its audio, input and
//! screens, plus [`play`], which runs a recorded play through them.
#![allow(dead_code)]

pub mod arrange;
pub mod judge;
pub mod play;
pub mod rule;
mod score;

/// From `bmz-audio/src/clock.rs`, whose crate is not used here.
const fn clamp_playback_rate_percent(rate: u16) -> u16 {
    if rate < 25 {
        25
    } else if rate > 300 {
        300
    } else {
        rate
    }
}
