//! 次に遊ぶ曲を選ぶ。苦手5・適正3・余裕2の割合で10曲を用意し、遊んだら1曲ずつ足す。
//! BMZ の選曲画面に出す表のために、「得意」や「特攻」を含む270曲も別に用意する。

use crate::model::{self, Chart, History, Past};
use crate::skill::{Gauge, Look, Model};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

const DAY: i64 = 86_400;
/// 「別の曲にする」で外した曲を、この日数は出さない
const SKIP_DAYS: i64 = 7;
/// クリアの見込みの区切り
const EASY_FROM: f64 = 0.93;
const FIT_FROM: f64 = 0.65;
const WEAK_FROM: f64 = 0.45;
/// 目標にするランプは、見込みがこれ以上のもの
const GOAL_FROM: f64 = 0.5;
const CHALLENGE_FROM: f64 = 0.3;
const MIN_NOTES: i64 = 300;
/// 「得意」は、EASY ゲージでの見込みがこの範囲 (ぎりぎり付かない) で、苦手な形が少ない曲
const HARD_FROM: f64 = 0.2;
const HARD_TO: f64 = 0.5;
/// 一度「得意」に入れた曲は、少しはみ出しただけでは外さない
const HARD_MARGIN: f64 = 0.08;
const LIFT_MARGIN: f64 = 1.05;
/// 「特攻」と「特攻（上級）」は、ふだん遊ぶ中で難しい方の曲と比べて、ミス率がこの倍率までの曲
const RUSH_FROM: f64 = 1.25;
const RUSH_TO: f64 = 2.0;
const PEAK_TO: f64 = 2.8;
/// 一度入れた曲は、倍率がこの割合だけずれても外さない
const RUSH_MARGIN: f64 = 0.15;
/// 用意した曲は、遊ばなくてもこの日数で入れ替える
const SHELF_DAYS: i64 = 3;
/// 一度入れた曲は、見込みがこれだけずれても外さない
const CHANCE_MARGIN: f64 = 0.06;
const EASY_LAMP: usize = 4;
const HARD_LAMP: usize = 6;
/// 自己ベストのスコア率。AA で HARD が付いた曲と、AAA の曲は「苦手」「適正」を卒業する
const AA: f64 = 7.0 / 9.0;
const AAA: f64 = 8.0 / 9.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    /// 得意な形で、EASY がぎりぎり付かない。控えの中の名前は、前の版でも読めるように変えない
    #[serde(rename = "hard")]
    Strong,
    /// いまの実力では届かない、高難易度
    Rush,
    /// さらに上
    Peak,
    Weak,
    Fit,
    Easy,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Self::Strong => "得意",
            Self::Rush => "特攻",
            Self::Peak => "特攻（上級）",
            Self::Weak => "苦手",
            Self::Fit => "適正",
            Self::Easy => "余裕",
        }
    }

    /// 選曲画面のフォルダ名
    pub fn folder(self) -> &'static str {
        match self {
            Self::Strong => "得意を伸ばす",
            Self::Weak => "苦手を伸ばす",
            Self::Fit => "適正で叩く",
            other => other.name(),
        }
    }
}

/// 10曲の内訳
pub const MIX: [(Class, usize); 3] = [(Class::Weak, 5), (Class::Fit, 3), (Class::Easy, 2)];
/// 選曲画面の表の内訳。10曲と合わせて280曲。地力が上がる曲だけにするので「余裕」は入れない
pub const SHELF: [(Class, usize); 5] =
    [(Class::Weak, 60), (Class::Strong, 60), (Class::Fit, 60), (Class::Rush, 60), (Class::Peak, 30)];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    /// 目指すランプ (LAMPS の番号)。更新が難しいときはなし
    pub lamp: Option<usize>,
    pub bp: i64,
    /// 最後まで遊んだことのある曲だけ
    #[serde(default)]
    pub ex: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub sha: String,
    pub class: Class,
    pub added: i64,
    pub goal: Option<Goal>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Done {
    pub play_id: i64,
    pub goal: Goal,
    pub lamp_ok: bool,
    pub bp_ok: bool,
    #[serde(default)]
    pub ex_ok: bool,
}

