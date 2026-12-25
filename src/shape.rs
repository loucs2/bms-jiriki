//! ノーツレーダーのうち、曲と記録を組み合わせる部分。

use super::{key_of, open_chart, quietly, Brain};
use crate::model::{Chart, Past, LAMPS};
use crate::radar::{self, Counted, Mine, Raw, AXES};
use crate::settings::Settings;
use crate::skill::Gauge;
use crate::skin::{Link, Parcel};
use crate::App;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;

/// 項目ごとに出す、伸ばせそうな曲の数
const GROW: usize = 5;
/// クリアできる見込みがこれより低い曲は、レーダーのためには勧めない
const GROW_FROM: f64 = 0.5;
const WEEK: i64 = 7 * 86_400;

/// まだ測っていない曲なら、その場で測る (1曲なので、すぐ終わる)
pub fn ensure(app: &App, sha: &str) {
    let Some(chart) = app.brain().unmeasured(sha) else { return };
    // 測るのは、ほかの仕事を待たせないように、brain を放してからにする
    let found = quietly(|| open_chart(&chart).and_then(|c| radar::measure(&c))).flatten();
    app.brain().keep_radar(sha, found);
}

impl Brain {
    pub(super) fn load_radars(&mut self, known: impl Iterator<Item = (String, Vec<u32>)>) {
        self.radars = known.filter_map(|(sha, words)| Some((sha, Raw::unpack(&words)?))).collect();
    }

    pub(super) fn keep_radar(&mut self, sha: &str, found: Option<Raw>) {
        match found {
            Some(raw) => {
                self.radars.insert(sha.to_string(), raw);
                self.radars_new.push(sha.to_string());
            }
            None => {
                self.radar_failed.insert(sha.to_string());
            }
        }
    }

    /// ファイルに控える分を取り出す
    pub(super) fn radars_to_save(&mut self) -> Vec<([u8; 32], Vec<u32>)> {
        let new = std::mem::take(&mut self.radars_new);
        new.iter().filter_map(|sha| Some((key_of(sha)?, self.radars.get(sha)?.pack()))).collect()
    }

    /// 次に測る譜面。遊んだ曲、難易度表の曲、残りの順
    pub(super) fn next_radars(&self, n: usize) -> Vec<Chart> {
        let missing = |sha: &str| !self.radars.contains_key(sha) && !self.radar_failed.contains(sha);
        let played = self.history.plays.iter().rev().filter(|p| missing(&p.sha)).find_map(|p| self.index.get(&p.sha));
        if let Some(i) = played {
            return vec![self.charts[*i].clone()];
        }
        let find = |tabled: bool| self.charts.iter().filter(|c| c.tabled == tabled && missing(&c.sha)).take(n).cloned().collect::<Vec<_>>();
        Some(find(true)).filter(|f| !f.is_empty()).unwrap_or_else(|| find(false))
    }

    fn my_radar(&self, until: impl Fn(&Past) -> bool) -> Mine {
        radar::mine(self.history.plays.iter().filter(|p| until(p)), &self.radars)
    }

    /// スキンに組み込んだレーダーがあれば、変わった分。dir は使用中のプロフィールのフォルダ
    pub(super) fn for_skin(&self, link: &mut Link, dir: &Path) -> Option<Parcel> {
        let data = dir.parent()?.parent()?;
        let (songs, plays) = (self.radars.len(), self.history.plays.len());
        if !self.has_history || !link.wants(data, songs, plays) {
            return None;
        }
        let all = self.radars.iter().map(|(sha, raw)| (sha.as_str(), raw.radar()));
        Some(link.pack(songs, all, plays, &self.my_radar(|_| true).values))
    }

    fn unmeasured(&self, sha: &str) -> Option<Chart> {
        if self.radars.contains_key(sha) || self.radar_failed.contains(sha) {
            return None;
        }
        self.index.get(sha).map(|i| self.charts[*i].clone())
    }

    pub(super) fn radar_of(&self, sha: &str) -> Value {
        json!(self.radars.get(sha).map(Raw::radar))
    }

    /// 選曲画面に出す、選んでいる曲のレーダー。測れない曲 (7鍵でないなど) は None
    pub fn radar_song(&self, sha: &str) -> Option<Value> {
        let raw = self.radars.get(sha)?;
        let at = *self.index.get(sha)?;
        let chart = &self.charts[at];
        // おすすめの準備ができていなければ、見込みだけを省く
        let guess = self.model.as_ref().zip(self.looks.get(at).copied().flatten()).map(|(m, look)| {
            let notes = chart.notes as f64;
            // ほかの画面の見込みと同じく、5%刻みにする
            let chance = |g| ((m.chance(g, chart.total, notes, look.rate) * 20.0).round() * 5.0).clamp(5.0, 95.0);
            json!({ "easy": chance(Gauge::Easy), "bp": (look.rate * notes * (1.0 + m.empty)).round() })
        });
        let lamp = self.history.lamps.get(sha).copied().filter(|l| *l > 0);
        let bp = self.history.plays.iter().filter(|p| p.sha == sha && !p.course && p.finished()).map(Past::bp).min();
        Some(json!({
            "scene": "radar", "title": name(chart), "levels": chart.levels, "song": raw.radar(), "mine": self.my_radar(|_| true).values,
            "notes": chart.notes, "long": raw.long, "scratch": raw.scratch, "peak": raw.amounts[2], "total": chart.total,
            "guess": guess, "lamp": lamp.map(|l| LAMPS[l].1), "best_bp": bp,
        }))
    }

