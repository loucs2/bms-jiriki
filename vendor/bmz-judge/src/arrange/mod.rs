//! Lane arrangement of BMZ Player's play session. `algorithm`, `permutation` and `rng` are BMZ's
//! files; this one holds the few types they need and the entry point for a recorded play.

use bmz_chart::model::{NoteEvent, NoteKind, PlayableChart};
use bmz_core::lane::{KeyMode, LANE_COUNT, Lane};
use bmz_core::time::TimeUs;

mod algorithm;
mod permutation;
mod rng;

use algorithm::*;
use permutation::*;
use rng::*;

const LEGACY_H_RANDOM_THRESHOLD_MS: u32 = 100;

/// BMZ draws a fresh seed here. A recorded play always has its own, so this is never reached
/// through [`apply`].
fn generate_arrange_seed() -> i64 {
    0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrangeSide {
    P1,
    P2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SRandomScheme {
    Legacy40MsV1,
    Lm120HzV1,
    NoThresholdV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrangeOption {
    Normal,
    Mirror,
    Random,
    RRandom,
    SRandom,
    Spiral,
    HRandom,
    AllScratch,
    RandomEx,
    SRandomEx,
    FRandom,
    MFRandom,
}

impl ArrangeOption {
    /// Unlike BMZ, an unknown name is not read as Normal: the analysis would blame wrong keys.
    pub fn from_name(value: &str) -> Option<Self> {
        Some(match value {
            "Normal" => Self::Normal,
            "Mirror" => Self::Mirror,
            "Random" => Self::Random,
            "RRandom" => Self::RRandom,
            "SRandom" => Self::SRandom,
            "Spiral" => Self::Spiral,
            "HRandom" => Self::HRandom,
            "AllScratch" => Self::AllScratch,
            "RandomEx" => Self::RandomEx,
            "SRandomEx" => Self::SRandomEx,
            "FRandom" => Self::FRandom,
            "MFRandom" => Self::MFRandom,
            _ => return None,
        })
    }

    pub(crate) fn is_per_note(self) -> bool {
        matches!(
            self,
            Self::SRandom | Self::Spiral | Self::HRandom | Self::AllScratch | Self::SRandomEx
        )
    }
}

/// How a recorded play arranged its chart.
pub struct Recorded<'a> {
    pub arrange: ArrangeOption,
    pub seed: Option<i64>,
    pub pattern: Option<&'a [u8]>,
    pub legacy_seed: bool,
    pub s_random_scheme: Option<&'a str>,
    pub h_random_threshold_ms: Option<u32>,
}

/// Puts the notes on the lanes they were played on. `Err` names what is missing.
pub fn apply(chart: &mut PlayableChart, play: &Recorded) -> Result<(), &'static str> {
    let mode = chart.metadata.key_mode;
    if play.arrange == ArrangeOption::Normal {
        return Ok(());
    }
    if !play.arrange.is_per_note() {
        let perm = match play.pattern {
            Some(pattern) => checked_lane_pattern(mode, pattern),
            None => fixed_side_permutation(
                mode,
                ArrangeSide::P1,
                play.arrange,
                play.seed,
                play.legacy_seed,
            ),
        };
        apply_lane_permutation(chart, &perm.ok_or("lane pattern")?);
        return Ok(());
    }
    let scheme = match play.s_random_scheme {
        Some("lm_120hz_v1") => SRandomScheme::Lm120HzV1,
        Some("no_threshold_v1") => SRandomScheme::NoThresholdV1,
        Some("legacy_40ms_v1") | Some("") | None => SRandomScheme::Legacy40MsV1,
        Some(_) => return Err("S-RANDOM scheme"),
    };
    apply_note_arrange(
        chart,
        play.arrange,
        play.seed.ok_or("arrange seed")?,
        play.legacy_seed,
        scheme,
        play.h_random_threshold_ms,
    );
    Ok(())
}

fn arrange_requires_scratch(arrange: ArrangeOption) -> bool {
    matches!(
        arrange,
        ArrangeOption::AllScratch | ArrangeOption::RandomEx | ArrangeOption::SRandomEx
    )
}

fn key_mode_has_scratch(key_mode: KeyMode) -> bool {
    key_mode.active_lanes().iter().any(|&lane| lane.is_scratch_or_wheel())
}

/// `java.util.Random` 互換の 48 bit LCG。
#[derive(Debug, Clone)]
pub struct JavaRandom {
    seed: u64,
}

impl JavaRandom {
    const MULTIPLIER: u64 = 0x5DEECE66D;
    const ADDEND: u64 = 0xB;
    const MASK: u64 = (1 << 48) - 1;

    /// Java と同じ seed scrambling を行って生成器を初期化する。
    pub const fn new(seed: i64) -> Self {
        Self { seed: (seed as u64 ^ Self::MULTIPLIER) & Self::MASK }
    }

    fn next(&mut self, bits: u32) -> i32 {
        debug_assert!((1..=32).contains(&bits));
        self.seed =
            (self.seed.wrapping_mul(Self::MULTIPLIER).wrapping_add(Self::ADDEND)) & Self::MASK;
        (self.seed >> (48 - bits)) as i32
    }

    /// Java の `Random.nextInt(bound)` と同じ値を返す。
    ///
    /// `bound` は Java と同様に正数でなければならない。
    pub fn next_int_bound(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "bound must be positive");

        if (bound as u32).is_power_of_two() {
            return ((bound as i64 * self.next(31) as i64) >> 31) as i32;
        }

        loop {
            let bits = self.next(31);
            let value = bits % bound;
            // Java の `bits - value + (bound - 1) >= 0` は i32 overflow を
            // rejection の条件に使う。i64 で同じ境界を明示して判定する。
            if bits - value <= i32::MAX - (bound - 1) {
                return value;
            }
        }
    }

    /// Java の `Random.nextBoolean()` と同じ値を返す。
    pub fn next_bool(&mut self) -> bool {
        self.next(1) != 0
    }
}
