//! 譜面の特徴を6つの数字で表す「ノーツレーダー」。
//!
//! 項目の名前と、100 を「かなり多い」、200 を上限とする見方は beatmania IIDX にならう。
//! 本家の計算式は公開されていないので、値はこのツールで決めた。本家の数字とは比べられない。

use crate::model::{self, Past};
use bmz_chart::model::{NoteKind, PlayableChart, TimingEventKind};
use std::collections::HashMap;

pub const AXES: [&str; 6] = ["NOTES", "CHORD", "PEAK", "CHARGE", "SCRATCH", "SOF-LAN"];
/// 六角形に並べる順。上から時計回りに NOTES・PEAK・SCRATCH・SOF-LAN・CHARGE・CHORD で、beatmania IIDX と同じ。
/// 控えやスキンに渡す値は AXES の順のままにして、出すときに並べ替える
pub const SEAT: [usize; 6] = [0, 2, 4, 5, 3, 1];
/// 測り方を変えたら増やす。保存してある控えを作り直す目印
pub const VERSION: u32 = 1;
/// 100 とする量。難易度表にある曲の、上から1割ほどがこれを超える
const HUNDRED: [f64; 6] = [20.0, 11.5, 42.0, 1.0, 3.6, 8.0];
/// ない曲が多く、ある曲では桁違いに多い項目。小さい差も見えるように、伸び方をゆるめる
const GENTLE: [bool; 6] = [false, false, false, true, false, true];
pub const TOP: f64 = 200.0;
/// レーダーに数える曲の数 (項目ごと)
pub const BEST: usize = 10;

/// 目盛りを付ける前の量と、画面に出すロングノーツと皿の数
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Raw {
    pub amounts: [f32; 6],
    pub long: u32,
    pub scratch: u32,
}
/// 0〜200 の値
pub type Radar = [f64; 6];

impl Raw {
    /// 小数2桁まで
    pub fn radar(&self) -> Radar {
        std::array::from_fn(|i| {
            let share = f64::from(self.amounts[i]) / HUNDRED[i];
            let share = if GENTLE[i] { share.sqrt() } else { share };
            round((share * 100.0).min(TOP))
        })
    }
    pub fn pack(&self) -> Vec<u32> {
        self.amounts.iter().map(|a| a.to_bits()).chain([self.long, self.scratch]).collect()
    }
    pub fn unpack(words: &[u32]) -> Option<Self> {
        let [amounts @ .., long, scratch] = <[u32; 8]>::try_from(words).ok()?;
        Some(Self { amounts: amounts.map(f32::from_bits), long, scratch })
    }
}

pub fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// レーダーに数えた1曲
#[derive(Debug, Clone, PartialEq)]
pub struct Counted {
    pub sha: String,
    /// 譜面の値
    pub value: f64,
    /// 自己ベストのスコアの割合 (0〜1)
    pub rate: f64,
}

impl Counted {
    pub fn got(&self) -> f64 {
        self.value * self.rate
    }
}

/// 遊ぶ人のレーダー。項目ごとに、クリアした曲の「譜面の値 × スコアの割合」の上位10曲の平均
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mine {
    pub values: Radar,
    pub best: [Vec<Counted>; 6],
}

pub fn mine<'a>(plays: impl Iterator<Item = &'a Past>, radars: &HashMap<String, Raw>) -> Mine {
    let mut rates: HashMap<&str, f64> = HashMap::new();
    for p in plays.filter(|p| !p.course && p.finished() && model::lamp_rank(&p.clear) > model::lamp_rank("Failed")) {
        let rate = rates.entry(&p.sha).or_default();
        *rate = rate.max(p.ex() as f64 / (p.total * 2) as f64);
    }
    let known: Vec<(&str, f64, Radar)> = rates.into_iter().filter_map(|(sha, rate)| Some((sha, rate, radars.get(sha)?.radar()))).collect();
    let mut out = Mine::default();
    for i in 0..AXES.len() {
        let mut all: Vec<Counted> = known.iter().filter(|k| k.2[i] > 0.0).map(|k| Counted { sha: k.0.to_string(), value: k.2[i], rate: k.1 }).collect();
        // 同じ値のときも、いつも同じ順にする
        all.sort_by(|a, b| b.got().total_cmp(&a.got()).then_with(|| a.sha.cmp(&b.sha)));
        all.truncate(BEST);
        // 10曲に満たないうちは、足りない分を0とみなす。1曲だけの偶然で大きく出さない
        out.values[i] = round(all.iter().map(Counted::got).sum::<f64>() / BEST as f64);
        out.best[i] = all;
    }
    out
}

const SECOND: i64 = 1_000_000;
/// 短い譜面で「1秒あたり」が大きくなりすぎないよう、少なくともこの長さとみなす
const SHORTEST: f64 = 30.0;

