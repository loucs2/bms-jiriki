//! 再現した1プレイから「どこで・何で・どの鍵盤でミスしたか」と「離しの遅れ」を数える。
//!
//! 「離しの遅れ」は、ふつうのノーツを押してから離すまでの長さ (ミリ秒) の中央値。
//! 見逃しに当たる長押しなどの極端な値に引っぱられないよう、平均ではなく中央値を使う。

use crate::replay::Played;
use bmz_chart::model::{NoteEvent, NoteKind, PlayableChart, TimingEventKind};
use bmz_core::ids::NoteId;
use bmz_core::input::InputKind;
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::lane::{KeyMode, Lane};
use serde::Serialize;
use std::collections::HashMap;

const MS: i64 = 1_000;
/// 同じ鍵盤がこの間隔以内で続いたら縦連 (BPM172 の8分くらいまで)
const JACK_US: i64 = 175 * MS;
/// 階段・トリルとみなす、隣のノーツとの間隔 (BPM88 の16分くらいまで)
const STREAM_US: i64 = 170 * MS;
/// 階段・トリルとみなす、続く長さ
const STREAM_LEN: usize = 4;
/// 決まった形のない連続を「乱打」とみなす長さ
const RUSH_LEN: usize = 8;
/// 皿とほぼ同時に押す鍵盤
const SCRATCH_NEAR_US: i64 = 100 * MS;
/// 速度が変わった直後
const SPEED_CHANGE_US: i64 = 1_000 * MS;
/// 混み具合を測る幅 (前後の合計)
const DENSITY_US: i64 = 1_000 * MS;
/// 「集中した場所」として見る長さ
const SPOT_US: i64 = 5_000 * MS;
const SPOT_MIN: usize = 3;
/// 曲全体のミス率の何倍なら「集中」か
const SPOT_LIFT: f64 = 1.5;
/// グラフの1本の長さの候補
const BIN_SECONDS: [i64; 7] = [1, 2, 3, 5, 10, 15, 30];
const MAX_BINS: i64 = 48;
/// 離しの長さは、次のノーツまでの間隔が近いものどうしで比べる (区切り、ミリ秒)
const GAP_EDGES_MS: [i64; 4] = [100, 140, 200, 300];
/// 前半と後半を比べるのに必要な、区切りごとの最少ノーツ数
const GAP_MIN: usize = 8;
const TENSION_MIN: usize = 60;

