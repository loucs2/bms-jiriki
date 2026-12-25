//! 遊ぶ手間を減らすための付け足し。ペースの見積もり、時間に合わせた「今日のメニュー」、
//! ランプが更新できそうな曲、BMZ のフォルダが古くなったお知らせ。
//!
//! 「次の10曲」とほかのフォルダの選び方は変えない。控えも別のファイル (extras.json) に分け、
//! 設定で消したり前の版に戻したりしても、いままでの控えに影響しないようにする。

use super::Brain;
use crate::model::{History, Past};
use crate::pick::{self, Blocked, Class, Item, Pool};
use crate::settings::{self, Settings};
use crate::skill::Gauge;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// 選曲画面では並べ替えの設定で順番が変わるので、遊ぶ順番はフォルダを分けて示す
pub const STAGES: [&str; 3] = ["今日① 苦手を伸ばす", "今日② 得意を伸ばす", "今日③ 適正で叩く"];
pub const AGAIN: &str = "更新ねらい";
/// 段ごとの分類と、そこで遊ぶ時間の割合。難しい曲は、元気なうちに置く
pub const PLAN: [(Class, f64); 3] = [(Class::Weak, 0.35), (Class::Strong, 0.25), (Class::Fit, 0.40)];
/// メニューに入れる曲の長さの上限 (秒)
const LONGEST: i64 = 480;
const AGAIN_SONGS: usize = 30;
const AGAIN_FROM: f64 = 0.6;
/// 日付が変わっても、この時間の間に遊んでいたら、まだ同じ回とみなす
const SAME_SITTING: i64 = 2 * 3600;
/// ペースは、この間隔 (秒) で続けて遊んだところから計算する。長い休憩は入れない
const GAPS: std::ops::Range<i64> = 20..600;
const PACE_PLAYS: usize = 100;
const PACE_NEEDED: usize = 10;
/// フォルダにない曲がこれだけたまったら知らせる
const BEHIND: usize = 5;

/// ファイルに残す分
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    source: String,
    pub(super) menu: [Vec<Item>; 3],
    minutes: u16,
    /// メニューを作った日
    day: String,
    /// 作ったときの、いちばん新しいプレイ。曲が足りないときに、作り直しをくり返さないため
    made_after: i64,
    /// メニューの曲を最後に遊んだ時刻
    played_at: i64,
    /// メニューを最後まで終えたプレイ
    finished: i64,
    /// BMZ が最後に読んだ表の中身
    sent: Vec<String>,
}

/// ふだんの遊び方の速さ
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    pub notes_per_hour: f64,
    pub notes_per_song: f64,
    /// 曲の長さのほかにかかる時間 (選曲やリザルト)
    pub between: f64,
}

pub fn pace(history: &History, seconds: impl Fn(&str) -> Option<i64>) -> Option<Pace> {
    let hit = |p: &Past| p.counts[..8].iter().sum::<i64>() as f64;
    let (mut n, mut notes, mut time, mut songs) = (0, 0.0, 0.0, 0.0);
    for w in history.plays.windows(2).rev() {
        let gap = w[1].at - w[0].at;
        let Some(length) = seconds(&w[1].sha).filter(|_| GAPS.contains(&gap) && !w[1].course && w[1].total > 0) else { continue };
        n += 1;
        notes += hit(&w[1]);
        time += gap as f64;
        songs += length as f64 * (w[1].reached() as f64 / w[1].total as f64).min(1.0);
        if n == PACE_PLAYS {
            break;
        }
    }
    (n >= PACE_NEEDED && notes > 0.0).then(|| Pace {
        notes_per_hour: notes * 3600.0 / time,
        notes_per_song: notes / n as f64,
        between: ((time - songs) / n as f64).clamp(10.0, 180.0),
    })
}

/// 遊んだ曲をメニューから外す。始めてすぐやめたときは残す
fn settle(saved: &mut Saved, plays: &[Past]) -> bool {
    let mut changed = false;
    for p in plays.iter().filter(|p| !p.course && p.reached() * 10 >= p.total * 3) {
        for stage in &mut saved.menu {
            let before = stage.len();
            stage.retain(|i| i.sha != p.sha || p.at < i.added);
            if stage.len() < before {
                changed = true;
                saved.played_at = p.at;
                saved.finished = p.id;
            }
        }
    }
    if saved.menu.iter().any(|s| !s.is_empty()) {
        saved.finished = 0;
    }
    changed
}

/// 画面に出すときに細かく変わりすぎないようにする
fn round(value: f64, step: f64) -> f64 {
    (value / step).round() * step
}

