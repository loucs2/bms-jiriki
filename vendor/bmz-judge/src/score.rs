use bmz_chart::model::{LongNoteMode, PlayableChart};
use bmz_core::lane::{LANE_COUNT, Lane};

pub fn scored_note_count(chart: &PlayableChart) -> u32 {
    scored_note_count_excluding_lanes(chart, &[false; LANE_COUNT])
}
pub fn scored_note_count_excluding_lanes(
    chart: &PlayableChart,
    excluded_lanes: &[bool; LANE_COUNT],
) -> u32 {
    let base_notes = if excluded_lanes.iter().any(|excluded| *excluded) {
        // Battle presentation charts can contain display-only opponent notes
        // whose relationship to `total_notes` differs by construction path.
        // Count the included resolved notes directly only when lanes are
        // actually excluded.
        chart
            .metadata
            .key_mode
            .active_lanes()
            .iter()
            .copied()
            .filter(|lane| !excluded_lanes[lane.index()])
            .map(|lane| scored_heads_in_lane(chart, lane))
            .sum()
    } else {
        // `total_notes` is the authoritative semantic count for an ordinary
        // resolved chart, including callers that do not retain every note.
        chart.total_notes
    };
    let long_ends = scored_long_end_lanes(chart).filter(|lane| !excluded_lanes[lane.index()]);
    base_notes.saturating_add(long_ends.count() as u32)
}
fn scored_heads_in_lane(chart: &PlayableChart, lane: Lane) -> u32 {
    chart
        .notes_for_lane(lane)
        .iter()
        .filter(|note| note.kind.is_scored_head() && !chart.is_free_zone_inner(note.id))
        .count() as u32
}
fn scored_long_end_lanes(chart: &PlayableChart) -> impl Iterator<Item = Lane> + '_ {
    chart.long_notes.iter().filter_map(|pair| {
        let mode = pair.mode.unwrap_or(chart.metadata.long_note_mode);
        (matches!(mode, LongNoteMode::Cn | LongNoteMode::Hcn)
            && !chart.is_dummy_long(pair)
            && !chart.is_free_zone_inner(pair.start_note_id))
        .then_some(pair.lane)
    })
}
