//! 「この譜面を遊んだら、どのくらいミスするか」を、これまでのプレイから見積もる。
//!
//! ノーツを「譜面の種類の組み合わせ・混み具合・鍵盤」で区切り (マス)、マスごとのミスの
//! しやすさを記録から求める。遊んでいない譜面でも、マスごとのノーツ数が分かれば見積もれる。
//! 難易度表のレベルは使っていない。

use crate::analysis;
use crate::replay::Played;
use bmz_chart::model::{NoteKind, PlayableChart};
use bmz_core::ids::NoteId;
use bmz_core::judge::Judge;
use std::collections::{BTreeMap, HashMap};

/// マスの決め方を変えたら増やす。保存してある控えを作り直す目印
pub const CELLS_VERSION: u32 = 1;
/// 1秒あたりのノーツ数の区切りと、各区分の代表値
pub const DENSITY_EDGES: [u32; 11] = [3, 5, 7, 9, 11, 13, 15, 18, 21, 25, 30];
const DENSITY_MIDDLE: [f64; 12] = [2.0, 3.5, 5.5, 7.5, 9.5, 11.5, 13.5, 16.0, 19.0, 22.5, 27.0, 33.0];
const KINDS: usize = analysis::KINDS.len();
const KIND_BITS: u32 = KINDS as u32;
const LANE_SHIFT: u32 = KIND_BITS + 4;
/// マスの番号の範囲。種類10 + 混み具合4 + 鍵盤3 ビット
const CODES: usize = 1 << (LANE_SHIFT + 3);
/// 最後にこの数だけ続けて見逃したら、手を止めたとみなす
const GAVE_UP: usize = 12;

/// (マスの番号, ノーツ数)
pub type ChartCells = Vec<(u32, u32)>;
/// (マスの番号, ノーツ数, BADと見逃しの数)
pub type PlayCells = Vec<(u32, u32, u32)>;

fn codes(chart: &PlayableChart) -> HashMap<NoteId, u32> {
    let mode = chart.metadata.key_mode;
    let flags = analysis::classify(chart);
    let notes = || chart.lane_notes.iter().flatten();
    let mut times: Vec<i64> =
        notes().filter(|n| matches!(n.kind, NoteKind::Tap | NoteKind::LongStart)).map(|n| n.time.0).collect();
    times.sort_unstable();
    notes()
        .filter(|n| analysis::is_playable(n.kind))
        .map(|n| {
            let t = n.time.0;
            let around = times.partition_point(|x| *x <= t + 500_000) - times.partition_point(|x| *x < t - 500_000);
            let bucket = DENSITY_EDGES.iter().filter(|e| around >= **e as usize).count() as u32;
            let lane = if n.lane.is_scratch() { 0 } else { mode.side_key(n.lane) as u32 & 7 };
            (n.id, u32::from(flags.get(&n.id).copied().unwrap_or(0)) | bucket << KIND_BITS | lane << LANE_SHIFT)
        })
        .collect()
}

/// マスの中身。lane は 0 が皿、1〜7 が鍵盤
pub struct Cell {
    pub kinds: u32,
    pub bucket: usize,
    pub lane: u32,
}

pub fn cell(code: u32) -> Cell {
    Cell { kinds: code & ((1 << KIND_BITS) - 1), bucket: (code >> KIND_BITS & 15) as usize, lane: code >> LANE_SHIFT }
}

#[cfg(test)]
pub fn code(kinds: u32, bucket: u32, lane: u32) -> u32 {
    kinds | bucket << KIND_BITS | lane << LANE_SHIFT
}

/// MIRROR にしたときのマス (1鍵と7鍵、2鍵と6鍵、3鍵と5鍵が入れ替わる)
fn mirrored(code: u32) -> u32 {
    match code >> LANE_SHIFT {
        0 => code,
        lane => code & ((1 << LANE_SHIFT) - 1) | (8 - lane) << LANE_SHIFT,
    }
}

pub fn chart_cells(chart: &PlayableChart) -> ChartCells {
    let codes = codes(chart);
    let mut out = BTreeMap::new();
    for n in chart.lane_notes.iter().flatten().filter(|n| matches!(n.kind, NoteKind::Tap | NoteKind::LongStart)) {
        *out.entry(codes[&n.id]).or_insert(0) += 1;
    }
    out.into_iter().collect()
}