impl Brain {
    pub(super) fn load_extras(&mut self, path: std::path::PathBuf) {
        // 壊れていても作り直せばよい
        self.extras = settings::load_json(&path).unwrap_or_default();
        self.extras_path = path;
    }

    fn save_extras(&self) {
        if !self.extras_path.as_os_str().is_empty() {
            let _ = settings::save_json(&self.extras_path, &self.extras);
        }
    }

    pub(super) fn extras_history(&mut self, source: &str) {
        if self.extras.source != source {
            self.extras = Saved { source: source.to_string(), ..Default::default() };
        }
        if settle(&mut self.extras, &self.history.plays) {
            self.save_extras();
        }
    }

    pub fn pace(&self) -> Option<Pace> {
        pace(&self.history, |sha| Some(self.charts[*self.index.get(sha)?].seconds))
    }

    /// 画面で「あと何曲・何時ごろ」を出すための数字
    pub fn pace_view(&self, settings: &Settings, now: i64) -> Value {
        match self.pace().filter(|_| settings.pace) {
            // 時刻は5分ごとにだけ変え、描き直しを減らす
            Some(p) => json!({
                "per_hour": round(p.notes_per_hour, 100.0), "per_song": round(p.notes_per_song, 10.0).max(10.0),
                "now": now / 300 * 300, "hour": settings.day_start_hour,
            }),
            None => Value::Null,
        }
    }

    /// 前の版が作った、分け方の違うメニューが残っているか
    fn menu_is_old(&self) -> bool {
        self.extras.menu.iter().zip(PLAN).any(|(stage, plan)| stage.iter().any(|i| i.class != plan.0))
    }

    fn menu_empty(&self) -> bool {
        self.extras.menu.iter().all(Vec::is_empty)
    }

    /// メニューを作り直すときか
    pub(super) fn menu_due(&self, settings: &Settings, now: i64) -> bool {
        let e = &self.extras;
        let today = &self.history.today;
        let newest = self.history.plays.last().map_or(0, |p| p.id);
        if e.minutes != settings.menu_minutes || self.menu_is_old() {
            return true;
        }
        if settings.menu_minutes == 0 || today.is_empty() {
            return false;
        }
        let before = self.history.plays.iter().rev().find(|p| p.day != *today);
        (self.menu_empty() && e.made_after != newest) || (e.day != *today && before.is_none_or(|p| now - p.at >= SAME_SITTING))
    }

    pub(super) fn fill_extras(&mut self, pool: &Pool, settings: &Settings, now: i64) {
        self.again = if settings.again_folder { self.again_songs(pool, settings, now) } else { Vec::new() };
        let before = self.extras.clone();
        let index = &self.index;
        for stage in &mut self.extras.menu {
            stage.retain(|i| index.contains_key(&i.sha));
        }
        if self.menu_due(settings, now) {
            self.make_menu(pool, settings, now);
        }
        for stage in 0..STAGES.len() {
            let goals: Vec<_> = self.extras.menu[stage].iter().map(|i| self.advice(i).map(|a| a.goal)).collect();
            for (item, goal) in self.extras.menu[stage].iter_mut().zip(goals) {
                item.goal = goal;
            }
        }
        if self.extras != before {
            self.save_extras();
        }
    }

    pub fn remake_menu(&mut self, settings: &Settings) {
        self.extras.menu = Default::default();
        self.extras.made_after = 0;
        self.settings_changed_extras();
        self.fill(settings, crate::now_unix());
    }

    /// メニューの長さなどが変わったとき。ほかのフォルダの曲はそのままにする
    pub fn settings_changed_extras(&mut self) {
        self.stale = true;
    }