pub const KINDS: [&str; 10] = [
    "皿", "皿と同時の鍵盤", "縦連", "同時押し（3つ以上）", "階段", "トリル", "ロングノーツ", "密集", "速度変化の直後", "乱打",
];
pub const OTHER: &str = "まばらな配置";

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Bin {
    pub notes: u32,
    /// BAD + 見逃しPOOR + 空POOR
    pub misses: u32,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Spot {
    pub from: f64,
    pub to: f64,
    pub misses: u32,
    pub notes: u32,
    pub kinds: Vec<&'static str>,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Kind {
    pub name: &'static str,
    pub notes: u32,
    /// BAD + 見逃しPOOR
    pub misses: u32,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Key {
    pub name: String,
    pub notes: u32,
    pub bad: u32,
    pub poor: u32,
    pub empty_poor: u32,
    /// GREAT・GOOD・BAD のうちの早い・遅い
    pub fast: u32,
    pub slow: u32,
    /// 押したタイミングのずれの平均 (ミリ秒、＋が遅い)
    pub offset_ms: Option<f64>,
    /// 押してから離すまでの長さの中央値 (ミリ秒)。皿は対象外
    pub release_ms: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Tension {
    pub first_ms: f64,
    pub second_ms: f64,
    /// 後半に入った時刻 (秒)
    pub split: f64,
    pub notes: u32,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Analysis {
    pub length: f64,
    pub bin_seconds: i64,
    pub bins: Vec<Bin>,
    pub notes: u32,
    pub misses: u32,
    pub empty_poors: u32,
    pub spots: Vec<Spot>,
    pub kinds: Vec<Kind>,
    pub keys: Vec<Key>,
    pub release_ms: Option<f64>,
    pub tension: Option<Tension>,
}

/// 記録と同じ並び: PGREAT, GREAT, GOOD, BAD, POOR, 空POOR のそれぞれ FAST, SLOW
pub fn counts(played: &Played) -> [i64; 12] {
    let mut out = [0; 12];
    for j in played.judgements.iter().filter(|j| j.affects_score) {
        let base = match j.judge {
            Judge::PGreat => 0,
            Judge::Great => 2,
            Judge::Good => 4,
            Judge::Bad => 6,
            Judge::Poor => 8,
            Judge::EmptyPoor => 10,
        };
        out[base + usize::from(j.side == TimingSide::Slow)] += 1;
    }
    out
}

pub fn is_playable(kind: NoteKind) -> bool {
    matches!(kind, NoteKind::Tap | NoteKind::LongStart | NoteKind::LongEnd)
}

fn key_name(mode: KeyMode, lane: Lane) -> String {
    let side = if !mode.is_double() {
        ""
    } else if mode.is_second_player(lane) {
        "2P"
    } else {
        "1P"
    };
    if lane.is_scratch() {
        format!("{side}皿")
    } else {
        format!("{side}{}鍵", mode.side_key(lane))
    }
}

/// ノーツごとの譜面の種類 (KINDS の番号のビット)。1つのノーツが複数に入ることもある
pub fn classify(chart: &PlayableChart) -> HashMap<NoteId, u16> {
    let mode = chart.metadata.key_mode;
    let mut flags: HashMap<NoteId, u16> = HashMap::new();
    let mut heads: Vec<&NoteEvent> = Vec::new();
    for &lane in mode.active_lanes() {
        let notes: Vec<&NoteEvent> =
            chart.lane_notes[lane.index()].iter().filter(|n| matches!(n.kind, NoteKind::Tap | NoteKind::LongStart)).collect();
        for n in &notes {
            flags.insert(n.id, u16::from(lane.is_scratch()));
        }
        if !lane.is_scratch() {
            for pair in notes.windows(2) {
                if pair[1].time.0 - pair[0].time.0 <= JACK_US {
                    *flags.get_mut(&pair[0].id).unwrap() |= 1 << 2;
                    *flags.get_mut(&pair[1].id).unwrap() |= 1 << 2;
                }
            }
        }
        heads.extend(notes);
    }
    heads.sort_by_key(|n| (n.time, n.lane));

    let scratches: Vec<i64> = heads.iter().filter(|n| n.lane.is_scratch()).map(|n| n.time.0).collect();
    let near = |times: &[i64], from: i64, to: i64| {
        times.partition_point(|t| *t <= to) - times.partition_point(|t| *t < from)
    };
    let all: Vec<i64> = heads.iter().map(|n| n.time.0).collect();
    let around = |t: i64| near(&all, t - DENSITY_US / 2, t + DENSITY_US / 2) as f64;
    let average = all.iter().map(|t| around(*t)).sum::<f64>() / all.len().max(1) as f64;

    let mut speed_changes = Vec::new();
    let mut bpm = chart.metadata.initial_bpm;
    for e in &chart.timing_events {
        match e.kind {
            TimingEventKind::BpmChange { bpm: next } => {
                if (next - bpm).abs() > bpm.abs() * 0.05 {
                    speed_changes.push(e.time.0);
                }
                bpm = next;
            }
            TimingEventKind::Stop { duration_us } if duration_us >= 50 * MS => speed_changes.push(e.time.0),
            _ => {}
        }
    }

    let mut chords: Vec<(i64, Vec<&NoteEvent>)> = Vec::new();
    for n in heads.iter().filter(|n| !n.lane.is_scratch()) {
        match chords.last_mut() {
            Some((t, chord)) if *t == n.time.0 => chord.push(n),
            _ => chords.push((n.time.0, vec![n])),
        }
    }
    for (t, chord) in &chords {
        let mut bits = 0;
        if near(&scratches, t - SCRATCH_NEAR_US, t + SCRATCH_NEAR_US) > 0 {
            bits |= 1 << 1;
        }
        if chord.len() >= 3 {
            bits |= 1 << 3;
        }
        for n in chord {
            *flags.get_mut(&n.id).unwrap() |= bits;
        }
    }
    // 階段: 1つずつ、隣の鍵盤へ同じ向きに続く
    let key = |i: usize| chords[i].1[0].lane.index() as i64;
    let linked = |i: usize| chords[i].0 - chords[i - 1].0 <= STREAM_US;
    let single = |i: usize| chords[i].1.len() == 1;
    let mut mark = |from: usize, to: usize, bit: u16| {
        if to - from >= STREAM_LEN {
            for (_, chord) in &chords[from..to] {
                for n in chord {
                    *flags.get_mut(&n.id).unwrap() |= 1 << bit;
                }
            }
        }
    };
    let mut start = 0;
    for i in 1..=chords.len() {
        let goes_on = i < chords.len() && linked(i) && single(i) && single(i - 1) && {
            let step = key(i) - key(i - 1);
            step.abs() == 1 && (i - start < 2 || step == key(i - 1) - key(i - 2))
        };
        if !goes_on {
            mark(start, i, 4);
            // 折り返しの角は、次の階段の始まりでもある
            let turns = i < chords.len() && i - start >= 2 && linked(i) && single(i) && (key(i) - key(i - 1)).abs() == 1;
            start = if turns { i - 1 } else { i };
        }
    }
    // トリル: 2つの形を交互にくり返す
    let lanes = |i: usize| chords[i].1.iter().map(|n| n.lane).collect::<Vec<_>>();
    let mut start = 0;
    for i in 1..=chords.len() {
        let goes_on = i < chords.len() && linked(i) && {
            let (now, before) = (lanes(i), lanes(i - 1));
            now.iter().all(|l| !before.contains(l)) && (i - start < 2 || now == lanes(i - 2))
        };
        if !goes_on {
            mark(start, i, 5);
            let restarts = i < chords.len() && i - start >= 2 && linked(i) && {
                let before = lanes(i - 1);
                lanes(i).iter().all(|l| !before.contains(l))
            };
            start = if restarts { i - 1 } else { i };
        }
    }
    // 乱打: 休みなく続くが、縦連・階段・トリルのどれでもないところ
    let mut start = 0;
    for i in 1..=chords.len() {
        if i < chords.len() && linked(i) {
            continue;
        }
        if i - start >= RUSH_LEN {
            for n in chords[start..i].iter().flat_map(|c| &c.1) {
                let f = flags.get_mut(&n.id).unwrap();
                if *f & (1 << 2 | 1 << 4 | 1 << 5) == 0 {
                    *f |= 1 << 9;
                }
            }
        }
        start = i;
    }
    // ロングノーツそのものと、押さえている間のほかのノーツ
    for pair in &chart.long_notes {
        for n in heads.iter().filter(|n| n.time >= pair.start_time && n.time < pair.end_time) {
            *flags.get_mut(&n.id).unwrap() |= 1 << 6;
        }
        flags.insert(pair.end_note_id, 1 << 6 | u16::from(pair.lane.is_scratch()));
        if let Some(f) = flags.get_mut(&pair.start_note_id) {
            *f |= 1 << 6;
        }
    }
    for n in &heads {
        let f = flags.get_mut(&n.id).unwrap();
        if around(n.time.0) >= (average * 1.3).max(6.0) {
            *f |= 1 << 7;
        }
        let i = speed_changes.partition_point(|t| *t <= n.time.0);
        if i > 0 && n.time.0 - speed_changes[i - 1] <= SPEED_CHANGE_US {
            *f |= 1 << 8;
        }
    }
    flags
}

fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let m = values.len() / 2;
    Some(if values.len() % 2 == 1 { values[m] } else { (values[m - 1] + values[m]) / 2.0 })
}

struct Hold {
    lane: Lane,
    time: i64,
    /// 次のノーツ (どの鍵盤でも) までの間隔の区分
    gap: usize,
    ms: f64,
}

/// ふつうのノーツを叩いた押しごとの、離すまでの長さ
fn holds(played: &Played, notes: &HashMap<NoteId, &NoteEvent>) -> Vec<Hold> {
    let mut times: Vec<i64> = notes.values().filter(|n| !n.lane.is_scratch() && n.kind != NoteKind::LongEnd).map(|n| n.time.0).collect();
    times.sort_unstable();
    times.dedup();
    let hit: HashMap<(Lane, i64), &NoteEvent> = played
        .judgements
        .iter()
        .filter(|j| !matches!(j.judge, Judge::Poor | Judge::EmptyPoor))
        .filter_map(|j| Some(((j.lane, j.time.0), *notes.get(&j.note_id?)?)))
        .collect();
    let mut down: HashMap<Lane, i64> = HashMap::new();
    let mut out = Vec::new();
    for e in &played.events {
        if e.lane.is_scratch() {
            continue;
        }
        match e.kind {
            InputKind::Press => {
                down.insert(e.lane, e.time.0);
            }
            InputKind::Release => {
                let Some(pressed) = down.remove(&e.lane) else { continue };
                let Some(note) = hit.get(&(e.lane, pressed)).filter(|n| n.kind == NoteKind::Tap) else { continue };
                let next = times.get(times.partition_point(|t| *t <= note.time.0));
                let gap = next.map_or(i64::MAX, |t| (t - note.time.0) / MS);
                out.push(Hold {
                    lane: e.lane,
                    time: note.time.0,
                    gap: GAP_EDGES_MS.iter().filter(|edge| gap >= **edge).count(),
                    ms: (e.time.0 - pressed) as f64 / MS as f64,
                });
            }
        }
    }
    out.sort_by_key(|h| h.time);
    out
}

/// 前半と後半の離しの長さ。譜面の混み具合が違うだけで差が出ないよう、
/// 次のノーツまでの間隔が近いものどうしで比べ、ノーツ数で重みを付けて平均する。
fn tension(holds: &[Hold]) -> Option<Tension> {
    if holds.len() < TENSION_MIN {
        return None;
    }
    let split = holds[holds.len() / 2].time;
    let (first, second) = holds.split_at(holds.partition_point(|h| h.time < split));
    let (mut a, mut b, mut weight) = (0.0, 0.0, 0usize);
    for gap in 0..=GAP_EDGES_MS.len() {
        let pick = |half: &[Hold]| half.iter().filter(|h| h.gap == gap).map(|h| h.ms).collect::<Vec<f64>>();
        let (mut x, mut y) = (pick(first), pick(second));
        let w = x.len().min(y.len());
        if w < GAP_MIN {
            continue;
        }
        a += median(&mut x)? * w as f64;
        b += median(&mut y)? * w as f64;
        weight += w;
    }
    (weight * 2 >= TENSION_MIN).then(|| Tension {
        first_ms: a / weight as f64,
        second_ms: b / weight as f64,
        split: split as f64 / 1e6,
        notes: weight as u32 * 2,
    })
}

struct Miss {
    time: i64,
    lane: Lane,
    kinds: Option<u16>,
}

/// ミスが固まっている場所を、多い順に3つまで
fn spots(mode: KeyMode, misses: &[Miss], note_times: &[i64], flags: &[u16], rate: f64) -> Vec<Spot> {
    let mut left: Vec<&Miss> = misses.iter().collect();
    let mut out: Vec<Spot> = Vec::new();
    while out.len() < 3 {
        let mut best: Option<(usize, usize)> = None;
        let mut end = 0;
        for start in 0..left.len() {
            end = end.max(start);
            while end < left.len() && left[end].time - left[start].time <= SPOT_US {
                end += 1;
            }
            // 同じ数なら、短い時間に固まっている方
            let span = |(a, b): (usize, usize)| left[b - 1].time - left[a].time;
            let better = best.is_none_or(|b| {
                let (n, m) = (end - start, b.1 - b.0);
                n > m || (n == m && span((start, end)) < span(b))
            });
            if better {
                best = Some((start, end));
            }
        }
        let Some((start, end)) = best.filter(|(a, b)| b - a >= SPOT_MIN) else { break };
        let found: Vec<&Miss> = left.drain(start..end).collect();
        let (from, to) = (found[0].time, found[found.len() - 1].time);
        // 1拍ほどに固まったミスも、少なくとも2秒の中の割合として見る
        let pad = ((2_000 * MS - (to - from)) / 2).max(0);
        let notes = note_times.partition_point(|t| *t <= to + pad) - note_times.partition_point(|t| *t < from - pad);
        if (found.len() as f64) < notes as f64 * rate * SPOT_LIFT {
            continue;
        }
        let known: Vec<u16> = found.iter().filter_map(|m| m.kinds).collect();
        let share = |list: &[u16], k: usize| {
            list.iter().filter(|f| *f & (1 << k) != 0).count() as f64 / list.len().max(1) as f64
        };
        // その場所のミスの半分以上に当てはまり、曲全体より目立つ種類
        let mut kinds: Vec<(f64, usize)> = (0..KINDS.len())
            .filter(|&k| share(&known, k) >= 0.5)
            .map(|k| (share(&known, k) - share(flags, k), k))
            .filter(|(lift, _)| *lift > 0.1)
            .collect();
        kinds.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut keys: HashMap<Lane, usize> = HashMap::new();
        for m in &found {
            *keys.entry(m.lane).or_default() += 1;
        }
        let mut keys: Vec<(Lane, usize)> = keys.into_iter().filter(|(_, n)| *n >= 2 && n * 4 >= found.len()).collect();
        keys.sort_by_key(|(lane, n)| (std::cmp::Reverse(*n), *lane));
        out.push(Spot {
            from: from as f64 / 1e6,
            to: to as f64 / 1e6,
            misses: found.len() as u32,
            notes: notes as u32,
            kinds: kinds.into_iter().take(2).map(|(_, k)| KINDS[k]).collect(),
            keys: keys.into_iter().take(3).map(|(lane, _)| key_name(mode, lane)).collect(),
        });
    }
    out.sort_by(|a, b| b.misses.cmp(&a.misses).then(a.from.total_cmp(&b.from)));
    out
}

pub fn analyze(played: &Played) -> Analysis {
    let chart = &played.chart;
    let mode = chart.metadata.key_mode;
    let notes: HashMap<NoteId, &NoteEvent> =
        chart.lane_notes.iter().flatten().filter(|n| is_playable(n.kind)).map(|n| (n.id, n)).collect();
    let flags = classify(chart);

    let end = played.ended_at.0.min(chart.end_time.0.max(1)).max(1);
    let length = end as f64 / 1e6;
    let bin_seconds =
        BIN_SECONDS.into_iter().find(|s| end <= s * MAX_BINS * 1_000_000).unwrap_or(end / 1_000_000 / MAX_BINS + 1);
    let bin_us = bin_seconds * 1_000_000;
    let mut out = Analysis {
        length,
        bin_seconds,
        bins: vec![Bin::default(); (end / bin_us + 1) as usize],
        keys: mode.active_lanes().iter().map(|l| Key { name: key_name(mode, *l), ..Default::default() }).collect(),
        ..Default::default()
    };
    let last = out.bins.len() - 1;
    let bin_of = |t: i64| ((t.max(0) / bin_us) as usize).min(last);

    let mut kinds = vec![(0u32, 0u32); KINDS.len() + 1];
    let mut misses = Vec::new();
    let mut note_times = Vec::new();
    let mut note_flags = Vec::new();
    let mut offsets: Vec<Vec<f64>> = vec![Vec::new(); out.keys.len()];
    for j in played.judgements.iter().filter(|j| j.affects_score) {
        let Some(k) = mode.active_lanes().iter().position(|l| *l == j.lane) else { continue };
        let key = &mut out.keys[k];
        if j.judge == Judge::EmptyPoor {
            key.empty_poor += 1;
            out.empty_poors += 1;
            out.bins[bin_of(j.time.0)].misses += 1;
            misses.push(Miss { time: j.time.0, lane: j.lane, kinds: None });
            continue;
        }
        let note = j.note_id.and_then(|id| notes.get(&id));
        // 見逃しは少し後に確定するので、ノーツの時刻で数える
        let time = note.map_or(j.time.0, |n| n.time.0);
        let flag = j.note_id.and_then(|id| flags.get(&id)).copied().unwrap_or(0);
        let miss = matches!(j.judge, Judge::Bad | Judge::Poor);
        key.notes += 1;
        match j.judge {
            Judge::Bad => key.bad += 1,
            Judge::Poor => key.poor += 1,
            _ => {}
        }
        if matches!(j.judge, Judge::Great | Judge::Good | Judge::Bad) {
            match j.side {
                TimingSide::Fast => key.fast += 1,
                TimingSide::Slow => key.slow += 1,
            }
        }
        if !miss {
            offsets[k].push(j.delta.0 as f64 / MS as f64);
        }
        for (i, kind) in kinds.iter_mut().enumerate() {
            let inside = if i < KINDS.len() { flag & (1 << i) != 0 } else { flag == 0 };
            if inside {
                kind.0 += 1;
                kind.1 += u32::from(miss);
            }
        }
        out.notes += 1;
        out.bins[bin_of(time)].notes += 1;
        note_times.push(time);
        note_flags.push(flag);
        if miss {
            out.misses += 1;
            out.bins[bin_of(time)].misses += 1;
            misses.push(Miss { time, lane: j.lane, kinds: Some(flag) });
        }
    }
    note_times.sort_unstable();
    misses.sort_by_key(|m| m.time);
    let rate = misses.len() as f64 / note_times.len().max(1) as f64;
    out.spots = spots(mode, &misses, &note_times, &note_flags, rate);
    out.kinds = KINDS
        .into_iter()
        .chain([OTHER])
        .zip(kinds)
        .filter(|(_, (n, _))| *n > 0)
        .map(|(name, (notes, misses))| Kind { name, notes, misses })
        .collect();

    let holds = holds(played, &notes);
    for (k, lane) in mode.active_lanes().iter().enumerate() {
        let n = offsets[k].len();
        out.keys[k].offset_ms = (n >= 5).then(|| offsets[k].iter().sum::<f64>() / n as f64);
        let mut ms: Vec<f64> = holds.iter().filter(|h| h.lane == *lane).map(|h| h.ms).collect();
        if ms.len() >= 5 {
            out.keys[k].release_ms = median(&mut ms);
        }
    }
    out.release_ms = median(&mut holds.iter().map(|h| h.ms).collect::<Vec<_>>());
    out.tension = tension(&holds);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::tests::play_small;

    const BAR: i64 = 1_600_000;

    fn kind(a: &Analysis, name: &str) -> (u32, u32) {
        a.kinds.iter().find(|k| k.name == name).map_or((0, 0), |k| (k.notes, k.misses))
    }

    #[test]
    fn notes_are_sorted_into_places_kinds_and_keys() {
        // 1小節目は1鍵が200ms間隔、3小節目に皿2つと1鍵、4小節目に3つ同時
        let played = play_small("kinds", "", &[("Scratch", BAR * 3, 50_000), ("Key1", BAR * 3, 60_000)]).unwrap();
        let a = analyze(&played);
        assert_eq!((a.notes, a.misses, a.empty_poors), (18, 16, 0));
        assert_eq!(a.bins.iter().map(|b| b.notes).sum::<u32>(), 18);
        assert_eq!(a.bins.iter().map(|b| b.misses).sum::<u32>(), 16);
        assert_eq!(kind(&a, "皿"), (2, 1));
        assert_eq!(kind(&a, "皿と同時の鍵盤"), (1, 0));
        assert_eq!(kind(&a, "同時押し（3つ以上）"), (3, 3));
        // 200ms 間隔は縦連に入れない
        assert_eq!(kind(&a, "縦連"), (0, 0));
        let key1 = a.keys.iter().find(|k| k.name == "1鍵").unwrap();
        assert_eq!((key1.notes, key1.poor), (11, 10));
        assert_eq!(a.keys[0].name, "皿");
        // 少なすぎるときは推定しない
        assert!(a.tension.is_none());
    }

    #[test]
    fn tension_compares_places_of_the_same_density() {
        let hold = |i: i64, gap: usize, ms: f64| Hold { lane: Lane::Key1, time: i * 1000, gap, ms };
        // 後半は混んだ場所が多いだけで、同じ混み具合なら長さは同じ
        let same: Vec<Hold> = (0..200)
            .map(|i| {
                let dense = if i < 100 { i % 4 == 0 } else { i % 4 != 0 };
                hold(i, if dense { 0 } else { 3 }, if dense { 50.0 } else { 120.0 })
            })
            .collect();
        let t = tension(&same).unwrap();
        assert!((t.first_ms - t.second_ms).abs() < 1e-9, "{t:?}");
        // 同じ混み具合で後半だけ長くなった
        let tired: Vec<Hold> = (0..200).map(|i| hold(i, 1, if i < 100 { 70.0 } else { 90.0 })).collect();
        let t = tension(&tired).unwrap();
        assert_eq!((t.first_ms, t.second_ms), (70.0, 90.0));
        assert!(tension(&tired[..40]).is_none());
    }

    #[test]
    fn only_dense_groups_of_misses_become_spots() {
        let times: Vec<i64> = (0..600).map(|i| i * 200_000).collect();
        let flags = vec![0u16; times.len()];
        let miss = |t: i64| Miss { time: t, lane: Lane::Key3, kinds: Some(1 << 2) };
        let mut misses: Vec<Miss> = (0..8).map(|i| miss(60_000_000 + i * 200_000)).collect();
        misses.push(miss(5_000_000));
        misses.sort_by_key(|m| m.time);
        let found = spots(KeyMode::K7, &misses, &times, &flags, misses.len() as f64 / 600.0);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].misses, found[0].kinds.clone(), found[0].keys.clone()), (8, vec!["縦連"], vec!["3鍵".to_string()]));
        // 同じ間隔で散らばったミスは「集中」ではない
        let even: Vec<Miss> = (0..60).map(|i| miss(i * 2_000_000)).collect();
        assert!(spots(KeyMode::K7, &even, &times, &flags, 0.1).is_empty());
    }
}