pub fn played_cells(played: &Played) -> PlayCells {
    let codes = codes(&played.chart);
    let judged: Vec<_> =
        played.judgements.iter().filter(|j| j.affects_score && j.judge != Judge::EmptyPoor).collect();
    let missed = |j: Judge| matches!(j, Judge::Bad | Judge::Poor);
    // 途中で手を止めた後の見逃しは、実力とは関係ないので数えない
    let last_hit = judged.iter().rposition(|j| !missed(j.judge)).map_or(0, |i| i + 1);
    let until = if judged.len() - last_hit >= GAVE_UP { last_hit } else { judged.len() };
    let mut out: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    for j in &judged[..until] {
        let Some(code) = j.note_id.and_then(|id| codes.get(&id)) else { continue };
        let cell = out.entry(*code).or_default();
        cell.0 += 1;
        cell.1 += u32::from(missed(j.judge));
    }
    out.into_iter().map(|(code, (n, m))| (code, n, m)).collect()
}

/// 1プレイぶんの材料
pub struct Sample<'a> {
    pub sha: &'a str,
    pub at: i64,
    pub cells: &'a [(u32, u32, u32)],
    /// PGREAT, GREAT, GOOD, BAD, POOR, 空POOR のそれぞれ FAST, SLOW
    pub counts: [i64; 12],
}

/// 切片 + 混み具合2 + 種類 + 鍵盤7
const N: usize = 3 + KINDS + 7;
/// 古い記録ほど軽く見る。この日数で半分
const HALF_LIFE_DAYS: f64 = 10.0;
/// 記録が少ない項目を、控えめに見積もる強さ
const RIDGE: f64 = 30.0;
/// 見積もりのずれの大きさ (対数)。本人の記録で、過去から未来を予想して確かめた値
const SPREAD: f64 = 0.45;
/// 調子と得意・不得意を決めるときの、ミスの数に対するスコアの重み
const SCORE_WEIGHT: f64 = 0.5;
/// 最近の調子とみなすプレイの数。本人の記録では、40や80より20の方が次のプレイをよく言い当てた
const RECENT_PLAYS: usize = 20;
pub const MIN_SAMPLES: usize = 20;

fn features(code: u32) -> [f64; N] {
    let mut x = [0.0; N];
    let d = DENSITY_MIDDLE[((code >> KIND_BITS & 15) as usize).min(11)].ln() - 2.2;
    (x[0], x[1], x[2]) = (1.0, d, d * d);
    for i in 0..KINDS {
        x[3 + i] = f64::from(code >> i & 1);
    }
    let lane = (code >> LANE_SHIFT) as usize;
    if lane > 0 {
        x[2 + KINDS + lane] = 1.0;
    }
    x
}

fn logistic(w: &[f64; N], code: u32) -> f64 {
    let z: f64 = features(code).iter().zip(w).map(|(a, b)| a * b).sum();
    1.0 / (1.0 + (-z).exp())
}

fn solve(mut a: [[f64; N]; N], mut b: [f64; N]) -> [f64; N] {
    for i in 0..N {
        let pivot = (i..N).max_by(|x, y| a[*x][i].abs().total_cmp(&a[*y][i].abs())).unwrap();
        a.swap(i, pivot);
        b.swap(i, pivot);
        for j in i + 1..N {
            let r = a[j][i] / a[i][i];
            for l in i..N {
                a[j][l] -= r * a[i][l];
            }
            b[j] -= r * b[i];
        }
    }
    for i in (0..N).rev() {
        for l in i + 1..N {
            b[i] -= a[i][l] * b[l];
        }
        b[i] /= a[i][i];
    }
    b
}

fn quantile(values: &mut [f64], q: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * q).round() as usize]
}

/// 正規分布で x 以下になる割合
fn normal_cdf(x: f64) -> f64 {
    let z = x.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.3275911 * z);
    let poly = ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t;
    let tail = poly * (-z * z).exp() / 2.0;
    if x < 0.0 { tail } else { 1.0 - tail }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gauge {
    AssistEasy,
    Easy,
    Normal,
    Hard,
    ExHard,
}