/// ファイルに残す分
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// どの score.db のものか
    pub source: String,
    pub queue: Vec<Item>,
    /// 選曲画面の表だけに出す曲
    pub shelf: Vec<Item>,
    /// 明日やる曲。日付が変わったら、次の10曲になる
    pub tomorrow: Vec<Item>,
    /// この一覧を最後に見直した日
    pub day: String,
    pub skipped: BTreeMap<String, i64>,
    pub done: Option<Done>,
}

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> f64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as f64 / (u64::MAX as f64 + 1.0)
    }

    /// 重みに比例した確率で1つ選ぶ
    fn choose(&mut self, weights: &[f64]) -> Option<usize> {
        let mut at = self.next() * weights.iter().sum::<f64>();
        for (i, w) in weights.iter().enumerate().filter(|(_, w)| **w > 0.0) {
            at -= w;
            if at < 0.0 {
                return Some(i);
            }
        }
        weights.iter().rposition(|w| *w > 0.0)
    }
}

/// ふだん使っているゲージ。段位用などは数えない
pub fn usual_gauge(history: &History) -> Gauge {
    let mut count = [0; Gauge::ALL.len()];
    for g in history.plays.iter().rev().filter(|p| !p.course).take(50).filter_map(|p| Gauge::from_name(&p.gauge)) {
        count[g as usize] += 1;
    }
    let most = *count.iter().max().unwrap();
    // 記録がないときや同数のときは、やさしい方
    Gauge::ALL[count.iter().position(|c| *c == most).unwrap()]
}

/// 曲を分けるときの物差しにするゲージ。ASSIST EASY は多くミスしても通るので、難しさが分からない
fn measure(history: &History) -> Gauge {
    match usual_gauge(history) {
        Gauge::AssistEasy => Gauge::Easy,
        other => other,
    }
}

/// スコアとランプが十分に伸びて、練習として卒業した曲
fn graduated(history: &History) -> HashSet<&str> {
    let mut best: HashMap<&str, f64> = HashMap::new();
    for p in history.plays.iter().filter(|p| p.finished()) {
        let rate = best.entry(&p.sha).or_default();
        *rate = rate.max(p.ex() as f64 / (p.total * 2) as f64);
    }
    let lamp = |sha: &str| history.lamps.get(sha).copied().unwrap_or(0);
    best.into_iter().filter(|(sha, rate)| *rate >= AAA || *rate >= AA && lamp(sha) >= HARD_LAMP).map(|b| b.0).collect()
}

/// 候補の分類と、その中での選ばれやすさ
#[derive(Default)]
pub struct Pool {
    entries: Vec<(usize, Class, f64)>,
    graduated: HashSet<String>,
    /// 苦手な形の影響がこれ以下なら、得意な譜面とみなす
    strong_to: f64,
}

