//! 1日のまとめ。合計ノーツ、更新した曲、その日の苦手を、過去の記録だけから計算する。

use crate::analysis::KINDS;
use crate::model::{History, Past, LAMPS};
use crate::skill::{self, PlayCells};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// 棒グラフに並べる日数
const SHOWN_DAYS: i64 = 14;
/// ランプ更新として数えるのは、クリアしたランプから
const FIRST_CLEAR: usize = 2;

/// 1970-01-01 からの日数。読めない日付なら None
fn number(day: &str) -> Option<i64> {
    let mut parts = day.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1970..=9999).contains(&y) {
        return None;
    }
    // 3月始まりで数えると、うるう日が年の最後になって簡単になる
    let y = if m <= 2 { y - 1 } else { y };
    let year_day = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    Some(y * 365 + y / 4 - y / 100 + y / 400 + year_day - 719_468)
}

fn name(number: i64) -> String {
    let z = number + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{:02}", doy - (153 * mp + 2) / 5 + 1)
}

/// 「12/21（月）」の形
pub fn label(day: &str) -> String {
    let Some(n) = number(day) else { return day.to_string() };
    let week = ["木", "金", "土", "日", "月", "火", "水"][n.rem_euclid(7) as usize];
    let mut parts = day.split('-').skip(1).map(|p| p.trim_start_matches('0'));
    format!("{}/{}（{week}）", parts.next().unwrap_or(""), parts.next().unwrap_or(""))
}

fn hit(p: &Past) -> i64 {
    p.counts[..8].iter().sum()
}

/// 日ごとの合計ノーツ (スコアが残らないプレイも含む)
pub fn notes_by_day(history: &History) -> BTreeMap<&str, i64> {
    let mut out: BTreeMap<&str, i64> = BTreeMap::new();
    for p in &history.plays {
        *out.entry(&p.day).or_default() += hit(p);
    }
    for (day, notes) in history.unrecorded.iter().filter(|u| *u.1 > 0) {
        *out.entry(day).or_default() += notes;
    }
    out
}

/// その日に良くなった1曲
#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub sha: String,
    /// その日にはじめて遊んだ
    pub first: bool,
    /// 前のランプと新しいランプ (LAMPS の番号)
    pub lamp: Option<(usize, usize)>,
    pub ex: Option<(i64, i64)>,
    pub bp: Option<(i64, i64)>,
}