    fn make_menu(&mut self, pool: &Pool, settings: &Settings, now: i64) {
        self.extras.menu = Default::default();
        self.extras.minutes = settings.menu_minutes;
        self.extras.day = self.history.today.clone();
        self.extras.made_after = self.history.plays.last().map_or(0, |p| p.id);
        let budget = f64::from(settings.menu_minutes) * 60.0;
        if budget == 0.0 {
            return;
        }
        let between = self.pace().map_or(40.0, |p| p.between);
        let mut blocked = Blocked::new(&self.saved, &self.history, &self.charts, &self.index, now, settings.recommend_skip_days);
        for item in &self.saved.tomorrow {
            blocked.add(&item.sha, self.index.get(&item.sha).map(|i| self.charts[*i].title.clone()));
        }
        let Some(rng) = &mut self.rng else { return };
        let mut left = PLAN.map(|p| p.1 * budget);
        let (mut total, mut n) = (0.0, 0);
        // 残り時間のいちばん多い分類から、1曲ずつ足す
        while total + if n > 0 { total / n as f64 / 2.0 } else { 0.0 } < budget {
            let k = (0..PLAN.len()).max_by(|a, b| left[*a].total_cmp(&left[*b])).unwrap_or(0);
            if left[k] == f64::MIN {
                break;
            }
            let mut one = Vec::new();
            pick::fill(&mut one, &[(PLAN[k].0, 1)], pool, &self.charts, &mut blocked, settings.recommend_tabled_only, now, rng);
            let Some(item) = one.pop() else {
                left[k] = f64::MIN;
                continue;
            };
            let length = self.charts[self.index[&item.sha]].seconds;
            if length > LONGEST {
                continue;
            }
            let time = length as f64 + between;
            (left[k], total, n) = (left[k] - time, total + time, n + 1);
            self.extras.menu[k].push(item);
        }
        // どの段も、やさしい曲から始めて指を慣らす
        for stage in &mut self.extras.menu {
            let rate = |i: &Item| self.index.get(&i.sha).and_then(|i| self.looks[*i]).map_or(0.0, |l| l.rate);
            stage.sort_by(|a, b| rate(a).total_cmp(&rate(b)));
        }
    }

    /// 前に遊んだ曲のうち、いまの実力ならランプが上がりそうな曲。見込みの高い順
    fn again_songs(&self, pool: &Pool, settings: &Settings, now: i64) -> Vec<Item> {
        let Some(model) = &self.model else { return Vec::new() };
        let mut last: HashMap<&str, i64> = HashMap::new();
        for p in self.history.plays.iter().filter(|p| !p.course) {
            last.insert(&p.sha, p.at);
        }
        let recent = now - settings.recommend_skip_days.max(1) * 86_400;
        let mut found: Vec<(f64, usize)> = last
            .into_iter()
            .filter(|(sha, at)| *at <= recent && !self.saved.skipped.contains_key(*sha))
            .filter_map(|(sha, _)| {
                let i = *self.index.get(sha)?;
                let (chart, look) = (&self.charts[i], self.looks[i]?);
                let lamp = self.history.lamps.get(sha).copied().unwrap_or(0);
                let chance = |g| model.chance(g, chart.total, chart.notes as f64, look.rate);
                let best = [(Gauge::Easy, 4), (Gauge::Normal, 5), (Gauge::Hard, 6)].into_iter().filter(|(_, rank)| *rank > lamp).map(|(g, _)| chance(g));
                Some((best.fold(0.0, f64::max), i)).filter(|f| f.0 >= AGAIN_FROM)
            })
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let item = |i: usize| {
            let (chart, look) = (&self.charts[i], self.looks[i]?);
            Some(Item { sha: chart.sha.clone(), class: pool.class_of(i, chart, &look, model, &self.history), added: now, goal: None })
        };
        found.into_iter().take(AGAIN_SONGS).filter_map(|f| item(f.1)).collect()
    }

    /// 表に足す曲。(フォルダ名, 曲)
    pub(super) fn extra_rows(&self) -> impl Iterator<Item = (&'static str, &Item)> {
        let menu = STAGES.iter().zip(&self.extras.menu).flat_map(|(name, stage)| stage.iter().map(|i| (*name, i)));
        menu.chain(self.again.iter().map(|i| (AGAIN, i)))
    }

    /// BMZ が表を読んだら、その中身を控える
    pub fn table_sent(&mut self, songs: &Value) {
        let line = |s: &Value| Some(format!("{}:{}", s["level"].as_str()?, s["sha256"].as_str()?));
        self.extras.sent = songs.as_array().into_iter().flatten().filter_map(line).collect();
        self.save_extras();
    }

    /// BMZ のフォルダにまだない曲の数。知らせるほどでなければ None
    fn behind(&self, shown: &[Value]) -> Option<usize> {
        // 一度も読みに来ていないときは、分からないので黙っておく
        if self.extras.sent.is_empty() {
            return None;
        }
        let sent: HashSet<&str> = self.extras.sent.iter().map(String::as_str).collect();
        // 「更新ねらい」は毎回少しずつ変わるので数えない
        let queue = self.saved.queue.iter().map(|i| (super::NEXT_FOLDER, i));
        let shelf = self.saved.shelf.iter().map(|i| (i.class.folder(), i));
        let menu = self.extra_rows().filter(|r| r.0 != AGAIN);
        let new = queue.chain(shelf).chain(menu).filter(|(level, i)| !sent.contains(format!("{level}:{}", i.sha).as_str())).count();
        let known: HashSet<&str> = sent.iter().filter_map(|s| s.rsplit_once(':')).map(|s| s.1).collect();
        let missing = shown.iter().filter_map(|s| s["sha"].as_str()).any(|sha| !known.contains(sha));
        (new >= BEHIND || missing).then_some(new.max(1))
    }