impl Pool {
    pub fn build(charts: &[Chart], looks: &[Option<Look>], model: &Model, history: &History) -> Self {
        let gauge = measure(history);
        let graduated = graduated(history);
        let mut near = Vec::new();
        let mut just_out = Vec::new();
        let mut entries = Vec::new();
        for (i, (chart, look)) in charts.iter().zip(looks).enumerate() {
            let Some(look) = look else { continue };
            if chart.notes < MIN_NOTES || look.unfamiliar {
                continue;
            }
            let easy = model.chance(Gauge::Easy, chart.total, chart.notes as f64, look.rate);
            let lamp = history.lamps.get(&chart.sha).copied().unwrap_or(0);
            let above = look.rate / model.highest_rate;
            if (HARD_FROM..HARD_TO).contains(&easy) && lamp < EASY_LAMP {
                just_out.push((i, look.lift, above));
            } else if lamp < EASY_LAMP && easy < HARD_FROM && above > RUSH_FROM && above <= PEAK_TO {
                entries.push((i, if above <= RUSH_TO { Class::Rush } else { Class::Peak }, 1.0));
            }
            if above > RUSH_FROM {
                continue;
            }
            let chance = model.chance(gauge, chart.total, chart.notes as f64, look.rate);
            if chance >= EASY_FROM {
                // 簡単すぎる曲は練習にならない。残りはノーツが稼げる曲ほど選ばれやすくする
                if look.rate >= model.typical_rate * 0.6 {
                    entries.push((i, Class::Easy, (chart.notes as f64 / 1000.0).clamp(0.4, 2.0)));
                }
            } else if chance >= WEAK_FROM && !graduated.contains(chart.sha.as_str()) {
                near.push((i, look.lift, chance));
            }
        }
        // ぎりぎり届かない曲を、苦手な形の影響が小さい順に並べ、前の3分の1を「得意」とする。
        // 残りは、難しさが足りれば「特攻」にする
        just_out.sort_by(|a, b| a.1.total_cmp(&b.1));
        let first = just_out.len().div_ceil(3);
        let strong_to = first.checked_sub(1).map_or(1.0, |i| just_out[i].1);
        for (rank, (i, _, above)) in just_out.into_iter().enumerate() {
            if rank < first {
                entries.push((i, Class::Strong, 1.0));
            } else if above > RUSH_FROM {
                entries.push((i, if above <= RUSH_TO { Class::Rush } else { Class::Peak }, 1.0));
            }
        }
        // 苦手な形の影響が大きい方から4分の1を「苦手」とする
        near.sort_by(|a, b| b.1.total_cmp(&a.1));
        let weak = near.len().div_ceil(4);
        for (rank, (i, lift, chance)) in near.into_iter().enumerate() {
            if rank < weak {
                entries.push((i, Class::Weak, (lift - 1.0).max(0.05)));
            } else if chance >= FIT_FROM {
                entries.push((i, Class::Fit, 1.0));
            }
        }
        Self { entries, graduated: graduated.into_iter().map(String::from).collect(), strong_to }
    }

    /// 用意したままでよい曲か。実力が変わって分類に合わなくなった曲、スコアが伸びて卒業した曲、古い曲は入れ替える
    pub fn keeps(&self, item: &Item, chart: &Chart, look: &Look, model: &Model, history: &History, now: i64) -> bool {
        let chance = |g| model.chance(g, chart.total, chart.notes as f64, look.rate);
        let above = look.rate / model.highest_rate;
        let near = |from: f64, to: f64| (from * (1.0 - RUSH_MARGIN)..=to * (1.0 + RUSH_MARGIN)).contains(&above);
        let from = |low: f64, high: f64| (low - CHANCE_MARGIN..=high + CHANCE_MARGIN).contains(&chance(measure(history)));
        item.added > now - SHELF_DAYS * DAY
            && match item.class {
                Class::Strong => {
                    (HARD_FROM - HARD_MARGIN..HARD_TO + HARD_MARGIN).contains(&chance(Gauge::Easy))
                        && look.lift <= self.strong_to * LIFT_MARGIN
                }
                Class::Rush => near(RUSH_FROM, RUSH_TO),
                Class::Peak => near(RUSH_TO, PEAK_TO),
                Class::Weak => from(WEAK_FROM, EASY_FROM) && !self.graduated.contains(&chart.sha),
                Class::Fit => from(FIT_FROM, EASY_FROM) && !self.graduated.contains(&chart.sha),
                Class::Easy => from(EASY_FROM, 1.0) && look.rate >= model.typical_rate * 0.5,
            }
    }

    /// いま遊んだら、どの分類の練習になるか
    pub fn class_of(&self, at: usize, chart: &Chart, look: &Look, model: &Model, history: &History) -> Class {
        let chance = |g| model.chance(g, chart.total, chart.notes as f64, look.rate);
        let above = look.rate / model.highest_rate;
        if chance(Gauge::Easy) < HARD_TO {
            return if chance(Gauge::Easy) >= HARD_FROM && look.lift <= self.strong_to {
                Class::Strong
            } else if above > RUSH_TO {
                Class::Peak
            } else if above > RUSH_FROM {
                Class::Rush
            } else if look.lift <= self.strong_to {
                Class::Strong
            } else {
                Class::Weak
            };
        }
        if self.holds(at, Class::Weak) {
            Class::Weak
        } else if chance(measure(history)) >= EASY_FROM {
            Class::Easy
        } else {
            Class::Fit
        }
    }

