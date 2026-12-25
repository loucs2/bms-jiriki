//! Runs a recorded play through the judge, the way BMZ's own replay does (see
//! `bmz-gameplay/src/session`), but without gauge, sound or drawing.

use std::sync::Arc;

use bmz_chart::model::{ChartSourceFormat, JudgeRankKind, LongNoteMode, PlayableChart};
use bmz_core::input::{InputEvent, InputSource};
use bmz_core::replay::ReplayEvent;
use bmz_core::time::TimeUs;

use crate::judge::engine::{ChartIndex, JudgeEngine};
use crate::judge::model::{JudgeAlgorithm, JudgeWindows, JudgementEvent};
use crate::judge::window::{
    self, JudgeWindowRates, judge_percent_at_time_for_keymode, loaded_judge_percent,
};
use crate::rule::RuleMode;

/// The regular scoring step of a replay.
const STEP_US: i64 = 1_000;

pub struct Rules {
    pub rule: RuleMode,
    pub algorithm: JudgeAlgorithm,
    /// Windows written into the recording; the rule's own ones when absent.
    pub windows: Option<JudgeWindows>,
    pub rates: JudgeWindowRates,
    pub judge_revision: u32,
    /// Chart time of the last scoring update. `None` runs to the end of the chart.
    pub ends_at: Option<TimeUs>,
}

/// Makes the long notes of `chart` follow the recorded policy name.
pub fn apply_ln_policy(chart: &mut PlayableChart, policy: &str) -> bool {
    let (mode, force) = match policy {
        "AutoLn" | "" => (LongNoteMode::Ln, false),
        "AutoCn" => (LongNoteMode::Cn, false),
        "AutoHcn" => (LongNoteMode::Hcn, false),
        "ForceLn" => (LongNoteMode::Ln, true),
        "ForceCn" => (LongNoteMode::Cn, true),
        "ForceHcn" => (LongNoteMode::Hcn, true),
        "ForceHln" => (LongNoteMode::Hln, true),
        _ => return false,
    };
    chart.metadata.long_note_mode = mode;
    if force {
        for pair in &mut chart.long_notes {
            pair.mode = Some(mode);
        }
    }
    true
}

/// Every judgement of the play, in the order it was given.
pub fn run(chart: &Arc<PlayableChart>, events: &[ReplayEvent], rules: &Rules) -> Vec<JudgementEvent> {
    let key_mode = chart.metadata.key_mode;
    let index = Arc::new(ChartIndex::new(Arc::clone(chart)));
    let timing = Arc::clone(index.timing_map());
    let base = rules
        .windows
        .unwrap_or_else(|| window::judge_windows_for_keymode_and_rule_mode(key_mode, rules.rule));
    let windows_at = |now: TimeUs| {
        let percent = judge_percent(chart, now, rules);
        rules.rates.for_rank(base, percent, rules.rule, key_mode)
    };
    let mut judge = JudgeEngine::new_with_window_set_algorithm_and_keymode(
        windows_at(TimeUs(0)),
        rules.rule,
        rules.algorithm,
        key_mode,
    )
    .with_shared_chart_index(index);
    judge.core.window_rates = rules.rates;

    let mut result = Vec::new();
    let misses = |judge: &mut JudgeEngine, now: TimeUs, result: &mut Vec<JudgementEvent>| {
        judge.set_ranked_window_set(
            base,
            judge_percent(chart, now, rules),
            rules.rule,
            key_mode,
            100,
        );
        let judge_time = timing.reflected_judge_time(now);
        result.extend(judge.process_misses_at(chart, now, |_| judge_time, false).events);
    };

    let end = rules.ends_at.unwrap_or(TimeUs(chart.end_time.0 + 2_000_000));
    let mut order: Vec<&ReplayEvent> = events.iter().collect();
    order.sort_by_key(|e| (e.delivery_time(), e.applied_after.is_some()));
    let mut order = order.into_iter().peekable();
    let mut tick = TimeUs(0);
    loop {
        // A regular step handles the inputs due by then first, each after its own misses.
        let until = tick.min(end);
        while let Some(event) = order.next_if(|e| e.delivery_time() <= until) {
            let before = event.applied_after.unwrap_or(TimeUs(event.time.0 - 1));
            misses(&mut judge, before, &mut result);
            judge.set_ranked_window_set(
                base,
                judge_percent(chart, event.time, rules),
                rules.rule,
                key_mode,
                100,
            );
            let input = InputEvent {
                lane: event.lane,
                kind: event.kind,
                time: event.time,
                source: InputSource::Replay,
                device_kind: event.device_kind,
                scratch_direction: event.scratch_direction,
            };
            let at = timing.reflected_judge_time(event.time);
            result.extend(judge.process_input_at(chart, input, at, false).events);
        }
        misses(&mut judge, until, &mut result);
        if until == end {
            return result;
        }
        tick.0 += STEP_US;
    }
}

fn judge_percent(chart: &PlayableChart, now: TimeUs, rules: &Rules) -> i32 {
    // Recordings before revisions 6 and 7 read the rank of the chart in older ways.
    let old_headers = rules.judge_revision < 7;
    let mut rank = if old_headers {
        chart.metadata.legacy_judge_rank_spec
    } else {
        chart.metadata.judge_rank_spec
    };
    if rules.judge_revision < 6
        && chart.metadata.source_format == ChartSourceFormat::Bmson
        && let Some(spec) = &mut rank
        && spec.kind == JudgeRankKind::BmsRank
    {
        spec.kind = JudgeRankKind::BmsonJudgeRank;
    }
    let percent = judge_percent_at_time_for_keymode(
        rank,
        &chart.judge_rank_events,
        now,
        chart.metadata.key_mode,
        rules.rule,
    );
    if old_headers { percent } else { loaded_judge_percent(percent, rules.rule) }
}
