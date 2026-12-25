//! 「地力の上げ方」。これまでの記録から、伸び・練習の片寄り・弱い所を数えて、次にすることを出す。
//!
//! 助言は、記録で確かめられたことだけを根拠にする。数が足りない項目は出さない。

use crate::model::{Chart, History, Past};
use crate::pick::{Class, Pool};
use crate::scout::PLAN;
use crate::skill::{self, Look, Model, PlayCells};
use serde_json::{json, Value};
use std::collections::HashMap;

/// 片寄りを見るプレイの数
const RECENT: usize = 100;
const NEEDED: usize = 30;
/// 「今日の配分」に出すひとこと。割合と順番は「今日のメニュー」と同じ
const AIMS: [&str; PLAN.len()] =
    ["苦手な形が多い曲。元気なうちに", "得意な形で、EASYがぎりぎり付かない曲。クリアを取りにいく", "いまの実力に合う曲で、量を叩く"];
/// EASY がぎりぎり付かない曲と、それより難しい曲が、この割合より少ないと片寄っている、多いと無理をしている
const HARD_LOW: f64 = 0.15;
const HARD_HIGH: f64 = 0.45;
/// EASY ゲージが増えなくなる、おおよそのミスの割合
const WALL: f64 = 0.08;
/// 伸びを比べるときの、前の記録との間隔
const WEEK: i64 = 7 * 86_400;

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len().max(1) as f64
}

/// 2つの平均の差と、その誤差
fn compare(new: &[f64], old: &[f64]) -> (f64, f64) {
    let error = |v: &[f64]| {
        let m = mean(v);
        v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (v.len().max(2) - 1) as f64 / v.len().max(1) as f64
    };
    (mean(new) - mean(old), (error(new) + error(old)).sqrt())
}

/// 同じ難しさの曲でのミスとスコアが、1週間以上前と比べてどう変わったか
fn progress(track: &[(i64, f64)]) -> Option<Value> {
    let newest = track.last()?.0;
    let new: Vec<f64> = track.iter().rev().take(40).map(|t| t.1).collect();
    let used = track.len() - new.len();
    let old: Vec<f64> = track[..used].iter().filter(|t| t.0 < newest - WEEK).map(|t| t.1).collect();
    if new.len() < 40 || old.len() < NEEDED {
        return None;
    }
    let (change, error) = compare(&new, &old);
    let percent = (change.exp() - 1.0) * 100.0;
    let sure = change.abs() > 2.0 * error;
    Some(json!({ "percent": percent.round(), "sure": sure }))
}

/// たくさん叩いた後のミスの増え方 (対数) と、その誤差。日ごとの調子の差は除く
fn fatigue(plays: &[(&Past, f64)]) -> Option<(f64, f64)> {
    let mut days: HashMap<&str, (i64, Vec<f64>, Vec<f64>)> = HashMap::new();
    for (p, gap) in plays {
        let d = days.entry(&p.day).or_default();
        if d.0 < 30_000 { d.1.push(*gap) } else { d.2.push(*gap) }
        d.0 += p.reached();
    }
    let (mut fresh, mut tired) = (Vec::new(), Vec::new());
    for (_, a, b) in days.values().filter(|d| d.1.len() >= 5 && d.2.len() >= 5) {
        let m = mean(a);
        fresh.extend(a.iter().map(|x| x - m));
        tired.extend(b.iter().map(|x| x - m));
    }
    (tired.len() >= NEEDED).then(|| compare(&tired, &fresh))
}

/// EASY ゲージでも保てなくなるほどミスが増える、1秒あたりのノーツ数と、そこでのミスの割合。
/// 混むほどミスが増えるのは当たり前なので、割合が WALL を超える所を探す
fn wall<'a>(cells: impl Iterator<Item = &'a PlayCells>) -> Option<(u32, f64)> {
    let mut by = [(0u32, 0u32); skill::DENSITY_EDGES.len() + 1];
    for &(code, n, m) in cells.flatten() {
        let b = &mut by[skill::cell(code).bucket.min(skill::DENSITY_EDGES.len())];
        (b.0, b.1) = (b.0 + n, b.1 + m);
    }
    let rates: Vec<Option<f64>> = by.iter().map(|b| (b.0 >= 1_000).then(|| f64::from(b.1) / f64::from(b.0))).collect();
    let at = (1..rates.len()).find(|i| rates[*i].is_some() && rates[*i..].iter().flatten().all(|r| *r >= WALL))?;
    Some((skill::DENSITY_EDGES[at - 1], rates[at]?))
}

pub struct Material<'a> {
    pub history: &'a History,
    pub charts: &'a [Chart],
    pub index: &'a HashMap<String, usize>,
    pub looks: &'a [Option<Look>],
    pub pool: &'a Pool,
    pub model: &'a Model,
    pub goal: i64,
    /// 分類ごとの、用意してある曲の平均ノーツ数
    pub notes: HashMap<Class, f64>,
}