impl Gauge {
    pub const ALL: [Gauge; 5] = [Gauge::AssistEasy, Gauge::Easy, Gauge::Normal, Gauge::Hard, Gauge::ExHard];

    pub fn from_name(name: &str) -> Option<Self> {
        let i = ["AssistEasy", "Easy", "Normal", "Hard", "ExHard"].iter().position(|n| *n == name)?;
        Some(Self::ALL[i])
    }
}

/// 1つの譜面の見積もり
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// BAD と見逃しの割合
    pub rate: f64,
    pub mirror_rate: f64,
    /// 苦手な形があることで、ミスが何倍になっているか
    pub lift: f64,
    /// 遊んだことのない形が多く、見積もりを信用できない
    pub unfamiliar: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Weak {
    pub name: String,
    /// 混み具合が同じ所と比べて、何倍ミスしやすいか
    pub times: f64,
}

pub struct Model {
    table: Vec<f32>,
    /// 苦手な形の影響だけを除いた見積もり
    plain: Vec<f32>,
    w: [f64; N],
    weak: [bool; KINDS],
    /// ミスしにくいと言えるだけの記録がある種類
    known: [bool; KINDS],
    /// 最近の調子と、曲ごとの得意・不得意 (対数)
    recent: f64,
    own: HashMap<String, f64>,
    share_limit: [f64; KINDS],
    pub typical_rate: f64,
    pub highest_rate: f64,
    good: f64,
    bad: f64,
    poor: f64,
    pub empty: f64,
    pub samples: usize,
    /// 1プレイごとの、難しさのわりにミスとスコアが悪かったか (＋) 良かったか (−)。古い順
    pub track: Vec<Track>,
}

pub struct Track {
    pub sha: String,
    pub at: i64,
    pub gap: f64,
}

/// 取りこぼしたスコアの割合。叩いたところまでで数える
fn score_loss(counts: &[i64; 12]) -> f64 {
    let sum = |judge: usize| (counts[judge * 2] + counts[judge * 2 + 1]) as f64;
    let reached = (0..5).map(sum).sum::<f64>().max(1.0);
    (1.0 - (sum(0) * 2.0 + sum(1)) / (reached * 2.0)).max(0.005)
}

/// x が1増えると y がいくつ増えるか
fn slope(x: &[f64], y: &[f64]) -> f64 {
    let n = x.len() as f64;
    let (mx, my) = (x.iter().sum::<f64>() / n, y.iter().sum::<f64>() / n);
    let both: f64 = x.iter().zip(y).map(|(a, b)| (a - mx) * (b - my)).sum();
    let own: f64 = x.iter().map(|a| (a - mx).powi(2)).sum();
    if own > 1e-9 { both / own } else { 0.0 }
}

/// 譜面の難しさのわりに、スコアの取りこぼしが多かったか (＋) 少なかったか (−)
fn score_gaps(plays: &[(f64, f64)]) -> Vec<f64> {
    let (x, y): (Vec<f64>, Vec<f64>) = plays.iter().copied().unzip();
    let (b, n) = (slope(&x, &y), x.len() as f64);
    let (mx, my) = (x.iter().sum::<f64>() / n, y.iter().sum::<f64>() / n);
    x.iter().zip(&y).map(|(x, y)| y - my - b * (x - mx)).collect()
}

fn mean_rate(cells: impl Iterator<Item = (u32, u32)>, table: &[f32]) -> f64 {
    let (mut sum, mut notes) = (0.0, 0.0);
    for (code, n) in cells {
        sum += f64::from(table[code as usize % CODES]) * f64::from(n);
        notes += f64::from(n);
    }
    if notes > 0.0 { sum / notes } else { 0.0 }
}