pub fn updates(history: &History, day: &str) -> Vec<Update> {
    let mut songs: Vec<(&str, Vec<&Past>)> = Vec::new();
    for p in history.plays.iter().filter(|p| p.day == day && !p.course) {
        match songs.iter_mut().find(|s| s.0 == p.sha) {
            Some(s) => s.1.push(p),
            None => songs.push((&p.sha, vec![p])),
        }
    }
    let mut out: Vec<Update> = songs
        .into_iter()
        .filter_map(|(sha, plays)| {
            let start = plays[0];
            // 途中でやめた記録と比べても、良くなったことにはならない
            let finished_before = history
                .plays
                .iter()
                .any(|p| p.sha == sha && !p.course && p.finished() && (p.at, p.id) < (start.at, start.id));
            let done: Vec<&&Past> = plays.iter().filter(|p| p.finished()).collect();
            let before = start.old.as_ref();
            let old_lamp = before.map_or(0, |b| b.lamp);
            let new_lamp = plays.iter().map(|p| crate::model::lamp_rank(&p.clear)).max().unwrap_or(0);
            let lamp = (new_lamp > old_lamp && new_lamp >= FIRST_CLEAR).then_some((old_lamp, new_lamp));
            let compare = before.filter(|_| finished_before);
            let ex = compare
                .zip(done.iter().map(|p| p.ex()).max())
                .and_then(|(b, now)| (now > b.ex).then_some((b.ex, now)));
            let bp = compare
                .zip(done.iter().map(|p| p.bp()).min())
                .and_then(|(b, now)| (now < b.bp).then_some((b.bp, now)));
            let first = before.is_none();
            (lamp.is_some() || ex.is_some() || bp.is_some())
                .then(|| Update { sha: sha.to_string(), first, lamp, ex, bp })
        })
        .collect();
    // ランプ、BP、スコアの順に、大きく良くなった曲から
    out.sort_by_key(|u| {
        let lamp = u.lamp.map_or(0, |l| l.1);
        let gain = u.bp.map_or(0, |b| b.0 - b.1);
        (std::cmp::Reverse(lamp), std::cmp::Reverse(gain), std::cmp::Reverse(u.ex.map_or(0, |e| e.1 - e.0)))
    });
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Trend {
    pub name: String,
    /// 混み具合が同じ所の、その日の平均と比べて何倍ミスしたか
    pub times: f64,
    pub misses: u32,
}

/// その日だけの苦手。混み具合の違いをならしてから、譜面の種類と鍵盤ごとに比べる
pub fn trends<'a>(plays: impl Iterator<Item = &'a PlayCells>) -> Vec<Trend> {
    let cells: Vec<(skill::Cell, f64, f64)> =
        plays.flatten().map(|(code, n, m)| (skill::cell(*code), f64::from(*n), f64::from(*m))).collect();
    let rates = |keys_only: bool| {
        let mut sum = [(0.0, 0.0); 16];
        for (c, n, m) in cells.iter().filter(|c| !keys_only || c.0.lane > 0) {
            sum[c.bucket].0 += n;
            sum[c.bucket].1 += m;
        }
        sum.map(|(n, m)| if n > 0.0 { m / n } else { 0.0 })
    };
    let (all, keys) = (rates(false), rates(true));
    let compare = |name: String, rate: &[f64; 16], inside: &dyn Fn(&skill::Cell) -> bool| {
        let (mut missed, mut expected) = (0.0, 0.0);
        for (c, n, m) in cells.iter().filter(|c| inside(&c.0)) {
            missed += m;
            expected += n * rate[c.bucket];
        }
        // 数が少ないときや、たまたまの範囲のときは苦手と言わない
        let clear = missed >= 10.0 && expected >= 3.0 && (missed - expected) / expected.sqrt() >= 2.0;
        (clear && missed / expected >= 1.2).then(|| Trend { name, times: missed / expected, misses: missed as u32 })
    };
    let mut out: Vec<Trend> = (0..KINDS.len())
        .filter_map(|i| compare(KINDS[i].to_string(), &all, &|c| c.kinds >> i & 1 == 1))
        .chain((1..=7).filter_map(|lane| compare(format!("{lane}鍵"), &keys, &|c| c.lane == lane)))
        .collect();
    out.sort_by(|a, b| b.times.total_cmp(&a.times));
    out
}

/// 表示する日。指定がなければ今日、今日まだ遊んでいなければ最後に遊んだ日
pub fn choose<'a>(history: &'a History, wanted: Option<&'a str>) -> &'a str {
    if let Some(day) = wanted.filter(|d| number(d).is_some()) {
        return day;
    }
    notes_by_day(history).keys().next_back().copied().filter(|d| **d <= *history.today).unwrap_or(&history.today)
}