    /// EASY がぎりぎり付かないか、それより難しいか
    pub fn out_of_reach(chart: &Chart, look: &Look, model: &Model) -> bool {
        model.chance(Gauge::Easy, chart.total, chart.notes as f64, look.rate) < HARD_TO
    }

    /// その曲が、いまもその分類に入っているか
    pub fn holds(&self, chart: usize, class: Class) -> bool {
        self.entries.iter().any(|e| e.0 == chart && e.1 == class)
    }

    pub fn count(&self, class: Class) -> usize {
        self.entries.iter().filter(|e| e.1 == class).count()
    }
}

/// いまは出さない曲と、同じ曲名
pub struct Blocked {
    shas: HashSet<String>,
    titles: HashSet<String>,
}

impl Blocked {
    pub fn new(saved: &Saved, history: &History, charts: &[Chart], index: &HashMap<String, usize>, now: i64, days: i64) -> Self {
        let mut out = Self { shas: HashSet::new(), titles: HashSet::new() };
        let title = |sha: &str| index.get(sha).map(|i| charts[*i].title.clone());
        for p in history.plays.iter().rev().take_while(|p| p.at > now - days.max(1) * DAY) {
            if p.at > now - days * DAY {
                out.shas.insert(p.sha.clone());
            }
            // 譜面違いの同じ曲が続かないようにする
            if p.at > now - DAY {
                out.titles.extend(title(&p.sha));
            }
        }
        out.shas.extend(saved.skipped.iter().filter(|s| *s.1 > now - SKIP_DAYS * DAY).map(|s| s.0.clone()));
        for item in &saved.queue {
            out.add(&item.sha, title(&item.sha));
        }
        out
    }

    pub fn add(&mut self, sha: &str, title: Option<String>) {
        self.shas.insert(sha.to_string());
        self.titles.extend(title);
    }
}

/// 足りない分を選んで足す。割合は mix のとおりに保ち、その分類に曲がなければ、mix にある近い分類から補う
#[allow(clippy::too_many_arguments)]
pub fn fill(
    list: &mut Vec<Item>,
    mix: &[(Class, usize)],
    pool: &Pool,
    charts: &[Chart],
    blocked: &mut Blocked,
    tabled_only: bool,
    now: i64,
    rng: &mut Rng,
) {
    let mut wanted = Vec::new();
    for &(class, n) in mix {
        let have = list.iter().filter(|i| i.class == class).count();
        wanted.extend(std::iter::repeat_n(class, n.saturating_sub(have)));
    }
    let size: usize = mix.iter().map(|m| m.1).sum();
    while !wanted.is_empty() && list.len() < size {
        let class = wanted.swap_remove((rng.next() * wanted.len() as f64) as usize);
        let order: &[Class] = match class {
            // 難しさが売りのフォルダなので、ほかの曲で補わない
            Class::Strong => &[Class::Strong],
            Class::Rush => &[Class::Rush],
            Class::Peak => &[Class::Peak],
            Class::Weak => &[Class::Weak, Class::Fit, Class::Easy],
            Class::Fit => &[Class::Fit, Class::Weak, Class::Easy],
            Class::Easy => &[Class::Easy, Class::Fit, Class::Weak],
        };
        let chosen = order.iter().filter(|c| mix.iter().any(|m| m.0 == **c)).find_map(|&class| {
            let weights: Vec<f64> = pool
                .entries
                .iter()
                .map(|(i, c, w)| {
                    let chart = &charts[*i];
                    let ok = *c == class
                        && (chart.tabled || !tabled_only)
                        && !blocked.shas.contains(&chart.sha)
                        && !blocked.titles.contains(&chart.title);
                    if ok { *w } else { 0.0 }
                })
                .collect();
            rng.choose(&weights).map(|e| (pool.entries[e].0, class))
        });
        let Some((i, class)) = chosen else { continue };
        blocked.shas.insert(charts[i].sha.clone());
        blocked.titles.insert(charts[i].title.clone());
        list.push(Item { sha: charts[i].sha.clone(), class, added: now, goal: None });
    }
}