    pub fn sha_of_play(&self, id: i64) -> Option<String> {
        self.history.plays.iter().rev().find(|p| p.id == id).map(|p| p.sha.clone())
    }

    /// 遊んだ曲のレーダーと、その1回であなたのレーダーがどう変わったか
    pub fn radar_play(&self, id: i64) -> Option<Value> {
        let play = self.history.plays.iter().rev().find(|p| p.id == id)?;
        let song = self.radars.get(&play.sha)?.radar();
        let (before, after) = (self.my_radar(|p| (p.at, p.id) < (play.at, id)), self.my_radar(|p| (p.at, p.id) <= (play.at, id)));
        let up: Vec<Value> = radar::SEAT
            .into_iter()
            .filter(|&i| after.values[i] > before.values[i])
            .map(|i| json!({ "axis": AXES[i], "from": before.values[i], "to": after.values[i] }))
            .collect();
        let title = self.index.get(&play.sha).map(|i| name(&self.charts[*i]));
        Some(json!({ "scene": "radar", "title": title, "song": song, "mine": after.values, "up": up }))
    }

    /// 「あなたのレーダー」の画面。記録か曲をまだ読んでいなければ None
    pub fn radar_view(&self, settings: &Settings, now: i64) -> Option<Value> {
        if !self.has_history || self.charts.is_empty() {
            return None;
        }
        let mine = self.my_radar(|_| true);
        let before = self.my_radar(|p| p.at <= now - WEEK);
        let song = |sha: &str| self.index.get(sha).map(|i| &self.charts[*i]);
        let axes: Vec<Value> = radar::SEAT
            .into_iter()
            .map(|i| {
                let best: Vec<Value> = mine.best[i]
                    .iter()
                    .map(|c| {
                        let chart = song(&c.sha);
                        json!({ "title": chart.map(name), "levels": chart.map(|c| c.levels.clone()), "value": c.value, "rate": radar::round(c.rate * 100.0), "got": radar::round(c.got()) })
                    })
                    .collect();
                json!({ "name": AXES[i], "value": mine.values[i], "week": radar::round(mine.values[i] - before.values[i]), "best": best, "grow": self.grow(i, &mine.best[i], settings) })
            })
            .collect();
        let played: HashSet<&str> = self.history.plays.iter().map(|p| p.sha.as_str()).filter(|s| self.index.contains_key(*s)).collect();
        let waiting = played.iter().filter(|s| !self.radars.contains_key(**s) && !self.radar_failed.contains(**s)).count();
        Some(json!({ "mine": mine.values, "axes": axes, "waiting": waiting, "measured": self.radars.len(), "charts": self.charts.len(), "done": self.radars_done, "paused": self.paused }))
    }

    /// クリアできそうで、遊べばその項目が伸びる曲
    fn grow(&self, axis: usize, best: &[Counted], settings: &Settings) -> Vec<Value> {
        let Some(model) = self.model.as_ref().filter(|_| self.ready) else { return Vec::new() };
        // 数えている曲での、ふだんのスコアの割合。少ないうちは控えめに見る
        let rate = if best.len() >= 5 { best.iter().map(|c| c.rate).sum::<f64>() / best.len() as f64 } else { 0.7 };
        let last = if best.len() >= radar::BEST { best.last().map_or(0.0, Counted::got) } else { 0.0 };
        let counted: HashSet<&str> = best.iter().map(|c| c.sha.as_str()).collect();
        let mut found: Vec<(f64, f64, &Chart)> = self
            .charts
            .iter()
            .zip(&self.looks)
            .filter(|(c, _)| (c.tabled || !settings.recommend_tabled_only) && !counted.contains(c.sha.as_str()))
            .filter_map(|(c, look)| {
                let value = self.radars.get(&c.sha)?.radar()[axis];
                let look = look.filter(|l| !l.unfamiliar)?;
                (value * rate > last).then(|| (value, model.chance(Gauge::Easy, c.total, c.notes as f64, look.rate), c)).filter(|f| f.1 >= GROW_FROM)
            })
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.2.sha.cmp(&b.2.sha)));
        let mut seen = HashSet::new();
        found.retain(|f| seen.insert(f.2.title.as_str()));
        found
            .iter()
            .take(GROW)
            .map(|(value, chance, c)| json!({ "title": name(c), "levels": c.levels, "value": value, "chance": ((chance * 20.0).round() * 5.0).min(95.0) }))
            .collect()
    }

    /// 調べ直しが要るかを、画面が見分けるための目印
    pub fn radar_mark(&self) -> Value {
        json!([self.radars.len() / 300, self.radars_done])
    }
}