/// title は譜面から曲名と難易度を引く係、cells はプレイの細かい記録を引く係
pub fn view<'a>(
    history: &History,
    day: &str,
    goal: i64,
    title: impl Fn(&str) -> Option<(String, Vec<String>)>,
    cells: impl Fn(&Past) -> Option<&'a PlayCells>,
) -> Value {
    let by_day = notes_by_day(history);
    let plays: Vec<&Past> = history.plays.iter().filter(|p| p.day == day).collect();
    let notes = by_day.get(day).copied().unwrap_or(0);
    let sum = |i: usize| plays.iter().map(|p| p.counts[i]).sum::<i64>();
    let songs: std::collections::HashSet<&str> = plays.iter().map(|p| p.sha.as_str()).collect();
    let read: Vec<&PlayCells> = plays.iter().filter_map(|p| cells(p)).collect();
    let lamp = |l: usize| LAMPS[l].1;
    let rows: Vec<Value> = updates(history, day)
        .into_iter()
        .map(|u| {
            let (title, levels) = title(&u.sha).unwrap_or(("(曲名が見つからない譜面)".to_string(), vec![]));
            json!({
                "title": title, "levels": levels, "first": u.first,
                "lamp": u.lamp.map(|(a, b)| json!([if u.first { "なし" } else { lamp(a) }, lamp(b)])),
                "ex": u.ex.map(|(a, b)| json!([a, b])), "bp": u.bp.map(|(a, b)| json!([a, b])),
            })
        })
        .collect();
    let (today, at) = (number(&history.today).unwrap_or(0), number(day).unwrap_or(0));
    // ふだんは今日までの14日。もっと前の日を見ているときは、その日までの14日
    let last = if at > today - SHOWN_DAYS { today } else { at };
    let bars: Vec<Value> = (last - SHOWN_DAYS + 1..=last)
        .map(|n| {
            let d = name(n);
            json!({ "day": d, "label": label(&d), "notes": by_day.get(d.as_str()).copied().unwrap_or(0) })
        })
        .collect();
    json!({
        "day": day, "label": label(day), "is_today": day == history.today,
        "goal": goal, "notes": notes, "remaining": (goal - notes).max(0),
        "unrecorded": history.unrecorded.get(day).copied().unwrap_or(0),
        "plays": plays.len(), "songs": songs.len(),
        "updates": rows,
        "trends": trends(read.iter().copied()).into_iter().take(4)
            .map(|t| json!({ "name": t.name, "times": (t.times * 10.0).round() / 10.0, "misses": t.misses })).collect::<Vec<_>>(),
        "read": read.len(),
        "fast": sum(2) + sum(4) + sum(6), "slow": sum(3) + sum(5) + sum(7),
        "misses": (6..10).map(sum).sum::<i64>(),
        "days": bars,
        "prev": by_day.range(..day).next_back().map(|d| *d.0),
        "next": by_day.range::<str, _>((std::ops::Bound::Excluded(day), std::ops::Bound::Unbounded)).next().map(|d| *d.0)
            .or((day < history.today.as_str()).then_some(&history.today)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Before;

    #[test]
    fn days_are_counted_across_months_and_leap_years() {
        for (day, n) in [("1970-01-01", 0), ("2000-02-29", 11_016), ("2026-12-21", 20_808), ("2028-03-01", 21_244)] {
            assert_eq!((number(day), name(n).as_str()), (Some(n), day));
        }
        assert_eq!(label("2026-12-21"), "12/21（月）");
        assert_eq!(label("2027-01-03"), "1/3（日）");
        for bad in ["", "2026-13-01", "../x", "2026-12", "2026-12-21-1"] {
            assert_eq!(number(bad), None, "{bad}");
        }
    }

    /// PGREAT pg 個、見逃し miss 個。残りはまだ来ていない
    fn play(id: i64, day: &str, sha: &str, clear: &str, pg: i64, miss: i64, old: Option<Before>) -> Past {
        let mut counts = [0; 12];
        (counts[0], counts[9]) = (pg, miss);
        Past { id, at: id * 100, day: day.into(), sha: sha.into(), clear: clear.into(), total: 1000, counts, old, ..Default::default() }
    }
    fn old(clear: &str, ex: i64, bp: i64) -> Option<Before> {
        Some(Before { lamp: crate::model::lamp_rank(clear), ex, bp })
    }

    #[test]
    fn a_song_played_twice_is_compared_with_the_day_before() {
        let history = History {
            plays: vec![
                play(1, "2026-12-20", "a", "Failed", 900, 100, None),
                play(2, "2026-12-21", "a", "Easy", 950, 50, old("Failed", 1800, 100)),
                play(3, "2026-12-21", "a", "Normal", 960, 40, old("Easy", 1900, 50)),
                // 前は途中でやめただけ。ランプは更新だが、BP とスコアは比べない
                play(4, "2026-12-20", "b", "Failed", 100, 100, None),
                play(5, "2026-12-21", "b", "Easy", 940, 60, old("Failed", 200, 900)),
                // はじめての曲はクリアしたら載せる。落ちたら載せない
                play(6, "2026-12-21", "c", "Easy", 990, 10, None),
                play(7, "2026-12-21", "d", "Failed", 700, 300, None),
                // 途中でやめた回のスコアは数えない
                play(8, "2026-12-21", "e", "Failed", 999, 0, old("Hard", 10, 500)),
            ],
            ..Default::default()
        };
        let got = updates(&history, "2026-12-21");
        assert_eq!(got.iter().map(|u| u.sha.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        let rank = crate::model::lamp_rank;
        assert_eq!(got[0].lamp, Some((rank("Failed"), rank("Normal"))));
        assert_eq!((got[0].ex, got[0].bp), (Some((1800, 1920)), Some((100, 40))));
        assert_eq!((got[1].ex, got[1].bp, got[1].first), (None, None, false));
        assert!(got[2].first);
        assert!(updates(&history, "2026-12-19").is_empty());
    }

    #[test]
    fn the_day_falls_back_to_the_last_one_played() {
        let mut history = History { today: "2026-12-22".into(), plays: vec![play(1, "2026-12-20", "a", "Easy", 500, 1, None)], ..Default::default() };
        assert_eq!(choose(&history, None), "2026-12-20");
        assert_eq!(choose(&history, Some("2026-12-01")), "2026-12-01");
        assert_eq!(choose(&history, Some("<script>")), "2026-12-20");
        // アシストだけで遊んだ日も、遊んだ日に入る
        history.unrecorded.insert("2026-12-22".into(), 300);
        assert_eq!(choose(&history, None), "2026-12-22");
        let v = view(&history, "2026-12-22", 1000, |_| None, |_| None);
        assert_eq!((v["notes"].as_i64(), v["remaining"].as_i64(), v["prev"].as_str(), v["next"].as_str()), (Some(300), Some(700), Some("2026-12-20"), None));
        assert_eq!(v["days"].as_array().unwrap().len(), 14);
        assert_eq!(v["days"][11]["notes"], 500);
        // 昔の日を見ているときは、棒グラフもその日までにする
        let v = view(&history, "2026-11-01", 1000, |_| None, |_| None);
        assert_eq!((v["days"][13]["day"].as_str(), v["next"].as_str()), (Some("2026-11-01"), Some("2026-12-20")));
        assert_eq!(choose(&History { today: "2026-12-22".into(), ..Default::default() }, None), "2026-12-22");
    }

    #[test]
    fn a_dense_shape_is_not_called_weak_just_for_being_dense() {
        // 混んだ所 (区分9) は誰でもミスが多い。縦連 (種類2) はそこにだけ出るが、平均と同じだけミスしている
        let jack = 1 << 2;
        let cells: PlayCells = vec![
            (skill::code(0, 2, 1), 2000, 20),
            (skill::code(0, 9, 1), 1000, 100),
            (skill::code(jack, 9, 1), 1000, 100),
        ];
        assert!(trends([&cells].into_iter()).is_empty());
        // 皿 (種類0) は同じ混み具合の中で多くミスしている
        let cells: PlayCells = vec![(skill::code(0, 5, 1), 1000, 20), (skill::code(1, 5, 0), 200, 40)];
        let got = trends([&cells].into_iter());
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].name.as_str(), got[0].misses), ("皿", 40));
        assert!((got[0].times - 4.0).abs() < 1e-9);
        // 数回のミスでは言わない
        let cells: PlayCells = vec![(skill::code(0, 5, 1), 1000, 2), (skill::code(1, 5, 0), 20, 5)];
        assert!(trends([&cells].into_iter()).is_empty());
    }
}