/// 日付が変わったら、「明日やる曲」を「次の10曲」にする
pub fn turn_day(saved: &mut Saved, today: &str) {
    if today.is_empty() || saved.day == today {
        return;
    }
    // 日付が戻るのは、設定の「日付が変わる時刻」を変えたとき。まだ明日ではない
    if !saved.day.is_empty() && *saved.day < *today && !saved.tomorrow.is_empty() {
        saved.queue = std::mem::take(&mut saved.tomorrow);
    }
    saved.day = today.to_string();
}

/// 用意した曲を遊んだら、目標と比べて一覧から外す。外したら true
pub fn settle(saved: &mut Saved, plays: &[Past]) -> bool {
    let mut changed = false;
    for p in plays {
        // 始めてすぐやめたときは、まだ遊んでいないものとして残す
        if p.course || p.reached() * 10 < p.total * 3 {
            continue;
        }
        let find = |list: &[Item]| list.iter().position(|item| item.sha == p.sha && p.at >= item.added);
        let item = if let Some(i) = find(&saved.queue) {
            saved.queue.remove(i)
        } else if let Some(i) = find(&saved.shelf) {
            saved.shelf.remove(i)
        } else if let Some(i) = find(&saved.tomorrow) {
            saved.tomorrow.remove(i)
        } else {
            continue;
        };
        changed = true;
        saved.done = item.goal.map(|goal| Done {
            play_id: p.id,
            lamp_ok: goal.lamp.is_some_and(|l| model::lamp_rank(&p.clear) >= l),
            bp_ok: p.finished() && p.bp() <= goal.bp,
            ex_ok: p.finished() && goal.ex.is_some_and(|ex| p.ex() >= ex),
            goal,
        });
    }
    changed
}

/// 1曲ぶんの、画面に出す内容と目標
pub struct Advice {
    pub goal: Goal,
    pub view: Value,
}

/// CONSTANT と BPM GUIDE。効いているとランプが LIGHT ASSIST EASY までになる
const LAMP_LIMITING: i64 = 1 << 1 | 1 << 5;