/// 速さが何倍になったかを、2倍・半分をどちらも1として測る。1か所で2まで
fn jump(old: f64, new: f64) -> f64 {
    if old == new {
        return 0.0;
    }
    // 止まる、逆向きに流れるなどの仕掛け
    if old <= 0.0 || new <= 0.0 {
        return 2.0;
    }
    let size = (new / old).log2().abs();
    // 3%までの揺れは、見た目では分からない
    if size < 0.043 { 0.0 } else { size.min(2.0) }
}

/// 譜面から6つの量を数える。叩くノーツがなければ None
pub fn measure(chart: &PlayableChart) -> Option<Raw> {
    let mut notes: Vec<(i64, bool)> = chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|n| matches!(n.kind, NoteKind::Tap | NoteKind::LongStart))
        .map(|n| (n.time.0, n.lane.is_scratch()))
        .collect();
    notes.sort_unstable();
    let (first, last) = (notes.first()?.0, notes.last()?.0);
    let seconds = ((last - first) as f64 / SECOND as f64).max(SHORTEST);

    let mut peak = 0;
    let mut from = 0;
    for (i, n) in notes.iter().enumerate() {
        while notes[from].0 <= n.0 - SECOND {
            from += 1;
        }
        peak = peak.max(i + 1 - from);
    }
    // 同時に押す数から1を引いた分。2つ同時は1、4つ同時は3
    let extra: usize = notes.chunk_by(|a, b| a.0 == b.0).map(|c| c.len() - 1).sum();
    let scratches = notes.iter().filter(|n| n.1).count();
    let long = chart.lane_notes.iter().flatten().filter(|n| n.kind == NoteKind::LongStart).count();

    let inside = |t: i64| t > first && t <= last;
    let mut change = 0.0;
    let mut bpm = chart.metadata.initial_bpm;
    for e in &chart.timing_events {
        match e.kind {
            TimingEventKind::BpmChange { bpm: next } => {
                if inside(e.time.0) {
                    change += jump(bpm, next);
                }
                bpm = next;
            }
            TimingEventKind::Stop { duration_us } if inside(e.time.0) && duration_us >= SECOND / 20 => {
                change += (duration_us as f64 / SECOND as f64 * 2.0).clamp(0.5, 2.0);
            }
            _ => {}
        }
    }
    let factors = [
        chart.scroll_events.iter().map(|e| (e.time.0, e.factor)).collect::<Vec<_>>(),
        chart.speed_events.iter().map(|e| (e.time.0, e.factor)).collect(),
    ];
    for events in factors {
        let mut now = 1.0;
        for (time, next) in events {
            if inside(time) {
                change += jump(now, next);
            }
            now = next;
        }
    }
    let each = |n: usize| (n as f64 / seconds) as f32;
    Some(Raw {
        amounts: [each(notes.len()), each(extra), peak as f32, each(long), each(scratches), change as f32],
        long: long as u32,
        scratch: scratches as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 絵を描く側も、弐寺と同じ並びになっている
    #[test]
    fn the_picture_uses_the_same_seats() {
        let names = SEAT.map(|i| AXES[i]);
        assert_eq!(names, ["NOTES", "PEAK", "SCRATCH", "SOF-LAN", "CHARGE", "CHORD"]);
        let js = include_str!("radar.js");
        assert!(js.contains(&format!("const SEAT = {SEAT:?};")) && js.contains(&format!("const AXES = {names:?};")));
        let lua = SEAT.map(|i| format!("t[{}]", i + 1)).join(", ");
        assert!(include_str!("../skin/board.lua").contains(&lua));
    }

    /// 1小節が1.6秒 (BPM 150) の譜面を、書いたとおりに読んで測る
    fn of(body: &str) -> Raw {
        let text = format!("#PLAYER 1\n#TITLE t\n#BPM 150\n#RANK 3\n#WAV01 a.wav\n{body}\n");
        let sha = crate::replay::sha256_hex(text.as_bytes());
        let dir = std::env::temp_dir().join(format!("jiriki-radar-{}-{sha}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.bme");
        std::fs::write(&file, &text).unwrap();
        let chart = crate::replay::chart_as_written(&file.to_string_lossy(), &sha).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        measure(&chart).unwrap()
    }

    #[test]
    fn each_amount_is_counted_as_written() {
        // 4つ同時、皿と鍵盤の2つ同時、1つずつが4回
        let raw = of("#00111:01\n#00112:01\n#00113:01\n#00114:01\n#00216:01\n#00211:01\n#00315:01010101");
        let [notes, chord, peak, charge, scratch, change] = raw.amounts;
        assert_eq!((notes, chord), (10.0 / 30.0, 4.0 / 30.0));
        assert_eq!((peak, charge, change), (4.0, 0.0, 0.0));
        assert_eq!((scratch, raw.scratch, raw.long), (1.0 / 30.0, 1, 0));
        // 1秒の間に入る数。ちょうど1秒後は次の1秒に数える (8分の1小節は0.2秒)
        assert_eq!(of("#00111:0101010101010101").amounts[2], 5.0);
        // ロングノーツは、始まりと終わりで1つ
        let long = of("#00151:01010000\n#00212:01");
        assert_eq!((long.long, long.amounts[0], long.amounts[3]), (1, 2.0 / 30.0, 1.0 / 30.0));
    }

    #[test]
    fn only_speed_changes_seen_while_playing_count() {
        let play = "#00111:01\n#00311:01\n";
        let change = |more: &str| of(&format!("{play}{more}")).amounts[5];
        assert_eq!(change(""), 0.0);
        // 2倍と、元に戻る分。最初のノーツの前と、最後のノーツの後は数えない
        assert_eq!(change("#BPM01 300\n#BPM02 150\n#00208:0102"), 2.0);
        assert_eq!(change("#BPM01 300\n#00008:01\n#00408:01"), 0.0);
        // 気づかないほどの揺れは数えない
        assert_eq!(change("#BPM01 152\n#00208:01"), 0.0);
        // 停止は長さに応じて0.5〜2
        assert_eq!(change("#STOP01 48\n#00209:01"), 0.8);
        assert_eq!(change("#STOP01 960\n#00209:01"), 2.0);
    }

    #[test]
    fn the_scale_stops_at_200_and_the_saved_form_keeps_everything() {
        let raw = Raw { amounts: [20.0, 23.0, 21.0, 0.25, 99.0, 2.0], long: 7, scratch: 3000 };
        assert_eq!(raw.radar(), [100.0, 200.0, 50.0, 50.0, 200.0, 50.0]);
        assert_eq!(Raw::unpack(&raw.pack()), Some(raw));
        assert_eq!(Raw::unpack(&raw.pack()[1..]), None);
    }

    #[test]
    fn my_radar_is_the_mean_of_the_best_ten_cleared_songs() {
        let play = |id: i64, sha: &str, clear: &str, pgreat: i64| {
            let mut p = Past { id, at: id, sha: sha.into(), clear: clear.into(), total: 100, ..Default::default() };
            p.counts[0] = pgreat;
            p.counts[4] = 100 - pgreat;
            p
        };
        let mut plays: Vec<Past> = (0..12).map(|i| play(i, &format!("s{i}"), "Easy", 80)).collect();
        // 下手だった方と、クリアしていない曲は数えない
        plays.push(play(20, "s0", "Hard", 50));
        plays.push(play(21, "failed", "Failed", 90));
        let raw = |notes: f32| Raw { amounts: [notes, 0.0, 0.0, 0.0, 0.0, 0.0], long: 0, scratch: 0 };
        let mut radars: HashMap<String, Raw> = (0..12).map(|i| (format!("s{i}"), raw(i as f32))).collect();
        radars.insert("failed".into(), raw(40.0));
        let got = mine(plays.iter(), &radars);
        // 上位10曲は 2〜11 → 譜面の値は 10〜55
        assert_eq!(got.values, [26.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!((got.best[0].len(), got.best[0][0].sha.as_str(), got.best[1].len()), (10, "s11", 0));
        // 1曲だけなら、10分の1
        assert_eq!(mine(plays[11..12].iter(), &radars).values[0], 4.4);
        assert_eq!(mine([].iter(), &radars), Mine::default());
    }

    /// 持っている譜面すべての量を書き出し、目盛りを決めるのに使う
    #[test]
    #[ignore]
    fn what_the_charts_measure() {
        let Ok(out) = std::env::var("JIRIKI_RADAR_OUT") else { return };
        let dir = std::path::PathBuf::from(std::env::var("JIRIKI_BRAIN").unwrap());
        let charts = crate::model::Library::open(&dir.join("library.db")).unwrap().catalog().unwrap();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let rows = std::sync::Mutex::new(Vec::new());
        let started = std::time::Instant::now();
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(c) = charts.get(i) else { break };
                    let raw = std::panic::catch_unwind(|| {
                        c.locations.iter().find_map(|l| crate::replay::chart_as_written(l, &c.sha).ok()).and_then(|c| measure(&c))
                    });
                    if let Ok(Some(raw)) = raw {
                        let r = raw.radar().map(|v| format!("{v:.2}")).join("\t");
                        rows.lock().unwrap().push(format!("{}\t{}\t{}\t{}\t{r}\t{} {}", c.sha, u8::from(c.tabled), c.notes, c.levels.join(","), c.title, c.subtitle));
                    }
                });
            }
        });
        println!("{} of {} charts {:?}", rows.lock().unwrap().len(), charts.len(), started.elapsed());
        std::fs::write(out, rows.into_inner().unwrap().join("\n")).unwrap();
    }
}
