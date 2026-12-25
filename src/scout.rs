//! 持っている譜面と過去のプレイを裏で少しずつ調べ、おすすめを用意しておく係。
//!
//! BMZ が前に出ている間 (遊んでいる間) は、譜面を調べるのを休む。調べた結果は
//! ツールのフォルダに控えておき、次からは増えた分だけを調べる。

use crate::model::{Chart, History, Past};
use crate::day;
use crate::growth;
use crate::radar;
use crate::skin::Link;
use crate::pick::{self, Blocked, Class, Pool, Rng, Saved};
use crate::settings::{self, Settings};
use crate::skill::{self, ChartCells, Look, Model, PlayCells, Sample};
use crate::{now_unix, replay, win, App};
use bmz_chart::model::PlayableChart;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// 実力の計算に使う記録の範囲。10日で重みが半分になるので、これより古い分はほぼ影響しない
const WINDOW_DAYS: i64 = 60;
const WINDOW_PLAYS: usize = 800;
/// レーダーを続けて測る数。BMZ が前に出たら、0.1秒ほどで休めるようにする
const RADARS_AT_ONCE: usize = 24;
/// リプレイが遅れて書かれるのを待つ時間
const REPLAY_WAIT: i64 = 120;
/// 遊び終えたばかりの曲は、BMZ が前に出ていてもすぐ調べる (0.1秒ほどで終わる)
const JUST_PLAYED: i64 = 300;

#[path = "extras.rs"]
mod extras;
pub use extras::PLAN;
#[path = "shape.rs"]
pub mod shape;

type Key = [u8; 32];