pub fn advise(chart: &Chart, look: &Look, cells: &[(u32, u32)], class: Class, model: &Model, history: &History) -> Advice {
    let played: Vec<&Past> = history.plays.iter().filter(|p| p.sha == chart.sha && !p.course).collect();
    let best_lamp = history.lamps.get(&chart.sha).copied().unwrap_or(0);
    let best_bp = played.iter().filter(|p| p.finished()).map(|p| p.bp()).min();
    let mirror = look.mirror_rate < look.rate * 0.95;
    let rate = if mirror { look.mirror_rate } else { look.rate };
    let notes = chart.notes as f64;
    let usual = usual_gauge(history);
    let chance = |g: Gauge| model.chance(g, chart.total, notes, rate);

    let ranks = [3, 4, 5, 6, 7];
    let open: Vec<(Gauge, usize)> = Gauge::ALL.into_iter().zip(ranks).filter(|(_, r)| *r > best_lamp).collect();
    let easy = (Gauge::Easy, EASY_LAMP);
    let target = if class == Class::Strong {
        Some(&easy)
    } else if matches!(class, Class::Rush | Class::Peak) {
        // クリアは目指さず、最後まで叩いてミスを減らす曲
        None
    } else {
        open.iter()
            .rev()
            .find(|(g, _)| chance(*g) >= GOAL_FROM)
            .or_else(|| open.first().filter(|(g, _)| chance(*g) >= CHALLENGE_FROM))
    };

    let expected = (rate * notes * (1.0 + model.empty)).round() as i64;
    let bp = match best_bp {
        Some(best) => expected.min((best as f64 * 0.95).floor() as i64).max(0),
        // 初めての曲は細かい数字に意味がないので、5刻みにする
        None => (expected + 4) / 5 * 5,
    };
    // スコアは、いまの取りこぼしの20分の1を取り返すのを目標にする
    let best_ex = played.iter().filter(|p| p.finished()).map(|p| p.ex()).max();
    let goal = Goal { lamp: target.map(|t| t.1), bp, ex: best_ex.map(|ex| ex + ((chart.notes * 2 - ex) / 20).max(1)) };

    let gauge = target.map_or(usual, |t| t.0);
    let gauge_name = |g: Gauge| ["ASSIST EASY", "EASY", "NORMAL", "HARD", "EX HARD"][g as usize];
    let arrange = if mirror {
        ("MIRROR", "苦手な鍵盤のノーツが減ります")
    } else if played.len() >= 5 {
        ("RANDOM", "何度も遊んだ曲なので、覚えたくせを防ぎます")
    } else {
        ("正規", "")
    };
    let uses_assists =
        history.plays.iter().rev().filter(|p| !p.course).take(50).any(|p| p.assists & LAMP_LIMITING != 0);
    let assist_note = chart.speed_changes && uses_assists && goal.lamp.is_some_and(|l| l >= 4);
    let round5 = |p: f64| ((p * 20.0).round() * 5.0).clamp(5.0, 95.0) as i64;
    let reasons: Vec<Value> = model
        .reasons(cells)
        .into_iter()
        .take(2)
        .map(|(name, share)| json!({ "name": name, "share": (share * 100.0).round() }))
        .collect();
    let view = json!({
        "sha": chart.sha,
        "title": chart.title,
        "subtitle": chart.subtitle,
        "artist": chart.artist,
        "levels": chart.levels,
        "class": class,
        "notes": chart.notes,
        "seconds": chart.seconds,
        "rate": (rate * 1000.0).round() / 10.0,
        "chance": round5(chance(gauge)),
        "gauge": gauge_name(gauge),
        "usual_gauge": gauge_name(usual),
        "usual_chance": round5(chance(usual)),
        "goal_lamp": goal.lamp.map(|l| model::LAMPS[l].1),
        "goal_bp": goal.bp,
        "goal_ex": goal.ex,
        "arrange": arrange.0,
        "arrange_why": arrange.1,
        "assist_note": assist_note,
        "reasons": reasons,
        "plays": played.len(),
        "best_lamp": (best_lamp > 0).then(|| model::LAMPS[best_lamp].1),
        "best_bp": best_bp,
    });
    Advice { goal, view }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chart(i: usize) -> Chart {
        Chart { sha: format!("s{i}"), title: format!("t{i}"), tabled: i % 2 == 0, notes: 1000, ..Default::default() }
    }

    fn setup() -> (Vec<Chart>, Pool, HashMap<String, usize>) {
        let charts: Vec<Chart> = (0..120).map(chart).collect();
        let entries = (0..120).map(|i| (i, [Class::Weak, Class::Fit, Class::Easy][i / 2 % 3], 1.0)).collect();
        let index = charts.iter().enumerate().map(|(i, c)| (c.sha.clone(), i)).collect();
        (charts, Pool { entries, ..Default::default() }, index)
    }

    fn mix(saved: &Saved) -> [usize; 3] {
        MIX.map(|(c, _)| saved.queue.iter().filter(|i| i.class == c).count())
    }

    fn past(sha: &str, at: i64, reached: i64) -> Past {
        let mut counts = [0; 12];
        counts[0] = reached - 40;
        counts[8] = 40;
        counts[10] = 10;
        Past { id: 7, at, sha: sha.into(), total: 1000, counts, clear: "Easy".into(), gauge: "Easy".into(), ..Default::default() }
    }

    #[test]
    fn ten_songs_keep_the_five_three_two_mix_without_repeats() {
        let (charts, pool, index) = setup();
        let mut rng = Rng(1);
        let now = 100 * DAY;
        let history = History { plays: vec![past("s6", now - 5 * DAY, 1000), past("s0", now - 2 * DAY, 1000)], ..Default::default() };
        for _ in 0..50 {
            let mut saved = Saved { skipped: BTreeMap::from([("s2".into(), now - DAY)]), ..Default::default() };
            let mut blocked = Blocked::new(&saved, &history, &charts, &index, now, 3);
            fill(&mut saved.queue, &MIX, &pool, &charts, &mut blocked, true, now, &mut rng);
            assert_eq!(mix(&saved), [5, 3, 2]);
            let shas: HashSet<&str> = saved.queue.iter().map(|i| i.sha.as_str()).collect();
            assert_eq!(shas.len(), 10);
            // 2日前に遊んだ曲、外した曲、表にない曲は出ない
            assert!(!shas.contains("s0") && !shas.contains("s2"));
            assert!(saved.queue.iter().all(|i| charts[index[&i.sha]].tabled));
            // 1曲抜けたら、同じ分類から1曲足す
            let gone = saved.queue.remove(0);
            let mut blocked = Blocked::new(&saved, &history, &charts, &index, now, 3);
            blocked.shas.insert(gone.sha.clone());
            fill(&mut saved.queue, &MIX, &pool, &charts, &mut blocked, true, now, &mut rng);
            assert_eq!(mix(&saved), [5, 3, 2]);
            assert_eq!(saved.queue[9].class, gone.class);
            assert!(saved.queue.iter().all(|i| i.sha != gone.sha));
        }
    }

    #[test]
    fn tomorrows_songs_become_the_next_ten_when_the_day_turns() {
        let item = |sha: &str| Item { sha: sha.into(), class: Class::Fit, added: 0, goal: None };
        let shas = |list: &[Item]| list.iter().map(|i| i.sha.clone()).collect::<Vec<_>>();
        let mut saved = Saved { queue: vec![item("a")], tomorrow: vec![item("b"), item("c")], ..Default::default() };
        // 前の版の記録には日がない。はじめの1回は、日を覚えるだけ
        turn_day(&mut saved, "2026-12-21");
        assert_eq!(shas(&saved.queue), ["a"]);
        // 「日付が変わる時刻」を変えて日が戻っても、まだ入れ替えない
        turn_day(&mut saved, "2026-12-20");
        assert_eq!(shas(&saved.queue), ["a"]);
        turn_day(&mut saved, "2026-12-22");
        assert_eq!((shas(&saved.queue), saved.tomorrow.len()), (vec!["b".to_string(), "c".to_string()], 0));
        // 明日の曲がまだなければ、次の10曲を残す
        turn_day(&mut saved, "2026-12-23");
        assert_eq!(shas(&saved.queue), ["b", "c"]);
        // 明日の曲を今日のうちに遊んだら、外す
        saved.tomorrow = vec![item("d")];
        assert!(settle(&mut saved, &[past("d", 10, 1000)]));
        assert!(saved.tomorrow.is_empty());
    }

    #[test]
    fn heavier_songs_are_chosen_more_often_and_missing_classes_are_covered() {
        let mut rng = Rng(5);
        let mut hits = [0; 3];
        for _ in 0..4000 {
            hits[rng.choose(&[1.0, 0.0, 3.0]).unwrap()] += 1;
        }
        assert_eq!(hits[1], 0);
        assert!((hits[2] as f64 / hits[0] as f64 - 3.0).abs() < 0.5, "{hits:?}");
        assert_eq!(rng.choose(&[0.0, 0.0]), None);

        let charts: Vec<Chart> = (0..6).map(chart).collect();
        let pool = Pool { entries: (0..6).map(|i| (i, Class::Fit, 1.0)).collect(), ..Default::default() };
        let mut saved = Saved::default();
        let mut blocked = Blocked { shas: HashSet::new(), titles: HashSet::new() };
        fill(&mut saved.queue, &MIX, &pool, &charts, &mut blocked, false, 0, &mut rng);
        // 6曲しかなくても止まらず、あるだけ出す
        assert_eq!(saved.queue.len(), 6);
    }

    #[test]
    fn songs_with_a_good_score_and_lamp_graduate() {
        let mut history = History { plays: vec![past("aaa", 1, 1000), past("aa", 2, 1000), past("aa-hard", 3, 1000), past("quit", 4, 900)], ..Default::default() };
        // 1000ノーツで、AA はスコア1556から、AAA は1778から
        for (i, great) in [(0, 180), (1, 300), (2, 300)] {
            history.plays[i].counts[0] -= great;
            history.plays[i].counts[2] = great;
        }
        history.lamps = HashMap::from([("aa".into(), 4), ("aa-hard".into(), 6)]);
        assert_eq!(history.plays[..3].iter().map(|p| p.ex()).collect::<Vec<_>>(), [1740, 1620, 1620]);
        history.plays[0].counts[0] += 40;
        history.plays[0].counts[2] -= 40;
        assert_eq!(graduated(&history), HashSet::from(["aaa", "aa-hard"]));
        assert_eq!(measure(&history), Gauge::Easy);
    }

    #[test]
    fn older_notes_can_still_be_read_and_the_new_ones_by_the_old_version() {
        assert_eq!(serde_json::from_str::<Class>("\"hard\"").unwrap(), Class::Strong);
        assert_eq!(serde_json::to_string(&Class::Strong).unwrap(), "\"hard\"");
        assert!(SHELF.iter().all(|s| s.0 != Class::Easy));
    }

    #[test]
    fn a_missing_high_level_song_is_not_replaced_by_an_easy_one() {
        let charts: Vec<Chart> = (0..40).map(chart).collect();
        let pool = Pool { entries: (0..40).map(|i| (i, if i < 6 { Class::Rush } else { Class::Easy }, 1.0)).collect(), ..Default::default() };
        let mut blocked = Blocked { shas: HashSet::new(), titles: HashSet::new() };
        let mut list = Vec::new();
        fill(&mut list, &[(Class::Rush, 20), (Class::Easy, 5)], &pool, &charts, &mut blocked, false, 0, &mut Rng(2));
        let count = |c: Class| list.iter().filter(|i| i.class == c).count();
        assert_eq!((count(Class::Rush), count(Class::Easy)), (6, 5));
    }

    #[test]
    fn playing_a_suggested_song_checks_the_goal_and_removes_it() {
        let item = |sha: &str| Item { sha: sha.into(), class: Class::Weak, added: 100, goal: Some(Goal { lamp: Some(4), bp: 50, ex: Some(1920) }) };
        let mut saved = Saved { queue: vec![item("a"), item("b")], ..Default::default() };
        // 用意する前のプレイと、すぐやめたプレイでは外さない
        assert!(!settle(&mut saved, &[past("a", 99, 1000), past("a", 200, 100), past("c", 200, 1000)]));
        assert!(settle(&mut saved, &[past("a", 200, 1000)]));
        assert_eq!(saved.queue.len(), 1);
        let done = saved.done.clone().unwrap();
        assert_eq!((done.play_id, done.lamp_ok, done.bp_ok, done.ex_ok), (7, true, true, true));
        // 途中で終わったら、BPの数が少なくても達成にしない
        assert!(settle(&mut saved, &[past("b", 200, 600)]));
        assert!(!saved.done.unwrap().bp_ok);
    }

    #[test]
    fn the_table_gets_every_folder_and_checks_goals_too() {
        let charts: Vec<Chart> = (0..1200).map(chart).collect();
        let class = |i: usize| (i / 2 % 6 < 5).then(|| SHELF[i / 2 % 6].0).unwrap_or(Class::Easy);
        let pool = Pool { entries: (0..1200).map(|i| (i, class(i), 1.0)).collect(), ..Default::default() };
        let mut blocked = Blocked { shas: HashSet::new(), titles: HashSet::new() };
        let mut saved = Saved::default();
        fill(&mut saved.queue, &MIX, &pool, &charts, &mut blocked, true, 100, &mut Rng(3));
        assert!(saved.queue.iter().all(|i| MIX.iter().any(|m| m.0 == i.class)));
        fill(&mut saved.shelf, &SHELF, &pool, &charts, &mut blocked, true, 100, &mut Rng(4));
        for (class, n) in SHELF {
            assert_eq!(saved.shelf.iter().filter(|i| i.class == class).count(), n);
        }
        let all: HashSet<&str> = saved.queue.iter().chain(&saved.shelf).map(|i| i.sha.as_str()).collect();
        assert_eq!(all.len(), 280);
        // 表から選んで遊んだ曲も、目標と比べて外す
        saved.shelf[0].goal = Some(Goal { lamp: Some(4), bp: 10, ex: None });
        let sha = saved.shelf[0].sha.clone();
        assert!(settle(&mut saved, &[past(&sha, 200, 1000)]));
        assert_eq!((saved.queue.len(), saved.shelf.len()), (10, 269));
        let done = saved.done.unwrap();
        assert!(done.lamp_ok && !done.bp_ok);
    }
}