    /// いま、メニューを順番に遊んでいるところか
    fn following_menu(&self, now: i64) -> bool {
        let plays = &self.history.plays;
        let third = plays.len().checked_sub(3).map_or(0, |i| plays[i].at);
        !self.menu_empty() && self.extras.played_at > 0 && self.extras.played_at >= third && self.extras.played_at > now - 3600
    }

    /// 次に遊ぶ曲。メニューの途中なら、その続きを出す
    pub fn upcoming(&self, n: usize, now: i64) -> Vec<Value> {
        if self.following_menu(now) {
            self.extras.menu.iter().flatten().filter_map(|i| self.advice(i)).map(|a| a.view).take(n).collect()
        } else {
            self.next_songs(n)
        }
    }

    /// 選曲の表示に出す中身
    pub fn overlay_select(&self, settings: &Settings, now: i64) -> Option<Value> {
        let menu = &self.extras.menu;
        let following = self.following_menu(now);
        let next = self.upcoming(3, now);
        if next.is_empty() {
            return None;
        }
        let stage = menu.iter().position(|s| !s.is_empty()).filter(|_| following);
        Some(json!({
            "scene": "select", "registered": self.is_registered(),
            "menu": stage.map(|s| json!({ "stage": STAGES[s], "left": menu[s].len() })),
            "behind": self.behind(&next).filter(|_| settings.f5_note && self.is_registered()),
            "next": next,
        }))
    }

    pub fn finished_menu(&self, play: i64) -> bool {
        play != 0 && self.extras.finished == play
    }

    /// ツールの画面に出す中身
    pub(super) fn extras_view(&self) -> Value {
        let between = self.pace().map_or(40.0, |p| p.between);
        let songs = |items: &[Item]| items.iter().filter_map(|i| self.advice(i)).map(|a| a.view).collect::<Vec<_>>();
        let stages: Vec<Value> = STAGES
            .iter()
            .zip(&self.extras.menu)
            .map(|(name, items)| {
                let time: f64 = items.iter().filter_map(|i| self.index.get(&i.sha)).map(|i| self.charts[*i].seconds as f64 + between).sum();
                json!({ "name": name, "minutes": (time / 60.0).round(), "songs": songs(items) })
            })
            .collect();
        json!({ "minutes": self.extras.minutes, "stages": stages, "again": songs(&self.again) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(id: i64, at: i64, sha: &str, hit: i64) -> Past {
        let mut counts = [0; 12];
        counts[0] = hit;
        Past { id, at, sha: sha.into(), total: 1000, counts, day: "2026-12-22".into(), ..Default::default() }
    }

    #[test]
    fn the_pace_leaves_out_long_breaks() {
        // 1曲1000ノーツ・120秒を、150秒ごとに遊ぶ。途中に1時間の休憩
        let mut at = 0;
        let plays: Vec<Past> = (0..21).map(|i| { at += if i == 10 { 3600 } else { 150 }; play(i, at, "a", 1000) }).collect();
        let history = History { plays, ..Default::default() };
        let p = pace(&history, |_| Some(120)).unwrap();
        assert_eq!((p.notes_per_hour, p.notes_per_song, p.between), (24_000.0, 1000.0, 30.0));
        let few = History { plays: history.plays[..8].to_vec(), ..Default::default() };
        assert_eq!(pace(&few, |_| Some(120)), None);
        assert_eq!(pace(&History::default(), |_| None), None);
    }

    #[test]
    fn played_songs_leave_the_menu_and_the_last_one_finishes_it() {
        let item = |sha: &str| Item { sha: sha.into(), class: Class::Fit, added: 100, goal: None };
        let mut saved = Saved { menu: [vec![item("a")], vec![], vec![item("b")]], ..Default::default() };
        // 作る前のプレイと、すぐやめたプレイでは外さない
        assert!(!settle(&mut saved, &[play(1, 50, "a", 1000), play(2, 200, "a", 100)]));
        assert!(settle(&mut saved, &[play(3, 300, "a", 900)]));
        assert_eq!((saved.menu[0].len(), saved.menu[2].len(), saved.played_at, saved.finished), (0, 1, 300, 0));
        assert!(settle(&mut saved, &[play(3, 300, "a", 900), play(4, 500, "b", 1000)]));
        assert_eq!((saved.played_at, saved.finished), (500, 4));
    }
}