fn name(chart: &Chart) -> String {
    [chart.title.as_str(), chart.subtitle.as_str()].join(" ").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    /// 本物の記録の複製で、レーダーの中身を確かめる: JIRIKI_BRAIN に複製の場所を指定して --ignored で実行
    #[test]
    #[ignore]
    fn the_radar_of_a_real_player() {
        let dir = PathBuf::from(std::env::var("JIRIKI_BRAIN").unwrap());
        let library = crate::model::Library::open(&dir.join("library.db")).unwrap();
        let input = crate::model::Input { score_copy: &dir.join("score.db"), library: Some(&library), source: "x", now: 0, goal: 1, day_start_hour: 0 };
        let history = crate::model::build(&input, &mut Default::default()).unwrap().history;
        let now = history.plays.last().unwrap().at + 60;
        let app = Arc::new(App::new(Settings::default(), dir.join("settings.json")));
        let _scout = Scout::new(app.clone(), &dir);
        let mut brain = app.brain();
        (brain.saved_path, brain.extras_path) = (PathBuf::new(), PathBuf::new());
        brain.set_library(library.catalog(), None);
        brain.set_history(history, "x");
        assert!(brain.radars.is_empty() && brain.next_radars(9).iter().any(|c| brain.history.plays.iter().any(|p| p.sha == c.sha)));
        brain.chart_failed = brain.charts.iter().map(|c| c.sha.clone()).filter(|s| !brain.chart_cells.contains_key(s)).collect();
        while let Some(p) = brain.next_play(now, false) {
            brain.play_failed.insert(play_key(&p));
        }
        let settings = Settings::default();
        brain.refresh(&settings, now);
        // 測る前でも止まらない
        assert_eq!(brain.radar_view(&settings, now).unwrap()["mine"], json!([0.0, 0.0, 0.0, 0.0, 0.0, 0.0]));
        assert_eq!(brain.radar_song(&brain.saved.queue[0].sha), None);
        let charts = brain.charts.clone();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let found: Vec<_> = std::thread::scope(|s| {
            let work = || {
                let mut out = Vec::new();
                while let Some(c) = charts.get(next.fetch_add(1, Ordering::SeqCst)) {
                    out.push((c.sha.clone(), quietly(|| open_chart(c).and_then(|c| radar::measure(&c))).flatten()));
                }
                out
            };
            let all: Vec<_> = (0..6).map(|_| s.spawn(work)).collect();
            all.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        for (sha, raw) in found {
            brain.keep_radar(&sha, raw);
        }
        assert!(brain.next_radars(9).is_empty());
        assert_eq!(brain.radars_to_save().len(), brain.radars.len());
        println!("unread {}", brain.radar_failed.len());
        let timed = |name: &str, work: &dyn Fn() -> Option<Value>| {
            let started = std::time::Instant::now();
            let got = work();
            println!("{name} {:?}", started.elapsed());
            got.unwrap()
        };
        let sha = brain.saved.queue[0].sha.clone();
        let song = timed("song", &|| brain.radar_song(&sha));
        let view = timed("view", &|| brain.radar_view(&settings, now));
        let last = brain.history.plays.last().unwrap().id;
        let play = timed("play", &|| brain.radar_play(last));
        let raised = brain.history.plays.iter().rev().filter_map(|p| brain.radar_play(p.id)).find(|v| v["up"].as_array().unwrap().len() > 1).unwrap();
        for v in view["mine"].as_array().unwrap() {
            assert!((0.0..=200.0).contains(&v.as_f64().unwrap()));
        }
        for axis in view["axes"].as_array().unwrap() {
            println!("{} {} (1週間で {})", axis["name"], axis["value"], axis["week"]);
            for s in axis["best"].as_array().unwrap().iter().take(3) {
                println!("   {} {} × {}% = {}", s["title"], s["value"], s["rate"], s["got"]);
            }
            for s in axis["grow"].as_array().unwrap() {
                println!("   → {} {} {} 見込み{}%", s["title"], s["levels"], s["value"], s["chance"]);
                assert!(s["chance"].as_f64().unwrap() >= 50.0);
            }
        }
        if let Some(out) = std::env::var_os("JIRIKI_OUT").map(PathBuf::from) {
            for (name, v) in [("song", &song), ("view", &view), ("play", &play), ("raised", &raised)] {
                std::fs::write(out.join(format!("radar-{name}.json")), v.to_string()).unwrap();
            }
        }
    }
}