impl Model {
    /// 材料が足りなければ、使えた記録の数を返す
    pub fn fit(samples: &[Sample<'_>]) -> Result<Self, usize> {
        let totals = |s: &Sample<'_>| s.cells.iter().fold((0u32, 0u32), |a, c| (a.0 + c.1, a.1 + c.2));
        // 短すぎるプレイと、ほとんど叩いていないプレイは実力を表さない
        let mut used: Vec<&Sample<'_>> = samples
            .iter()
            .filter(|s| {
                let (n, m) = totals(s);
                n >= 150 && m * 5 < n
            })
            .collect();
        if used.len() < MIN_SAMPLES {
            return Err(used.len());
        }
        used.sort_by_key(|s| s.at);
        let newest = used.last().unwrap().at;

        // 同じマスはまとめてよいので、先に重みを付けて足し合わせる
        let mut cells: HashMap<u32, (f64, f64)> = HashMap::new();
        let mut evidence = [(0u32, 0u32); KINDS];
        for s in &used {
            let weight = 0.5f64.powf((newest - s.at) as f64 / 86_400.0 / HALF_LIFE_DAYS);
            let mut kinds = [0u32; KINDS];
            for &(code, n, m) in s.cells {
                let c = cells.entry(code % CODES as u32).or_default();
                c.0 += weight * f64::from(n);
                c.1 += weight * f64::from(m);
                for (_, k) in kinds.iter_mut().enumerate().filter(|(i, _)| code >> i & 1 == 1) {
                    *k += n;
                }
            }
            for (e, n) in evidence.iter_mut().zip(kinds) {
                e.0 += n;
                e.1 += u32::from(n >= 10);
            }
        }
        let mut cells: Vec<_> = cells.into_iter().collect();
        cells.sort_unstable_by_key(|c| c.0);
        let mut w = [0.0; N];
        w[0] = -2.7;
        for _ in 0..12 {
            let mut h = [[0.0; N]; N];
            let mut g = [0.0; N];
            for i in 0..N {
                let ridge = if i == 0 { 1e-6 } else { RIDGE };
                h[i][i] = ridge;
                g[i] = if i == 0 { 0.0 } else { -ridge * w[i] };
            }
            for (code, (n, m)) in &cells {
                let x = features(*code);
                let q = logistic(&w, *code);
                let (v, e) = (n * q * (1.0 - q), m - n * q);
                for i in 0..N {
                    if x[i] != 0.0 {
                        g[i] += e * x[i];
                        for j in 0..N {
                            h[i][j] += v * x[i] * x[j];
                        }
                    }
                }
            }
            let step = solve(h, g);
            for i in 0..N {
                w[i] += step[i].clamp(-1.5, 1.5);
            }
            if step.iter().all(|s| s.abs() < 1e-6) {
                break;
            }
        }

        let known = evidence.map(|e| e.0 >= 1000 && e.1 >= 20);
        let mut weak = [false; KINDS];
        let mut plain_w = w;
        for i in 0..KINDS {
            weak[i] = w[3 + i] >= 0.2 && known[i];
            if weak[i] {
                plain_w[3 + i] = 0.0;
            }
        }
        let table: Vec<f32> = (0..CODES as u32).map(|c| logistic(&w, c) as f32).collect();
        let plain: Vec<f32> = (0..CODES as u32).map(|c| logistic(&plain_w, c) as f32).collect();

        let guess = |s: &Sample<'_>| mean_rate(s.cells.iter().map(|c| (c.0, c.1)), &table);
        let gaps: Vec<f64> = used
            .iter()
            .map(|s| {
                let (n, m) = totals(s);
                (f64::from(m) / f64::from(n)).max(0.003).ln() - guess(s).ln()
            })
            .collect();
        let scores = score_gaps(&used.iter().map(|s| (guess(s).ln(), score_loss(&s.counts).ln())).collect::<Vec<_>>());
        // スコアだけが伸びたときも、実力が上がったとみなす
        let follow = slope(&scores, &gaps).clamp(1.0, 2.0);
        let middle = gaps.iter().sum::<f64>() / gaps.len() as f64;
        let gaps: Vec<f64> = gaps.iter().zip(&scores).map(|(m, s)| m * (1.0 - SCORE_WEIGHT) + (middle + s * follow) * SCORE_WEIGHT).collect();
        let last: Vec<f64> = gaps.iter().rev().take(RECENT_PLAYS).copied().collect();
        let recent = last.iter().sum::<f64>() / (last.len() as f64 + 10.0);
        let mut by_song: HashMap<String, (f64, f64)> = HashMap::new();
        for (s, gap) in used.iter().zip(&gaps) {
            let e = by_song.entry(s.sha.to_string()).or_default();
            e.0 += gap - recent;
            e.1 += 1.0;
        }
        // 同じ曲でも毎回ばらつくので、1回だけの記録は半分ほど信じる
        let own = by_song.into_iter().map(|(sha, (sum, n))| (sha, sum / (n + 1.1))).collect();

        let mut share_limit = [0.0; KINDS];
        for (i, limit) in share_limit.iter_mut().enumerate() {
            let mut shares: Vec<f64> = used.iter().map(|s| share(s.cells.iter().map(|c| (c.0, c.1)), i)).collect();
            *limit = quantile(&mut shares, 0.95) * 1.5 + 0.05;
        }
        let mut guesses: Vec<f64> = used.iter().rev().take(150).map(|s| guess(s) * recent.exp()).collect();
        let sum = |judge: usize| used.iter().map(|s| s.counts[judge * 2] + s.counts[judge * 2 + 1]).sum::<i64>() as f64;
        let notes = (sum(0) + sum(1) + sum(2) + sum(3) + sum(4)).max(1.0);
        let misses = (sum(3) + sum(4)).max(1.0);
        Ok(Self {
            typical_rate: quantile(&mut guesses, 0.5),
            highest_rate: quantile(&mut guesses, 0.9),
            table,
            plain,
            w,
            weak,
            known,
            recent,
            own,
            share_limit,
            good: sum(2) / notes,
            bad: sum(3) / misses,
            poor: sum(4) / misses,
            empty: sum(5) / misses,
            samples: used.len(),
            track: used.iter().zip(&gaps).map(|(s, gap)| Track { sha: s.sha.to_string(), at: s.at, gap: *gap }).collect(),
        })
    }

    pub fn look(&self, sha: &str, cells: &[(u32, u32)]) -> Look {
        let adjust = (self.recent + self.own.get(sha).copied().unwrap_or(0.0)).exp();
        let raw = mean_rate(cells.iter().copied(), &self.table);
        let plain = mean_rate(cells.iter().copied(), &self.plain);
        Look {
            rate: (raw * adjust).min(1.0),
            mirror_rate: (mean_rate(cells.iter().map(|c| (mirrored(c.0), c.1)), &self.table) * adjust).min(1.0),
            lift: if plain > 0.0 { raw / plain } else { 1.0 },
            unfamiliar: (0..KINDS).any(|i| share(cells.iter().copied(), i) > self.share_limit[i]),
        }
    }

    /// そのゲージでクリアできる見込み。ゲージの増減が釣り合うミス率と、見積もりとの差から出す
    pub fn chance(&self, gauge: Gauge, total: f64, notes: f64, rate: f64) -> f64 {
        if notes <= 0.0 || rate <= 0.0 {
            return 0.0;
        }
        let total = if total > 0.0 { total } else { (7.605 * notes / (0.01 * notes + 6.5)).max(260.0) };
        let loss = |bad: f64, poor: f64, empty: f64| self.bad * bad + self.poor * poor + self.empty * empty;
        // BMZ の7鍵用ゲージの値 (beatoraja ルール)
        let border = match gauge {
            Gauge::AssistEasy | Gauge::Easy | Gauge::Normal => {
                let gain = total / notes * (1.0 - self.good * 0.5);
                let loss = match gauge {
                    Gauge::AssistEasy => loss(1.5, 3.0, 0.5),
                    Gauge::Easy => loss(1.5, 4.5, 1.0),
                    _ => loss(3.0, 6.0, 2.0),
                };
                gain / (gain + loss)
            }
            Gauge::Hard | Gauge::ExHard => {
                let scale = ((2.0 * total - 320.0) / notes).clamp(0.0, 0.15) / 0.15;
                let (gain, loss) =
                    if gauge == Gauge::Hard { (0.13, loss(5.0, 10.0, 5.0)) } else { (0.1, loss(8.0, 16.0, 8.0)) };
                // 満タンから始まるので、その分だけ余計に耐えられる
                (gain * scale + 80.0 / notes) / (gain * scale + loss)
            }
        };
        normal_cdf((border / rate).ln() / SPREAD)
    }

    /// 譜面に多い、苦手な形 (影響の大きい順) と、その割合
    pub fn reasons(&self, cells: &[(u32, u32)]) -> Vec<(&'static str, f64)> {
        let mut found: Vec<(f64, &'static str, f64)> = (0..KINDS)
            .filter(|i| self.weak[*i])
            .map(|i| {
                let share = share(cells.iter().copied(), i);
                (share * (self.w[3 + i].exp() - 1.0), analysis::KINDS[i], share)
            })
            .filter(|(_, _, share)| *share >= 0.05)
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        found.into_iter().map(|(_, name, share)| (name, share)).collect()
    }

    /// 得意な形。鍵盤の形のうち、混み具合のわりにミスしにくいもの (しにくい順に3つまで)
    pub fn strengths(&self) -> Vec<&'static str> {
        // 「密集」はどの形にも重なり、「速度変化の直後」は形ではないので除く
        let mut found: Vec<usize> = (2..KINDS).filter(|i| ![7, 8].contains(i) && self.known[*i] && self.w[3 + i] < 0.15).collect();
        found.sort_by(|a, b| self.w[3 + a].total_cmp(&self.w[3 + b]));
        found.into_iter().take(3).map(|i| analysis::KINDS[i]).collect()
    }

    /// 苦手な形と鍵盤。倍率の大きい順
    pub fn weaknesses(&self) -> Vec<Weak> {
        let lanes = &self.w[3 + KINDS..];
        let average = lanes.iter().sum::<f64>() / lanes.len() as f64;
        let mut out: Vec<Weak> = (0..KINDS)
            .filter(|i| self.weak[*i])
            .map(|i| Weak { name: analysis::KINDS[i].to_string(), times: self.w[3 + i].exp() })
            .chain(lanes.iter().enumerate().map(|(i, w)| Weak { name: format!("{}鍵", i + 1), times: (w - average).exp() }))
            .filter(|w| w.times >= 1.2)
            .collect();
        out.sort_by(|a, b| b.times.total_cmp(&a.times));
        out
    }
}

/// その種類のノーツの割合
fn share(cells: impl Iterator<Item = (u32, u32)>, kind: usize) -> f64 {
    let (mut inside, mut all) = (0.0, 0.0);
    for (code, n) in cells {
        all += f64::from(n);
        if code >> kind & 1 == 1 {
            inside += f64::from(n);
        }
    }
    if all > 0.0 { inside / all } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{self, tests::play_small};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    const JACK: u32 = 1 << 2;
    const CHORD: u32 = 1 << 3;
    fn code(kinds: u32, lane: u32) -> u32 {
        kinds | 4 << KIND_BITS | lane << LANE_SHIFT
    }

    /// 縦連と5鍵だけミスしやすい人の記録
    fn records(plays: i64) -> Vec<(String, i64, PlayCells)> {
        (0..plays)
            .map(|i| {
                let cells = (1..=7)
                    .flat_map(|lane| [(0, 90, 4), (JACK, 30, 4), (CHORD, 40, 2)].map(|(k, n, m)| {
                        (code(k, lane), n, if lane == 5 { m * 2 } else { m })
                    }))
                    .collect();
                (format!("song{i}"), i * 3600, cells)
            })
            .collect()
    }

    fn fit(records: &[(String, i64, PlayCells)]) -> Result<Model, usize> {
        fit_with(records, |_| 0)
    }

    /// ミスが多いほどスコアも低い記録。better で、その曲だけ GREAT を PGREAT に替える
    fn fit_with(records: &[(String, i64, PlayCells)], better: impl Fn(usize) -> i64) -> Result<Model, usize> {
        let samples: Vec<Sample<'_>> = records
            .iter()
            .enumerate()
            .map(|(i, (sha, at, cells))| {
                let missed: i64 = cells.iter().map(|c| i64::from(c.2)).sum();
                let (great, best) = (missed * 5 / 2, better(i));
                let counts = [900 - missed - great + best, 0, great - best, 0, 60, 0, missed / 4, 0, 0, missed - missed / 4, 20, 0];
                Sample { sha, at: *at, cells, counts }
            })
            .collect();
        Model::fit(&samples)
    }

    #[test]
    fn a_better_score_with_the_same_misses_raises_the_level() {
        // 曲ごとにミスの数が違う記録で、最後の20曲だけスコアが良くなった
        let mut data = records(60);
        for (i, r) in data.iter_mut().enumerate() {
            for c in r.2.iter_mut().filter(|_| i % 3 == 0) {
                c.2 += 1;
            }
        }
        let cells: ChartCells = data[1].2.iter().map(|c| (c.0, c.1)).collect();
        let rate = |m: &Model| m.look("new", &cells).rate;
        let (before, after) = (fit(&data).unwrap(), fit_with(&data, |i| if i >= 40 { 120 } else { 0 }).unwrap());
        assert!(rate(&after) < rate(&before) * 0.97, "{} {}", rate(&after), rate(&before));
        assert_eq!(after.track.len(), 60);
        assert!(after.track[50].gap < after.track[10].gap);
    }

    #[test]
    fn weak_shapes_and_keys_are_found_from_the_records() {
        assert_eq!(fit(&records(19)).err(), Some(19));
        let model = fit(&records(60)).unwrap();
        let weak = model.weaknesses();
        let times = |name: &str| weak.iter().find(|w| w.name == name).map(|w| w.times);
        assert!(times("縦連").unwrap() > 2.0, "{weak:?}");
        assert!(times("5鍵").unwrap() > 1.5, "{weak:?}");
        assert!(times("同時押し（3つ以上）").is_none() && times("1鍵").is_none(), "{weak:?}");

        let jacks = model.look("x", &[(code(JACK, 1), 500), (code(0, 1), 500)]);
        let plain = model.look("x", &[(code(0, 1), 1000)]);
        assert!(jacks.rate > plain.rate && jacks.lift > 1.3 && (plain.lift - 1.0).abs() < 1e-6);
        assert_eq!(model.reasons(&[(code(JACK, 1), 500), (code(0, 1), 500)]), [("縦連", 0.5)]);
        // 5鍵に多い譜面は、MIRROR で3鍵に移ると楽になる
        let fifth = model.look("x", &[(code(0, 5), 1000)]);
        assert!(fifth.mirror_rate < fifth.rate * 0.8);
        // 縦連ばかりの譜面は、これまで遊んだ範囲の外
        assert!(model.look("x", &[(code(JACK, 1), 1000)]).unfamiliar && !plain.unfamiliar);
    }

    #[test]
    fn own_results_on_a_song_move_its_estimate() {
        let mut data = records(60);
        for c in &mut data[59].2 {
            c.2 *= 2;
        }
        let model = fit(&data).unwrap();
        let cells: ChartCells = data[59].2.iter().map(|c| (c.0, c.1)).collect();
        assert!(model.look("song59", &cells).rate > model.look("song1", &cells).rate * 1.2);
    }

    #[test]
    fn harder_gauges_and_more_misses_lower_the_chance() {
        let model = fit(&records(60)).unwrap();
        let chances = Gauge::ALL.map(|g| model.chance(g, 300.0, 1000.0, 0.05));
        assert!(chances.windows(2).all(|w| w[0] >= w[1]), "{chances:?}");
        let at = |rate: f64| model.chance(Gauge::Easy, 300.0, 1000.0, rate);
        assert!(at(0.02) > 0.95 && at(0.2) < 0.05, "{} {}", at(0.02), at(0.2));
        assert!((normal_cdf(0.0) - 0.5).abs() < 1e-6 && (normal_cdf(1.0) - 0.8413).abs() < 1e-3);
        assert_eq!(mirrored(code(JACK, 5)), code(JACK, 3));
        assert_eq!(mirrored(code(1, 0)), code(1, 0));
    }

    #[test]
    fn misses_after_giving_up_are_not_counted() {
        // 18ノーツのうち、はじめの2つだけ叩いてやめた
        let presses = [("Key1", 1_600_000, 40_000), ("Key1", 1_800_000, 40_000)];
        let played = play_small("gaveup", "", &presses).unwrap();
        let cells = played_cells(&played);
        assert_eq!(cells.iter().map(|c| c.1).sum::<u32>(), 2);
        assert_eq!(chart_cells(&played.chart).iter().map(|c| c.1).sum::<u32>(), 18);
    }

    /// 本物の記録で、過去のプレイだけから次のプレイを予想し、どのくらい当たるかを調べる
    #[test]
    #[ignore]
    fn estimates_match_what_happened_next() {
        let dir = PathBuf::from(std::env::var("JIRIKI_SNAP").unwrap());
        let library = crate::model::Library::open(&dir.join("library.db")).unwrap();
        let charts = library.catalog().unwrap();
        let mut tally = Default::default();
        let input = crate::model::Input {
            score_copy: &dir.join("score.db"),
            library: Some(&library),
            source: "x",
            now: 0,
            goal: 1,
            day_start_hour: 0,
        };
        let history = crate::model::build(&input, &mut tally).unwrap().history;
        let next = AtomicUsize::new(0);
        let found = Mutex::new(BTreeMap::new());
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(p) = history.plays.get(i) else { break };
                    let Some(chart) = charts.iter().find(|c| c.sha == p.sha) else { continue };
                    let file = replay::replay_file(&dir, p.replay_path.as_deref().unwrap()).unwrap();
                    if let Ok(played) = replay::load(&file).and_then(|r| replay::reproduce(r, &p.sha, &chart.locations)) {
                        found.lock().unwrap().insert(i, (p, chart, played_cells(&played)));
                    }
                });
            }
        });
        let rows: Vec<_> = found.into_inner().unwrap().into_values().filter(|(p, _, _)| !p.course).collect();
        let sample = |r: &(&'_ crate::model::Past, &crate::model::Chart, PlayCells)| (r.0.sha.clone(), r.0.at, r.0.counts, r.2.clone());
        let owned: Vec<_> = rows.iter().map(sample).collect();
        let samples: Vec<Sample<'_>> =
            owned.iter().map(|(sha, at, counts, cells)| Sample { sha, at: *at, cells, counts: *counts }).collect();
        let (mut pairs, mut bands) = (Vec::new(), [(0.0, 0.0, 0.0); 5]);
        for start in (150..rows.len()).step_by(10) {
            let model = Model::fit(&samples[..start]).unwrap();
            for i in start..(start + 10).min(rows.len()) {
                let (n, m) = owned[i].3.iter().fold((0, 0), |a, c| (a.0 + c.1, a.1 + c.2));
                if n < 150 || m * 5 >= n {
                    continue;
                }
                let cells: ChartCells = owned[i].3.iter().map(|c| (c.0, c.1)).collect();
                let rate = model.look(&owned[i].0, &cells).rate;
                pairs.push((rate.ln(), (f64::from(m) / f64::from(n)).max(0.003).ln()));
                if let Some(g) = Gauge::from_name(&rows[i].0.gauge) {
                    let c = model.chance(g, rows[i].1.total, rows[i].1.notes as f64, rate);
                    let b = &mut bands[((c * 5.0) as usize).min(4)];
                    *b = (b.0 + 1.0, b.1 + c, b.2 + f64::from(u8::from(rows[i].0.clear != "Failed")));
                }
            }
        }
        let n = pairs.len() as f64;
        let mean = pairs.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0 / n, a.1 + p.1 / n));
        let sum = |f: &dyn Fn(&(f64, f64)) -> f64| pairs.iter().map(f).sum::<f64>();
        let corr = sum(&|p| (p.0 - mean.0) * (p.1 - mean.1))
            / (sum(&|p| (p.0 - mean.0).powi(2)) * sum(&|p| (p.1 - mean.1).powi(2))).sqrt();
        let spread = (sum(&|p| (p.1 - p.0 - mean.1 + mean.0).powi(2)) / n).sqrt();
        println!("{n} plays, corr {corr:.3}, bias {:+.3}, spread {spread:.3}", mean.1 - mean.0);
        for (n, said, real) in bands.into_iter().filter(|b| b.0 > 0.0) {
            println!("  said {:.0}%  cleared {:.0}%  ({n} plays)", said / n * 100.0, real / n * 100.0);
        }
        println!("{:?}", Model::fit(&samples).unwrap().weaknesses());
        assert!(corr > 0.5 && spread < 0.45);
    }
}