fn key_of(sha: &str) -> Option<Key> {
    let mut out = [0; 32];
    if sha.len() != 64 || !sha.is_ascii() {
        return None;
    }
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&sha[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// プレイの目印。譜面・番号・時刻がすべて同じときだけ、同じプレイとみなす
fn play_key(p: &Past) -> Key {
    let mut out = key_of(&p.sha).unwrap_or_default();
    out[16..24].copy_from_slice(&p.id.to_le_bytes());
    out[24..].copy_from_slice(&p.at.to_le_bytes());
    out
}

/// 調べた結果の控え。後ろに足していくだけのファイル
struct Cache {
    path: PathBuf,
    waiting: Vec<u8>,
}

impl Cache {
    fn magic(version: u32) -> [u8; 16] {
        let mut out = *b"BMS-JIRIKI\0\0\0\0\0\0";
        out[12..].copy_from_slice(&version.to_le_bytes());
        out
    }

    /// 読めたところまでを返す。書きかけで終わっていたら、そこから後ろは捨てる
    fn open(path: PathBuf, version: u32) -> (Self, HashMap<Key, Vec<u32>>) {
        let bytes = std::fs::read(&path).unwrap_or_default();
        let mut found = HashMap::new();
        let mut good = 0;
        if bytes.starts_with(&Self::magic(version)) {
            good = 16;
            while let Some(head) = bytes.get(good..good + 36) {
                let len = u32::from_le_bytes(head[32..].try_into().unwrap()) as usize;
                let Some(body) = bytes.get(good + 36..good + 36 + len.saturating_mul(4)) else { break };
                let words = body.chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect();
                found.insert(head[..32].try_into().unwrap(), words);
                good += 36 + len * 4;
            }
        }
        if good < bytes.len() || bytes.is_empty() {
            let kept = if good == 0 { Self::magic(version).to_vec() } else { bytes[..good].to_vec() };
            let _ = std::fs::write(&path, kept);
        }
        (Self { path, waiting: Vec::new() }, found)
    }

    fn add(&mut self, key: &Key, words: &[u32]) {
        self.waiting.extend(key);
        self.waiting.extend((words.len() as u32).to_le_bytes());
        self.waiting.extend(words.iter().flat_map(|w| w.to_le_bytes()));
    }

    /// 控えられなくても、次の起動で調べ直すだけなので続ける
    fn flush(&mut self) {
        if self.waiting.is_empty() {
            return;
        }
        let _ = std::fs::OpenOptions::new().write(true).open(&self.path).and_then(|mut f| {
            f.seek(SeekFrom::End(0))?;
            f.write_all(&self.waiting)
        });
        self.waiting.clear();
    }
}

fn pack_chart(cells: &ChartCells) -> Vec<u32> {
    cells.iter().flat_map(|c| [c.0, c.1]).collect()
}
fn unpack_chart(words: &[u32]) -> ChartCells {
    words.chunks_exact(2).map(|w| (w[0], w[1])).collect()
}
fn pack_play(cells: &PlayCells) -> Vec<u32> {
    cells.iter().flat_map(|c| [c.0, c.1, c.2]).collect()
}
fn unpack_play(words: &[u32]) -> PlayCells {
    words.chunks_exact(3).map(|w| (w[0], w[1], w[2])).collect()
}

#[derive(Default)]
pub struct Brain {
    charts: Arc<Vec<Chart>>,
    index: HashMap<String, usize>,
    library_error: Option<String>,
    /// BMZ に登録された、このツールの表の場所
    registered: Option<String>,
    history: Arc<History>,
    /// 記録を一度でも受け取ったか。受け取る前に「記録が足りない」と出さないため
    has_history: bool,
    chart_cells: HashMap<String, ChartCells>,
    chart_failed: HashSet<String>,
    play_cells: HashMap<Key, PlayCells>,
    play_failed: HashSet<Key>,
    /// 計算し直す必要がある
    stale: bool,
    model: Option<Model>,
    /// 実力の計算に使える記録の数 (足りないときだけ)
    short: Option<usize>,
    looks: Vec<Option<Look>>,
    counts: [usize; pick::SHELF.len()],
    ready: bool,
    paused: bool,
    saved: Saved,
    saved_path: PathBuf,
    rng: Option<Rng>,
    extras: extras::Saved,
    extras_path: PathBuf,
    /// 「更新ねらい」のフォルダの曲。計算し直すたびに選び直すので、控えない
    again: Vec<pick::Item>,
    /// 譜面ごとのレーダーと、まだファイルに控えていない分
    radars: HashMap<String, radar::Raw>,
    radars_new: Vec<String>,
    radar_failed: HashSet<String>,
    radars_done: bool,
}

impl Brain {
    pub fn set_library(&mut self, catalog: Result<Vec<Chart>, String>, registered: Option<String>) {
        self.registered = registered;
        // 選曲画面で表を更新しただけなら、曲は変わっていない
        if self.library_error.is_none() && catalog.as_ref().is_ok_and(|c| !c.is_empty() && *c == *self.charts) {
            return;
        }
        self.stale = true;
        match catalog {
            Ok(charts) => {
                self.index = charts.iter().enumerate().map(|(i, c)| (c.sha.clone(), i)).collect();
                self.charts = Arc::new(charts);
                self.chart_failed.clear();
                self.radar_failed.clear();
                self.radars_done = false;
                self.library_error = None;
            }
            Err(e) => self.library_error = Some(e),
        }
        // 譜面と見積もりは、いつも同じ数だけ並べる。計算し直すまでは、選び直しもしない
        self.looks = vec![None; self.charts.len()];
        self.ready = false;
    }

    /// 新しい記録を渡す。用意した曲を遊んでいたら、一覧から外す
    pub fn set_history(&mut self, history: Arc<History>, source: &str) {
        if self.saved.source != source {
            self.saved = Saved { source: source.to_string(), ..Default::default() };
        }
        if !std::mem::replace(&mut self.has_history, true) {
            self.stale = true;
        }
        if *self.history == *history {
            return;
        }
        self.history = history;
        self.stale = true;
        self.extras_history(source);
        if pick::settle(&mut self.saved, &self.history.plays) {
            self.save();
        }
    }

    /// 設定が変わったとき、条件に合わなくなった曲を外して選び直す
    pub fn settings_changed(&mut self) {
        self.saved.queue.clear();
        self.saved.shelf.clear();
        self.saved.tomorrow.clear();
        self.stale = true;
    }

    fn save(&self) {
        if !self.saved_path.as_os_str().is_empty() {
            let _ = settings::save_json(&self.saved_path, &self.saved);
        }
    }

    fn recent_plays(&self, now: i64) -> impl Iterator<Item = &Past> {
        self.history.plays.iter().rev().take(WINDOW_PLAYS).take_while(move |p| p.at > now - WINDOW_DAYS * 86_400)
    }

    /// 次に調べるプレイ。新しい順
    fn next_play(&self, now: i64, resting: bool) -> Option<Past> {
        self.recent_plays(now)
            .take_while(|p| !resting || p.at > now - JUST_PLAYED - p.total / 5)
            .find(|p| {
                let key = play_key(p);
                !self.play_cells.contains_key(&key) && !self.play_failed.contains(&key)
            })
            .cloned()
    }

    fn is_known(&self, sha: &str) -> bool {
        self.chart_cells.contains_key(sha) || self.chart_failed.contains(sha)
    }

    /// 次に調べる譜面。難易度表にある曲が先
    fn next_chart(&self) -> Option<Chart> {
        let find = |tabled: bool| self.charts.iter().find(|c| c.tabled == tabled && !self.is_known(&c.sha)).cloned();
        find(true).or_else(|| find(false))
    }

    fn progress(&self, tabled_only: bool) -> (usize, usize) {
        let all = self.charts.iter().filter(|c| c.tabled || !tabled_only);
        let (mut known, mut total) = (0, 0);
        for c in all {
            total += 1;
            known += usize::from(self.is_known(&c.sha));
        }
        (known, total)
    }

    /// 計算し直す意味があるか。まだ調べられないものを待っている間は、同じ計算をくり返さない
    fn wants_refresh(&self, settings: &Settings, now: i64) -> bool {
        self.stale
            || (!self.ready && (self.all_known(settings, now) || (self.short.is_none() && self.nearly_known(settings, now))))
            // 日付が変わったら、BMZ から離れているときにメニューを作り直す
            || (self.ready && self.model.is_some() && !self.paused && self.menu_due(settings, now))
    }

    fn all_known(&self, settings: &Settings, now: i64) -> bool {
        let (known, total) = self.progress(settings.recommend_tabled_only);
        self.has_history && total > 0 && known == total && self.next_play(now, false).is_none()
    }

    /// BMZ が前にある間は、残りを調べるのがずっと後になる。ほとんどそろっているなら、残りを待たずに選ぶ。
    /// 残りは BMZ から離れたときに調べて、計算し直す
    fn nearly_known(&self, settings: &Settings, now: i64) -> bool {
        let (known, total) = self.progress(settings.recommend_tabled_only);
        let (mut plays_known, mut plays) = (0, 0);
        for p in self.recent_plays(now) {
            let key = play_key(p);
            plays += 1;
            plays_known += usize::from(self.play_cells.contains_key(&key) || self.play_failed.contains(&key));
        }
        self.paused && self.has_history && total > 0 && known * 10 >= total * 9 && plays_known * 10 >= plays * 9
    }

    fn refresh(&mut self, settings: &Settings, now: i64) {
        self.stale = false;
        let samples: Vec<Sample<'_>> = self
            .recent_plays(now)
            .filter(|p| !p.course)
            .filter_map(|p| {
                let cells = self.play_cells.get(&play_key(p))?;
                Some(Sample { sha: &p.sha, at: p.at, cells, counts: p.counts })
            })
            .collect();
        let fitted = Model::fit(&samples);
        self.ready = self.all_known(settings, now) || (fitted.is_ok() && self.nearly_known(settings, now));
        match fitted {
            Ok(model) => {
                self.looks = self
                    .charts
                    .iter()
                    .map(|c| self.chart_cells.get(&c.sha).map(|cells| model.look(&c.sha, cells)))
                    .collect();
                (self.model, self.short) = (Some(model), None);
            }
            Err(n) => (self.model, self.short) = (None, Some(n)),
        }
        self.fill(settings, now);
    }

    fn fill(&mut self, settings: &Settings, now: i64) {
        let Some(model) = self.model.as_ref().filter(|_| self.ready) else { return };
        let before = self.saved.clone();
        pick::turn_day(&mut self.saved, &self.history.today);
        self.saved.skipped.retain(|_, at| *at > now - 30 * 86_400);
        let pool = Pool::build(&self.charts, &self.looks, model, &self.history);
        self.counts = pick::SHELF.map(|s| pool.count(s.0));
        let days = settings.recommend_skip_days;
        // 実力やスコアが伸びて合わなくなった曲と、もう手元にない曲は入れ替える
        let fits = |item: &pick::Item| {
            self.index.get(&item.sha).is_some_and(|&i| {
                self.looks[i].is_some_and(|look| pool.keeps(item, &self.charts[i], &look, model, &self.history, now))
            })
        };
        self.saved.queue.retain(fits);
        // 明日の曲は、今日の結果で実力の見積もりが変わって分類に合わなくなったら入れ替える
        self.saved.tomorrow.retain(|t| self.index.get(&t.sha).is_some_and(|i| pool.holds(*i, t.class)));
        let mut blocked = Blocked::new(&self.saved, &self.history, &self.charts, &self.index, now, days);
        for item in &self.saved.tomorrow {
            blocked.add(&item.sha, self.index.get(&item.sha).map(|i| self.charts[*i].title.clone()));
        }
        let rng = self.rng.get_or_insert_with(|| {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            Rng(t.map_or(1, |d| d.as_nanos() as u64))
        });
        let tabled = settings.recommend_tabled_only;
        pick::fill(&mut self.saved.queue, &pick::MIX, &pool, &self.charts, &mut blocked, tabled, now, rng);
        // 表の曲は10曲の後に決める。10曲に入った曲や、条件に合わなくなった曲は外す
        let (queue, history) = (&self.saved.queue, &self.history);
        let recent: HashSet<&str> =
            history.plays.iter().rev().take_while(|p| p.at > now - days * 86_400).map(|p| p.sha.as_str()).collect();
        self.saved.shelf.retain(|item| {
            pick::SHELF.iter().any(|s| s.0 == item.class) && fits(item) && !queue.iter().any(|q| q.sha == item.sha)
                && !recent.contains(item.sha.as_str())
        });
        for item in &self.saved.shelf {
            blocked.add(&item.sha, self.index.get(&item.sha).map(|i| self.charts[*i].title.clone()));
        }
        pick::fill(&mut self.saved.shelf, &pick::SHELF, &pool, &self.charts, &mut blocked, tabled, now, rng);
        // フォルダの中は、やさしい曲から順に並べる
        let rate = |item: &pick::Item| self.index.get(&item.sha).and_then(|i| self.looks[*i]).map_or(0.0, |l| l.rate);
        self.saved.shelf.sort_by(|a, b| rate(a).total_cmp(&rate(b)));
        self.saved.tomorrow.retain(|t| !recent.contains(t.sha.as_str()));
        pick::fill(&mut self.saved.tomorrow, &pick::MIX, &pool, &self.charts, &mut blocked, tabled, now, rng);
        let goals = |items: &[pick::Item]| -> Vec<_> { items.iter().map(|i| self.advice(i).map(|a| a.goal)).collect() };
        let (queue, shelf) = (goals(&self.saved.queue), goals(&self.saved.shelf));
        let tomorrow = goals(&self.saved.tomorrow);
        let items = self.saved.queue.iter_mut().zip(queue).chain(self.saved.shelf.iter_mut().zip(shelf));
        for (item, goal) in items.chain(self.saved.tomorrow.iter_mut().zip(tomorrow)) {
            item.goal = goal;
        }
        if self.saved != before {
            self.save();
        }
        self.fill_extras(&pool, settings, now);
    }

    fn advice(&self, item: &pick::Item) -> Option<pick::Advice> {
        let at = *self.index.get(&item.sha)?;
        let look = (*self.looks.get(at)?)?;
        let cells = self.chart_cells.get(&item.sha)?;
        let mut advice = pick::advise(&self.charts[at], &look, cells, item.class, self.model.as_ref()?, &self.history);
        advice.view["radar"] = self.radar_of(&item.sha);
        Some(advice)
    }

    pub fn skip(&mut self, sha: &str, settings: &Settings) {
        let now = now_unix();
        if let Some(i) = self.saved.queue.iter().position(|q| q.sha == sha) {
            self.saved.queue.remove(i);
            self.saved.skipped.insert(sha.to_string(), now);
            let next = self.saved.queue.len();
            self.fill(settings, now);
            // 足した曲を、外した曲があった場所に入れる
            if self.saved.queue.len() > next {
                let item = self.saved.queue.remove(next);
                self.saved.queue.insert(i, item);
            }
            self.save();
        }
    }

    /// 選び直す。all なら選曲画面の表の曲も
    pub fn shuffle(&mut self, settings: &Settings, all: bool) {
        // 外した曲がそのまま戻らないように、いまの曲を避けて選ぶ
        let mut old = std::mem::take(&mut self.saved.queue);
        if all {
            old.append(&mut self.saved.shelf);
        }
        let kept = self.saved.skipped.clone();
        let now = now_unix();
        self.saved.skipped.extend(old.into_iter().map(|i| (i.sha, now)));
        self.fill(settings, now);
        self.saved.skipped = kept;
        self.save();
    }

    /// 「明日やる曲」だけを選び直す
    pub fn shuffle_tomorrow(&mut self, settings: &Settings) {
        let old = std::mem::take(&mut self.saved.tomorrow);
        let (kept, now) = (self.saved.skipped.clone(), now_unix());
        self.saved.skipped.extend(old.into_iter().map(|i| (i.sha, now)));
        self.fill(settings, now);
        self.saved.skipped = kept;
        self.save();
    }

    /// 1日のまとめ。記録をまだ読んでいなければ None
    pub fn day(&self, wanted: Option<&str>, goal: i64) -> Option<Value> {
        if !self.has_history {
            return None;
        }
        let title = |sha: &str| {
            let c = &self.charts[*self.index.get(sha)?];
            Some(([c.title.as_str(), c.subtitle.as_str()].join(" ").trim().to_string(), c.levels.clone()))
        };
        let day = day::choose(&self.history, wanted);
        let mut out = day::view(&self.history, day, goal, title, |p| self.play_cells.get(&play_key(p)));
        // リプレイを調べ終えるまでは、苦手の数字がまだ変わる
        out["pending"] = json!(self.history.plays.iter().rev().take_while(|p| p.day.as_str() >= day).any(|p| {
            let key = play_key(p);
            p.day == day && !self.play_cells.contains_key(&key) && !self.play_failed.contains(&key) && p.at > now_unix() - WINDOW_DAYS * 86_400
        }));
        Some(out)
    }

    /// 「地力の上げ方」。まだ見積もれないときは None
    pub fn growth(&self, settings: &Settings) -> Option<Value> {
        let model = self.model.as_ref().filter(|_| self.ready)?;
        let mut notes: HashMap<Class, (f64, f64)> = HashMap::new();
        for item in self.saved.shelf.iter().chain(&self.saved.queue) {
            let n = notes.entry(item.class).or_default();
            (n.0, n.1) = (n.0 + self.charts[*self.index.get(&item.sha)?].notes as f64, n.1 + 1.0);
        }
        let pool = Pool::build(&self.charts, &self.looks, model, &self.history);
        let material = growth::Material {
            history: &self.history,
            charts: &self.charts,
            index: &self.index,
            looks: &self.looks,
            pool: &pool,
            model,
            goal: settings.goal,
            notes: notes.into_iter().map(|(c, (sum, n))| (c, sum / n)).collect(),
        };
        Some(growth::view(&material, |p| self.play_cells.get(&play_key(p))))
    }

    /// 今日より前で、最後に遊んだ日
    pub fn last_day(&self) -> Option<&str> {
        self.history.plays.iter().rev().map(|p| p.day.as_str()).find(|d| *d < self.history.today.as_str())
    }

    pub fn last_play_at(&self, day: &str) -> Option<i64> {
        self.history.plays.iter().rev().find(|p| p.day == day).map(|p| p.at)
    }

    /// 「次の10曲」の、はじめの何曲か
    fn next_songs(&self, n: usize) -> Vec<Value> {
        self.saved.queue.iter().take(n).filter_map(|i| self.advice(i)).map(|a| a.view).collect()
    }

    /// 用意した曲を遊んだプレイなら、目標と比べた結果
    pub fn done(&self, play: i64) -> Option<Value> {
        self.saved.done.as_ref().filter(|d| d.play_id == play).map(|d| {
            json!({
                "play_id": d.play_id, "lamp_ok": d.lamp_ok, "bp_ok": d.bp_ok, "bp": d.goal.bp, "ex": d.goal.ex, "ex_ok": d.ex_ok,
                "lamp": d.goal.lamp.map(|l| crate::model::LAMPS[l].1),
            })
        })
    }

    pub fn is_registered(&self) -> bool {
        self.registered.is_some()
    }

    /// 調べ物がすべて終わっているか
    pub fn settled(&self) -> bool {
        self.ready && !self.stale
    }

    /// BMZ の選曲画面に出す表の中身。まだ出せないときは None (BMZ は前の表を残す)
    pub fn table(&self) -> Option<Value> {
        let row = |item: &pick::Item, level: &str| {
            let chart = &self.charts[*self.index.get(&item.sha)?];
            let title = [chart.title.as_str(), chart.subtitle.as_str()].join(" ");
            Some(json!({ "level": level, "sha256": chart.sha, "title": title.trim(), "artist": chart.artist }))
        };
        let queue = self.saved.queue.iter().filter_map(|i| row(i, NEXT_FOLDER));
        let shelf = self.saved.shelf.iter().filter_map(|i| row(i, i.class.folder()));
        let extra = self.extra_rows().filter_map(|(level, i)| row(i, level));
        let rows: Vec<Value> = extra.chain(queue).chain(shelf).collect();
        (!rows.is_empty()).then(|| Value::Array(rows))
    }

    pub fn view(&self, settings: &Settings) -> Value {
        if let Some(e) = &self.library_error {
            return json!({ "state": "error", "message": e });
        }
        if let Some(n) = self.short.filter(|_| self.ready) {
            return json!({ "state": "few", "have": n, "need": skill::MIN_SAMPLES });
        }
        // 新しい曲を調べている間も、前に選んだ曲が出せるなら出しておく
        let queue: Vec<Value> = self.saved.queue.iter().filter_map(|i| self.advice(i)).map(|a| a.view).collect();
        let model = match &self.model {
            Some(m) if self.ready || !queue.is_empty() => m,
            _ => {
                let (known, total) = self.progress(settings.recommend_tabled_only);
                let (mut plays_known, mut plays) = (0, 0);
                for p in self.recent_plays(now_unix()) {
                    let key = play_key(p);
                    plays += 1;
                    plays_known += usize::from(self.play_cells.contains_key(&key) || self.play_failed.contains(&key));
                }
                // 1プレイを調べる手間は、譜面のおよそ5枚分
                let (known, total) = (known + plays_known * 5, total + plays * 5);
                // 細かく変えると画面の描き直しが増えるので、1%刻みにする
                let percent = known * 100 / total.max(1);
                return json!({ "state": "preparing", "percent": percent, "charts": self.charts.len(), "paused": self.paused });
            }
        };
        json!({
            "state": "ready",
            "queue": queue,
            "shelf": self.saved.shelf.iter().filter_map(|i| self.advice(i)).map(|a| a.view).collect::<Vec<_>>(),
            "tomorrow": self.saved.tomorrow.iter().filter_map(|i| self.advice(i)).map(|a| a.view).collect::<Vec<_>>(),
            "registered": self.registered,
            "weak": model.weaknesses().into_iter().take(4)
                .map(|w| json!({ "name": w.name, "times": (w.times * 10.0).round() / 10.0 })).collect::<Vec<_>>(),
            "strong": model.strengths(),
            "samples": model.samples,
            "counts": self.counts,
            "extras": self.extras_view(),
            "done": self.saved.done.as_ref().and_then(|d| self.done(d.play_id)),
        })
    }
}

fn read_play(dir: &Path, play: &Past, locations: &[String]) -> Result<PlayCells, String> {
    let recorded = play.replay_path.as_deref().filter(|p| !p.is_empty()).ok_or("リプレイなし")?;
    let file = replay::replay_file(dir, recorded).ok_or("場所が違う")?;
    let played = replay::reproduce(replay::load(&file)?, &play.sha, locations)?;
    let got = crate::analysis::counts(&played);
    let differ: i64 = got.iter().zip(play.counts).map(|(a, b)| (a - b).abs()).sum();
    // 判定を正しく再現できていないプレイは、実力の計算に入れない
    if differ > (play.total * 3 / 100).max(5) {
        return Err("記録と合わない".to_string());
    }
    Ok(skill::played_cells(&played))
}

fn open_chart(chart: &Chart) -> Option<PlayableChart> {
    let found = chart.locations.iter().find_map(|l| replay::chart_as_written(l, &chart.sha).ok())?;
    // プレイ中に変化する譜面は、書かれたとおりには出てこない
    found.metadata.conditional.is_none().then_some(found)
}

struct Scout {
    app: Arc<App>,
    charts: Cache,
    plays: Cache,
    radars: Cache,
    skin: Link,
}

impl Scout {
    fn new(app: Arc<App>, dir: &Path) -> Self {
        let (charts, known_charts) = Cache::open(dir.join("charts.cache"), skill::CELLS_VERSION);
        let (plays, known_plays) = Cache::open(dir.join("plays.cache"), skill::CELLS_VERSION);
        let (radars, known_radars) = Cache::open(dir.join("radar.cache"), radar::VERSION);
        // 壊れていても選び直せばよい
        let saved = settings::load_json(&dir.join("picks.json")).unwrap_or_default();
        let mut brain = app.brain();
        let sha_of = |key: &Key| key.iter().map(|b| format!("{b:02x}")).collect::<String>();
        for (key, words) in known_charts {
            let sha = sha_of(&key);
            brain.chart_cells.insert(sha, unpack_chart(&words));
        }
        brain.play_cells = known_plays.into_iter().map(|(k, w)| (k, unpack_play(&w))).collect();
        brain.load_radars(known_radars.into_iter().map(|(k, w)| (sha_of(&k), w)));
        brain.saved_path = dir.join("picks.json");
        brain.saved = saved;
        brain.load_extras(dir.join("extras.json"));
        drop(brain);
        Self { app, charts, plays, radars, skin: Link::default() }
    }

    /// 仕事を1つする。することがなければ false
    fn step(&mut self, resting: bool) -> bool {
        let now = now_unix();
        let Some(dir) = self.app.profile_dir.lock().unwrap().clone() else { return false };
        let settings = self.app.settings.lock().unwrap().clone();
        let (play, locations) = {
            let mut brain = self.app.brain();
            brain.paused = resting;
            let play = brain.next_play(now, resting);
            let at = play.as_ref().and_then(|p| brain.index.get(&p.sha));
            let locations = at.map(|i| brain.charts[*i].locations.clone()).unwrap_or_default();
            (play, locations)
        };
        if let Some(play) = play {
            let key = play_key(&play);
            let result = quietly(|| read_play(&dir, &play, &locations));
            let mut brain = self.app.brain();
            match result {
                Some(Ok(cells)) => {
                    self.plays.add(&key, &pack_play(&cells));
                    brain.play_cells.insert(key, cells);
                    brain.stale = true;
                }
                _ if now - play.at < REPLAY_WAIT => {
                    drop(brain);
                    std::thread::sleep(Duration::from_secs(1));
                }
                _ => {
                    brain.play_failed.insert(key);
                    brain.stale = true;
                }
            }
            return true;
        }
        self.plays.flush();
        let chart = {
            let mut brain = self.app.brain();
            let chart = brain.next_chart().filter(|_| !resting);
            // 必要な分がそろったら、残りを調べる前におすすめを出す
            if brain.wants_refresh(&settings, now) {
                let started = std::time::Instant::now();
                win::promptly(|| brain.refresh(&settings, now));
                if std::env::var_os("JIRIKI_TIMING").is_some() {
                    eprintln!("refresh {:?} ready {}", started.elapsed(), brain.ready);
                }
            }
            chart
        };
        let Some(chart) = chart else {
            self.charts.flush();
            // おすすめに要る分が終わってから、レーダーだけがまだの譜面を測る
            let left = if resting { Vec::new() } else { self.app.brain().next_radars(RADARS_AT_ONCE) };
            let found: Vec<_> = left.iter().map(|chart| quietly(|| open_chart(chart).and_then(|c| radar::measure(&c))).flatten()).collect();
            let mut brain = self.app.brain();
            for (chart, found) in left.iter().zip(found) {
                brain.keep_radar(&chart.sha, found);
            }
            brain.radars_done |= !resting && left.is_empty();
            let new = brain.radars_to_save();
            drop(brain);
            for (key, words) in new {
                self.radars.add(&key, &words);
            }
            if left.is_empty() || self.radars.waiting.len() > 64 * 1024 {
                self.radars.flush();
            }
            if left.is_empty() && !win::bmz_playing() {
                let parcel = self.app.brain().for_skin(&mut self.skin, &dir);
                parcel.inspect(|p| self.skin.give(p));
            }
            return !left.is_empty();
        };
        let (cells, found) = quietly(|| open_chart(&chart).map(|c| (skill::chart_cells(&c), radar::measure(&c)))).flatten().unzip();
        let cells = cells.filter(|c| !c.is_empty());
        let mut brain = self.app.brain();
        brain.keep_radar(&chart.sha, found.flatten());
        match cells {
            Some(cells) => {
                if let Some(key) = key_of(&chart.sha) {
                    self.charts.add(&key, &pack_chart(&cells));
                }
                brain.chart_cells.insert(chart.sha, cells);
            }
            None => {
                brain.chart_failed.insert(chart.sha);
            }
        }
        // 全部そろったら、残りの曲も候補に入れて計算し直す
        if brain.next_chart().is_none() {
            brain.stale = true;
        }
        drop(brain);
        if self.charts.waiting.len() > 256 * 1024 {
            self.charts.flush();
        }
        true
    }
}

/// 変わった形の譜面で想定外のことが起きても、その1つを飛ばして続ける
fn quietly<T>(work: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok()
}

const NEXT_FOLDER: &str = "次の10曲";

/// 表の見出し。フォルダはここに書いた順に並ぶ
pub fn table_header(settings: &Settings) -> Value {
    let mut folders: Vec<&str> = if settings.menu_minutes > 0 { extras::STAGES.to_vec() } else { Vec::new() };
    folders.push(NEXT_FOLDER);
    if settings.again_folder {
        folders.push(extras::AGAIN);
    }
    folders.extend(pick::SHELF.map(|s| s.0.folder()));
    json!({
        "name": "地力ノートのおすすめ", "symbol": "", "mode": "beat-7k",
        "data_url": "songs.json", "level_order": folders,
    })
}

pub fn run(app: Arc<App>, dir: PathBuf) {
    win::lower_priority();
    let mut scout = Scout::new(app.clone(), &dir);
    while !app.quit.load(Ordering::SeqCst) {
        let resting = win::bmz_in_front();
        win::step_aside(win::bmz_playing());
        if !quietly(|| scout.step(resting)).unwrap_or(false) {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    scout.plays.flush();
    scout.charts.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_survives_a_cut_off_write_and_a_new_format() {
        let path = crate::bmz::tests::temp_dir("cache").join("x.cache");
        let _ = std::fs::remove_file(&path);
        let (mut cache, found) = Cache::open(path.clone(), 1);
        assert!(found.is_empty());
        cache.add(&[1; 32], &[10, 20]);
        cache.add(&[2; 32], &[30, 40, 50]);
        cache.flush();
        // 書いている途中で電源が切れた
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.truncate(bytes.len() - 3);
        std::fs::write(&path, &bytes).unwrap();
        let (mut cache, found) = Cache::open(path.clone(), 1);
        assert_eq!(found, HashMap::from([([1; 32], vec![10, 20])]));
        cache.add(&[3; 32], &[60]);
        cache.flush();
        assert_eq!(Cache::open(path.clone(), 1).1, HashMap::from([([1; 32], vec![10, 20]), ([3; 32], vec![60])]));
        // 決め方の違う控えは使わない
        bytes[12] = bytes[12].wrapping_add(1);
        std::fs::write(&path, &bytes).unwrap();
        assert!(Cache::open(path, 1).1.is_empty());
    }

    #[test]
    fn preparing_is_shown_until_the_charts_are_known() {
        let mut brain = Brain::default();
        let settings = Settings::default();
        brain.set_library(Ok(vec![Chart { sha: "a".into(), tabled: true, ..Default::default() }, Chart { sha: "b".into(), ..Default::default() }]), None);
        brain.set_history(Arc::new(History { plays: vec![Past { id: 1, at: now_unix(), ..Default::default() }], ..Default::default() }), "x");
        assert_eq!(brain.view(&settings)["state"], "preparing");
        assert_eq!(brain.next_chart().unwrap().sha, "a");
        brain.chart_failed.insert("a".into());
        brain.play_failed.insert(play_key(&brain.history.plays[0].clone()));
        brain.refresh(&settings, now_unix());
        // 譜面はそろったが、記録が足りない
        assert_eq!(brain.view(&settings)["state"], "few");
        brain.set_library(Err("形が違います".into()), None);
        assert_eq!(brain.view(&settings)["message"], "形が違います");
    }

    #[test]
    fn too_few_plays_is_not_claimed_before_the_records_are_read() {
        let mut brain = Brain::default();
        let settings = Settings::default();
        brain.set_library(Ok(vec![Chart { sha: "a".into(), tabled: true, ..Default::default() }]), None);
        brain.chart_failed.insert("a".into());
        brain.refresh(&settings, now_unix());
        assert_eq!(brain.view(&settings)["state"], "preparing");
        // 本当に1曲も遊んでいない人には、足りないと知らせる
        brain.set_history(Arc::new(History::default()), "x");
        assert!(brain.stale);
        brain.refresh(&settings, now_unix());
        assert_eq!(brain.view(&settings)["state"], "few");
    }

    #[test]
    fn the_same_estimate_is_not_repeated_while_a_play_waits_for_the_game_to_close() {
        let now = now_unix();
        let settings = Settings::default();
        let mut brain = Brain::default();
        brain.set_library(Ok(vec![Chart { sha: "a".into(), tabled: true, ..Default::default() }]), None);
        brain.chart_failed.insert("a".into());
        brain.set_history(Arc::new(History { plays: vec![Past { id: 1, at: now - 7200, ..Default::default() }], ..Default::default() }), "x");
        assert!(brain.wants_refresh(&settings, now));
        brain.refresh(&settings, now);
        // BMZ が前にある間は、古いプレイを調べない。その間は計算もしない
        assert!(!brain.ready && brain.next_play(now, true).is_none() && !brain.wants_refresh(&settings, now));
        // 調べ終わったら、もう一度だけ計算する
        let key = play_key(&brain.next_play(now, false).unwrap());
        brain.play_failed.insert(key);
        assert!(brain.wants_refresh(&settings, now));
        brain.refresh(&settings, now);
        assert!(brain.ready && !brain.wants_refresh(&settings, now));
    }

    #[test]
    fn charts_are_left_alone_while_the_game_is_in_front() {
        let dir = crate::bmz::tests::temp_dir("scout");
        for name in ["charts.cache", "plays.cache", "picks.json"] {
            let _ = std::fs::remove_file(dir.join(name));
        }
        let text = replay::tests::SMALL;
        let file = dir.join("small.bms");
        std::fs::write(&file, text).unwrap();
        let sha = replay::sha256_hex(text.as_bytes());
        let app = Arc::new(App::new(Settings::default(), dir.join("settings.json")));
        *app.profile_dir.lock().unwrap() = Some(dir.clone());
        let chart = Chart {
            sha: sha.clone(),
            tabled: true,
            locations: vec![file.to_string_lossy().into_owned()],
            ..Default::default()
        };
        app.brain().set_library(Ok(vec![chart]), None);
        let mut scout = Scout::new(app.clone(), &dir);
        assert!(!scout.step(true));
        let view = app.brain().view(&Settings::default());
        assert_eq!((view["state"].as_str(), view["percent"].as_i64(), view["paused"].as_bool()), (Some("preparing"), Some(0), Some(true)));
        // 前に出ていなければ調べ、結果は次の起動でも使える
        assert!(scout.step(false));
        assert!(app.brain().chart_cells.contains_key(&sha));
        assert!(!scout.step(false));
        assert_eq!(Cache::open(dir.join("charts.cache"), skill::CELLS_VERSION).1.len(), 1);
    }

    /// 本物の記録の複製で、曲が増えた直後 (計算し直す前) に画面から呼ばれても止まらないことを確かめる
    #[test]
    #[ignore]
    fn new_songs_do_not_break_the_page_before_the_next_estimate() {
        let dir = PathBuf::from(std::env::var("JIRIKI_BRAIN").unwrap());
        let library = crate::model::Library::open(&dir.join("library.db")).unwrap();
        let input = crate::model::Input { score_copy: &dir.join("score.db"), library: Some(&library), source: "x", now: 0, goal: 1, day_start_hour: 0 };
        let history = crate::model::build(&input, &mut Default::default()).unwrap().history;
        let now = history.plays.last().unwrap().at + 60;
        let app = Arc::new(App::new(Settings::default(), dir.join("settings.json")));
        let _scout = Scout::new(app.clone(), &dir);
        let mut brain = app.brain();
        brain.saved_path = PathBuf::new();
        brain.set_library(library.catalog(), None);
        brain.set_history(history, "x");
        brain.chart_failed = brain.charts.iter().map(|c| c.sha.clone()).filter(|s| !brain.chart_cells.contains_key(s)).collect();
        while let Some(p) = brain.next_play(now, false) {
            brain.play_failed.insert(play_key(&p));
        }
        let settings = Settings::default();
        brain.refresh(&settings, now);
        assert!(brain.growth(&settings).is_some());
        let mut more = library.catalog().unwrap();
        more.push(Chart { sha: "f".repeat(64), title: "new".into(), ..Default::default() });
        brain.set_library(Ok(more), None);
        brain.growth(&settings);
        brain.view(&settings);
        brain.table();
        brain.day(None, 1);
        let first = brain.saved.queue[0].sha.clone();
        brain.skip(&first, &settings);
        brain.shuffle(&settings, true);
        brain.shuffle_tomorrow(&settings);
        // 計算し直せば、元どおり出る
        brain.chart_failed = brain.charts.iter().map(|c| c.sha.clone()).filter(|s| !brain.chart_cells.contains_key(s)).collect();
        brain.refresh(&settings, now);
        assert!(brain.growth(&settings).is_some() && brain.saved.queue.len() == 10);
        // 曲と記録が少しだけ調べ残っているとき、BMZ が前にある間は待たずに出す
        brain.chart_failed.remove(&"f".repeat(64));
        let last = brain.recent_plays(now).find(|p| brain.play_cells.contains_key(&play_key(p))).map(play_key).unwrap();
        let cells = brain.play_cells.remove(&last).unwrap();
        brain.saved.queue.remove(0);
        brain.refresh(&settings, now);
        assert!(!brain.ready && !brain.wants_refresh(&settings, now));
        brain.paused = true;
        assert!(brain.wants_refresh(&settings, now));
        brain.refresh(&settings, now);
        assert!(brain.ready && brain.growth(&settings).is_some() && brain.saved.queue.len() == 10);
        assert!(!brain.wants_refresh(&settings, now));
        // 残りがたくさんあるときは、いいかげんなおすすめを出さない
        let known: Vec<_> = brain.play_cells.drain().take(20).collect();
        brain.play_failed.clear();
        brain.play_cells.extend(known);
        brain.play_cells.insert(last, cells);
        brain.refresh(&settings, now);
        assert!(!brain.ready);
    }

    /// 本物の記録の複製で、メニューと「更新ねらい」と、お知らせの出方を確かめる
    #[test]
    #[ignore]
    fn the_menu_fits_the_time_and_goes_away_as_it_is_played() {
        let dir = PathBuf::from(std::env::var("JIRIKI_BRAIN").unwrap());
        let library = crate::model::Library::open(&dir.join("library.db")).unwrap();
        let input = crate::model::Input { score_copy: &dir.join("score.db"), library: Some(&library), source: "x", now: 0, goal: 1, day_start_hour: 0 };
        let mut history = (*crate::model::build(&input, &mut Default::default()).unwrap().history).clone();
        history.today = history.plays.last().unwrap().day.clone();
        let now = history.plays.last().unwrap().at + 60;
        let app = Arc::new(App::new(Settings::default(), dir.join("settings.json")));
        let _scout = Scout::new(app.clone(), &dir);
        let mut brain = app.brain();
        (brain.saved_path, brain.extras_path) = (PathBuf::new(), PathBuf::new());
        brain.set_library(library.catalog(), Some("x".into()));
        brain.set_history(Arc::new(history.clone()), "x");
        brain.chart_failed = brain.charts.iter().map(|c| c.sha.clone()).filter(|s| !brain.chart_cells.contains_key(s)).collect();
        while let Some(p) = brain.next_play(now, false) {
            brain.play_failed.insert(play_key(&p));
        }
        println!("{:?}", brain.pace().unwrap());
        for minutes in [30, 60, 90, 120, 180, 0] {
            let settings = Settings { menu_minutes: minutes, ..Default::default() };
            brain.refresh(&settings, now);
            let v = brain.extras_view();
            let stages: Vec<(usize, f64)> = v["stages"].as_array().unwrap().iter().map(|s| (s["songs"].as_array().unwrap().len(), s["minutes"].as_f64().unwrap())).collect();
            let total: f64 = stages.iter().map(|s| s.1).sum();
            println!("{minutes}分 {stages:?} 更新ねらい {}", brain.again.len());
            assert!((total - f64::from(minutes)).abs() <= f64::from(minutes) * 0.15, "{minutes}: {total}");
            assert!(minutes == 0 || stages.iter().all(|s| s.0 > 0));
            for (stage, plan) in brain.extras.menu.iter().zip(extras::PLAN) {
                assert!(stage.iter().all(|i| i.class == plan.0));
            }
        }
        let settings = Settings { menu_minutes: 30, ..Default::default() };
        brain.refresh(&settings, now);
        // 前の版が作った「余裕」の入ったメニューは、作り直す
        brain.extras.menu[0][0].class = Class::Easy;
        assert!(brain.menu_due(&settings, now));
        brain.refresh(&settings, now);
        assert!(!brain.menu_due(&settings, now) && brain.extras.menu.iter().flatten().all(|i| i.class != Class::Easy));
        assert!((5..=30).contains(&brain.again.len()));
        for item in &brain.again {
            assert!(brain.history.plays.iter().any(|p| p.sha == item.sha));
            assert!(brain.history.plays.iter().filter(|p| p.sha == item.sha).all(|p| p.at <= now - 3 * 86_400));
            assert!(brain.advice(item).unwrap().goal.lamp.is_some_and(|l| l > brain.history.lamps.get(&item.sha).copied().unwrap_or(0)));
        }
        // BMZ が読む前は黙り、読んだ直後も黙る
        assert_eq!(brain.overlay_select(&settings, now).unwrap()["behind"], Value::Null);
        let table = brain.table().unwrap();
        let folders: HashSet<&str> = table.as_array().unwrap().iter().map(|r| r["level"].as_str().unwrap()).collect();
        let header = table_header(&settings);
        assert_eq!(folders, header["level_order"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect());
        brain.table_sent(&table);
        assert_eq!(brain.overlay_select(&settings, now).unwrap()["behind"], Value::Null);
        // メニューを順に遊ぶと、その続きが出て、最後に終わりを知らせる
        let songs: Vec<String> = brain.extra_rows().filter(|r| r.0 != "更新ねらい").map(|r| r.1.sha.clone()).collect();
        let mut at = now;
        for (n, sha) in songs.iter().enumerate() {
            at += 150;
            let mut p = Past { id: 100_000 + n as i64, at, sha: sha.clone(), total: 1000, day: history.today.clone(), clear: "Failed".into(), ..Default::default() };
            p.counts[0] = 1000;
            brain.play_failed.insert(play_key(&p));
            history.plays.push(p);
            brain.set_history(Arc::new(history.clone()), "x");
            let last = n + 1 == songs.len();
            assert_eq!(brain.finished_menu(100_000 + n as i64), last);
            brain.refresh(&settings, at);
            let v = brain.overlay_select(&settings, at).unwrap();
            assert_eq!(v["next"].as_array().unwrap().len(), if last { 3 } else { (songs.len() - n - 1).min(3) });
            if !last {
                // 残りの曲数は、いまの段の分だけ
                let stage = brain.extras.menu.iter().position(|s| !s.is_empty()).unwrap();
                assert_eq!((&v["menu"]["left"], &v["menu"]["stage"]), (&json!(brain.extras.menu[stage].len()), &json!(extras::STAGES[stage])));
                assert_eq!(brain.extras.menu.iter().map(Vec::len).sum::<usize>(), songs.len() - n - 1);
                assert_eq!(v["next"][0]["sha"], json!(songs[n + 1]));
            }
        }
        // 全部遊ぶと次のメニューができ、BMZ のフォルダが古いことを知らせる
        assert!(brain.extra_rows().filter(|r| r.0 != "更新ねらい").count() >= 8);
        let v = brain.overlay_select(&settings, at).unwrap();
        assert!(v["behind"].as_u64().unwrap() >= 5, "{v}");
        let table = brain.table().unwrap();
        brain.table_sent(&table);
        assert_eq!(brain.overlay_select(&settings, at).unwrap()["behind"], Value::Null);
        // OFF にすると、何も出さない
        let off = Settings { menu_minutes: 0, again_folder: false, f5_note: false, pace: false, ..Default::default() };
        brain.refresh(&off, at);
        assert_eq!((brain.extra_rows().count(), brain.pace_view(&off, at)), (0, Value::Null));
        assert_eq!(table_header(&off)["level_order"].as_array().unwrap().len(), 6);
    }

    /// 本物の記録の複製で、フォルダに入る曲を確かめる: JIRIKI_BRAIN に複製の場所を指定して --ignored で実行
    #[test]
    #[ignore]
    fn what_the_folders_hold_for_a_real_player() {
        let dir = PathBuf::from(std::env::var("JIRIKI_BRAIN").unwrap());
        let _ = std::fs::remove_file(dir.join("picks.json"));
        let library = crate::model::Library::open(&dir.join("library.db")).unwrap();
        let input = crate::model::Input {
            score_copy: &dir.join("score.db"),
            library: Some(&library),
            source: "x",
            now: 0,
            goal: 1,
            day_start_hour: 0,
        };
        let history = crate::model::build(&input, &mut Default::default()).unwrap().history;
        let now = history.plays.last().unwrap().at + 60;
        let app = Arc::new(App::new(Settings::default(), dir.join("settings.json")));
        let _scout = Scout::new(app.clone(), &dir);
        let mut brain = app.brain();
        brain.set_library(library.catalog(), None);
        brain.set_history(history, "x");
        // 控えにないものは、調べても読めなかったことにする
        brain.chart_failed = brain.charts.iter().map(|c| c.sha.clone()).filter(|s| !brain.chart_cells.contains_key(s)).collect();
        while let Some(p) = brain.next_play(now, false) {
            brain.play_failed.insert(play_key(&p));
        }
        println!("unread: {} charts, {} plays", brain.chart_failed.len(), brain.play_failed.len());
        brain.refresh(&Settings::default(), now);
        let model = brain.model.as_ref().unwrap();
        println!("typical {:.3} highest {:.3}", model.typical_rate, model.highest_rate);
        if std::env::var_os("JIRIKI_TABLE").is_some() {
            for p in brain.history.plays.iter().filter(|p| !p.course) {
                let (Some(cells), Some(&i)) = (brain.play_cells.get(&play_key(p)), brain.index.get(&p.sha)) else { continue };
                let c = &brain.charts[i];
                let own: ChartCells = cells.iter().map(|c| (c.0, c.1)).collect();
                let (n, m) = cells.iter().fold((0, 0), |a, c| (a.0 + c.1, a.1 + c.2));
                let l = model.look("", &own);
                println!("ROW\t{}\t{}\t{}\t{}\t{}\t{:.4}\t{:.4}\t{:.3}\t{}\t{}\t{}\t{}\t{:.2}", p.id, p.at, p.day, n, m, l.rate, model.chance(crate::skill::Gauge::Easy, c.total, c.notes as f64, l.rate),
                    p.ex() as f64 / (p.reached().max(1) * 2) as f64, p.gauge, p.clear, p.total, p.reached(), c.notes as f64 / c.seconds.max(1) as f64);
            }
        }
        for (i, (class, _)) in pick::SHELF.into_iter().enumerate() {
            let items: Vec<_> = brain.saved.shelf.iter().filter(|s| s.class == class).collect();
            println!("{} {}曲 (候補 {})", class.folder(), items.len(), brain.counts[i]);
            for item in items.iter().step_by(5) {
                let c = &brain.charts[brain.index[&item.sha]];
                let l = brain.looks[brain.index[&item.sha]].unwrap();
                let why: Vec<String> = model.reasons(&brain.chart_cells[&c.sha]).iter().map(|r| format!("{}{:.0}%", r.0, r.1 * 100.0)).collect();
                println!("   {:.3} {:.2} {} {:.1}/秒 {:?} {} [{}]", l.rate, l.lift, c.notes, c.notes as f64 / c.seconds.max(1) as f64, c.levels, c.title, why.join(" "));
            }
            assert!(items.len() >= 30, "{}", class.name());
        }
        // 「得意」は、苦手な形が少なく、EASY がぎりぎり付かない曲だけ
        let lifts = |class: Class| -> Vec<f64> {
            brain.saved.shelf.iter().filter(|s| s.class == class).map(|s| brain.looks[brain.index[&s.sha]].unwrap().lift).collect()
        };
        let mean = |v: Vec<f64>| v.iter().sum::<f64>() / v.len() as f64;
        assert!(lifts(Class::Strong).into_iter().fold(0.0, f64::max) < lifts(Class::Weak).into_iter().fold(9.0, f64::min));
        assert!(mean(lifts(Class::Strong)) < mean(lifts(Class::Fit)));
        for item in brain.saved.shelf.iter().filter(|s| s.class == Class::Strong) {
            let (c, l) = (&brain.charts[brain.index[&item.sha]], brain.looks[brain.index[&item.sha]].unwrap());
            assert!((0.2..0.5).contains(&model.chance(crate::skill::Gauge::Easy, c.total, c.notes as f64, l.rate)));
            assert!(brain.history.lamps.get(&item.sha).is_none_or(|l| *l < 4) && item.goal.as_ref().unwrap().lamp == Some(4));
        }
        // 足したフォルダを除けば、10曲とほかのフォルダはいままでどおり
        assert_eq!(brain.table().unwrap().as_array().unwrap().len(), brain.extra_rows().count() + brain.saved.queue.len() + brain.saved.shelf.len());
        assert_eq!((brain.saved.queue.len(), brain.saved.shelf.len()), (10, 270));
        let started = std::time::Instant::now();
        let growth = brain.growth(&Settings::default()).unwrap();
        println!("{}\n{:?}", serde_json::to_string_pretty(&growth).unwrap(), started.elapsed());
        let started = std::time::Instant::now();
        let size = brain.view(&Settings::default()).to_string().len();
        println!("view {size} bytes {:?}", started.elapsed());
    }

    #[test]
    fn a_song_just_played_is_read_even_while_the_game_is_in_front() {
        let now = 1_000_000;
        let play = |id, at| Past { id, at, total: 1000, ..Default::default() };
        let mut brain = Brain::default();
        brain.set_history(Arc::new(History { plays: vec![play(1, now - 9000), play(2, now - 30)], ..Default::default() }), "x");
        assert_eq!(brain.next_play(now, true).unwrap().id, 2);
        brain.play_failed.insert(play_key(&play(2, now - 30)));
        assert!(brain.next_play(now, true).is_none());
        assert_eq!(brain.next_play(now, false).unwrap().id, 1);
    }
}