pub fn view<'a>(m: &Material<'a>, cells: impl Fn(&Past) -> Option<&'a PlayCells>) -> Value {
    let class = |p: &Past| {
        let i = *m.index.get(&p.sha)?;
        Some(m.pool.class_of(i, &m.charts[i], m.looks[i].as_ref()?, m.model, m.history))
    };
    let real = |p: &&Past| !p.course && p.reached() >= 150;
    let mut today: HashMap<Class, usize> = HashMap::new();
    for c in m.history.plays.iter().filter(|p| p.day == m.history.today).filter(real).filter_map(class) {
        *today.entry(c).or_default() += 1;
    }
    let menu: Vec<Value> = PLAN
        .iter()
        .zip(AIMS)
        .map(|((c, share), aim)| {
            let notes = m.notes.get(c).copied().unwrap_or(1500.0).max(300.0);
            let songs = (m.goal as f64 * share / notes).round().max(1.0);
            json!({ "class": c, "songs": songs, "done": today.get(c).copied().unwrap_or(0), "aim": aim })
        })
        .collect();

    let recent: Vec<&Past> = m.history.plays.iter().rev().filter(real).take(RECENT).collect();
    let n = recent.len();
    let mut tips: Vec<Value> = Vec::new();
    let mut tip = |title: String, fact: String, action: &str| tips.push(json!({ "title": title, "fact": fact, "do": action }));
    if n >= NEEDED {
        let classes: Vec<(&Past, Class)> = recent.iter().filter_map(|p| Some((*p, class(p)?))).collect();
        let far = |p: &Past| m.index.get(&p.sha).is_some_and(|i| m.looks[*i].is_some_and(|l| Pool::out_of_reach(&m.charts[*i], &l, m.model)));
        let hard = classes.iter().filter(|c| far(c.0)).count();
        let share = hard as f64 / classes.len().max(1) as f64;
        if share < HARD_LOW {
            tip(
                "押せる曲に片寄っています".into(),
                format!("直近{}曲のうち、EASYが付くかどうかより難しい曲は{hard}曲でした。", classes.len()),
                "量は今のままで、1日の4分の1くらいを「得意を伸ばす」と「特攻」に替えてください。届かない曲を混ぜないと、今の難しさに慣れるだけになります。",
            );
        } else if share > HARD_HIGH {
            tip(
                "難しい曲に寄りすぎています".into(),
                format!("直近{}曲のうち、EASYが付くかどうかより難しい曲が{hard}曲でした。", classes.len()),
                "崩れたまま叩く時間が長いと、雑な押し方が身につきます。「適正で叩く」を増やし、難しい曲は1日の4分の1くらいまでにしてください。",
            );
        }
        let assist = recent.iter().filter(|p| p.gauge == "AssistEasy").count();
        if assist * 2 >= n {
            tip(
                "ゲージを EASY に上げてみてください".into(),
                format!("直近{n}曲のうち{assist}曲が ASSIST EASY でした。"),
                "ASSIST EASY は大きく崩れても通るので、どこが足りないのか見えにくくなります。「適正で叩く」の曲は EASY で遊び、落ちた所を覚えておくと練習になります。",
            );
        }
        let weak = m.model.weaknesses();
        if let Some(w) = weak.first() {
            let names: Vec<String> = weak.iter().take(3).map(|w| format!("{} {:.1}倍", w.name, w.times)).collect();
            tip(
                format!("いちばんの伸びしろは「{}」です", w.name),
                format!("混み具合が同じ所と比べたミスのしやすさ: {}。", names.join("、")),
                "「苦手を伸ばす」のフォルダを、疲れる前に遊んでください。同じ曲を何度も続けるより、似た形の違う曲をたくさん叩く方が、初めての曲でも押せる力になります。",
            );
        }
        let calm: Vec<f64> = classes
            .iter()
            .filter(|c| matches!(c.1, Class::Easy | Class::Fit) && c.0.finished())
            .map(|c| c.0.ex() as f64 / (c.0.total * 2) as f64 * 100.0)
            .collect();
        if calm.len() >= 15 && mean(&calm) < 700.0 / 9.0 {
            let (fast, slow) = recent.iter().fold((0, 0), |a, p| {
                let side = |s: usize| (1..4).map(|j| p.counts[j * 2 + s]).sum::<i64>();
                (a.0 + side(0), a.1 + side(1))
            });
            let slow_share = slow * 100 / (fast + slow).max(1);
            let lean = match slow_share {
                60.. => format!("押すのが遅れがちです（SLOW {slow_share}%）。"),
                ..=40 => format!("押すのが早くなりがちです（FAST {}%）。", 100 - slow_share),
                _ => format!("早い・遅いの片寄りはありません（SLOW {slow_share}%）。"),
            };
            tip(
                "押せる曲ではスコアを狙う".into(),
                format!("押せる曲の平均スコアは{:.0}%で、AA（78%）の手前です。{lean}", mean(&calm)),
                "クリアできる曲でも、だいたいで押していると次の難しさで崩れます。「適正で叩く」の曲は、クリアの次に AA を目標にしてください。スコアが伸びると、フォルダの曲も自動で難しくなります。",
            );
        }
        if let Some((edge, rate)) = wall(recent.iter().filter_map(|p| cells(p))) {
            tip(
                format!("壁は、1秒に{edge}ノーツ以上の所です"),
                format!("そこでは{:.0}%をミスしています。EASYゲージが増えなくなるのは、およそ8%からです。", rate * 100.0),
                "「特攻」を1日に数曲だけ、最後まで叩いてください。全部は押せなくても、見える速さが上がると、その下の密度が楽になります。",
            );
        }
        let gaps: HashMap<(&str, i64), f64> = m.model.track.iter().map(|t| ((t.sha.as_str(), t.at), t.gap)).collect();
        let with: Vec<(&Past, f64)> =
            m.history.plays.iter().filter(real).filter_map(|p| Some((p, *gaps.get(&(p.sha.as_str(), p.at))?))).collect();
        match fatigue(&with) {
            Some((change, error)) if change > 2.0 * error && change > 0.1 => tip(
                "3万ノーツを過ぎると崩れています".into(),
                format!("その日の3万ノーツより後は、同じ難しさの曲でもミスが{:.0}%多くなっています。", (change.exp() - 1.0) * 100.0),
                "難しい曲は前半に済ませ、後半は「適正で叩く」にしてください。3万ノーツごとに10分休むのもおすすめです。",
            ),
            Some((change, error)) if change < 0.1 + error => tip(
                "たくさん叩いても崩れていません".into(),
                "その日の3万ノーツより後でも、同じ難しさの曲でのミスは増えていません。".into(),
                "量を増やす余地があります。ただし、手や腕に痛みが出た日は、目標に届かなくても終わりにしてください。",
            ),
            _ => {}
        }
    }
    let track: Vec<(i64, f64)> = m.model.track.iter().map(|t| (t.at, t.gap)).collect();
    json!({ "progress": progress(&track), "menu": menu, "tips": tips, "recent": n, "needed": NEEDED })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_needs_two_periods_and_is_only_claimed_when_clear() {
        let day = 86_400;
        let noise = |i: i64| if i % 2 == 0 { 0.1 } else { -0.1 };
        let old = |v: f64| (0..60).map(move |i| (i * 3600, v + noise(i)));
        let new = |v: f64| (0..40).map(move |i| (20 * day + i * 3600, v + noise(i)));
        let better: Vec<_> = old(0.3).chain(new(0.0)).collect();
        assert_eq!(progress(&better).unwrap(), json!({ "percent": -26.0, "sure": true }));
        let same: Vec<_> = old(0.01).chain(new(0.0)).collect();
        assert_eq!(progress(&same).unwrap()["sure"], json!(false));
        assert!(progress(&better[60..]).is_none() && progress(&[]).is_none());
    }

    #[test]
    fn tiredness_is_compared_within_the_same_day() {
        let play = |day: &str| Past { day: day.into(), counts: [2_000, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], ..Default::default() };
        let days = ["a", "b", "c"].map(play);
        // 1日30曲・6万ノーツ。日ごとの調子は大きく違うが、後半はどの日も同じだけ悪い
        let make = |worse: f64| -> Vec<(&Past, f64)> {
            days.iter()
                .enumerate()
                .flat_map(|(d, p)| (0..30).map(move |i| (p, d as f64 + if i >= 15 { worse } else { 0.0 } + (i % 3) as f64 * 0.05)))
                .collect()
        };
        let (change, error) = fatigue(&make(0.4)).unwrap();
        assert!((change - 0.4).abs() < 0.01 && change > 2.0 * error);
        assert!(fatigue(&make(0.0)).unwrap().0.abs() < 0.01);
        assert!(fatigue(&make(0.4)[..30]).is_none());
    }

    #[test]
    fn the_wall_is_where_misses_jump() {
        // 混み具合 5〜12 は 5%、その上は 15%
        let cells: PlayCells = (2..9).map(|b| (skill::code(0, b, 1), 10_000, if b >= 6 { 1_500 } else { 500 })).collect();
        let (edge, rate) = wall([&cells].into_iter()).unwrap();
        assert_eq!(edge, 13);
        assert!((rate - 0.15).abs() < 0.01);
        let flat: PlayCells = (2..9).map(|b| (skill::code(0, b, 1), 10_000, 500)).collect();
        assert!(wall([&flat].into_iter()).is_none());
    }
}
