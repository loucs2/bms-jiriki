//! リプレイ (押した時刻・離した時刻) と譜面から、1ノーツごとの判定を再現する。
//!
//! BMZ のリプレイには判定そのものは入っていない。判定は BMZ の部品 (vendor/bmz-judge) で
//! 出し直し、記録された結果と合うかを呼び出し側で確かめる。
//! リプレイも曲のファイルも、読むだけで書き換えない。

use bmz_chart::import::{import_chart_bytes_with_assets, AssetLookup, BmsRandomSource};
use bmz_chart::model::PlayableChart;
use bmz_core::replay::ReplayEvent;
use bmz_core::time::TimeUs;
use bmz_judge::arrange::{self, ArrangeOption};
use bmz_judge::judge::model::{JudgeAlgorithm, JudgeWindows, JudgementEvent};
use bmz_judge::judge::window::JudgeWindowRates;
use bmz_judge::play;
use bmz_judge::rule::RuleMode;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// 中身を確かめたリプレイの版。10 は 7鍵→9鍵 変換で取り込んだものだけなので対象外
const KNOWN_VERSION: u32 = 9;
const REPLAY_LIMIT: u64 = 64 << 20;
const CHART_LIMIT: u64 = 32 << 20;
/// 配置が譜面と変わるアシスト (LEGACY NOTE と EXTRA NOTE)
const CHART_CHANGING_ASSISTS: u64 = 1 << 3 | 1 << 7;

#[derive(Debug, Deserialize)]
struct Kaleid {
    ended_at: TimeUs,
    #[serde(default)]
    scored_through: Option<TimeUs>,
    #[serde(default)]
    options: BTreeMap<String, serde_json::Value>,
}

/// リプレイファイルのうち、使う項目だけ
#[derive(Debug, Deserialize)]
pub struct Replay {
    version: u32,
    chart_sha256: String,
    #[serde(default)]
    ln_policy: String,
    #[serde(default)]
    arrange: String,
    #[serde(default)]
    applied_double_option: String,
    #[serde(default)]
    h_random_threshold_ms: Option<u32>,
    #[serde(default)]
    freq_semitones: Option<i8>,
    #[serde(default)]
    judge_algorithm: Option<JudgeAlgorithm>,
    #[serde(default)]
    judge_revision: u32,
    #[serde(default)]
    judge_window_rates: Option<JudgeWindowRates>,
    #[serde(default)]
    input_excludes_start_margin: bool,
    #[serde(default)]
    arrange_seed: Option<i64>,
    #[serde(default)]
    lr2_seed: Option<u32>,
    #[serde(default)]
    bms_random_choices: Option<Vec<i32>>,
    #[serde(default)]
    bms_switch_choices: Option<Vec<u64>>,
    #[serde(default)]
    seed_scheme: String,
    #[serde(default)]
    s_random_scheme: String,
    #[serde(default)]
    lane_shuffle_pattern: Option<Vec<u8>>,
    #[serde(default)]
    kaleid: Option<Kaleid>,
    events: Vec<ReplayEvent>,
}

/// 再現した1プレイ。`chart` は実際に叩いた配置
pub struct Played {
    pub chart: Arc<PlayableChart>,
    pub events: Vec<ReplayEvent>,
    pub judgements: Vec<JudgementEvent>,
    pub ended_at: TimeUs,
}

/// 記録された場所を、リプレイ用フォルダの中のファイルに直す。外を指すものは開かない
pub fn replay_file(profile_dir: &Path, recorded: &str) -> Option<PathBuf> {
    let relative = Path::new(recorded);
    let mut parts = relative.components();
    let inside = parts.next() == Some(Component::Normal("replay".as_ref()))
        && relative.components().count() >= 2
        && parts.all(|c| matches!(c, Component::Normal(_)));
    inside.then(|| profile_dir.join(relative))
}

fn read_limited(reader: impl Read, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    reader.take(limit + 1).read_to_end(&mut out)?;
    if out.len() as u64 > limit {
        return Err(std::io::Error::other("ファイルが大きすぎます"));
    }
    Ok(out)
}

pub fn load(path: &Path) -> Result<Replay, String> {
    let raw = File::open(path)
        .and_then(|f| read_limited(f, REPLAY_LIMIT))
        .map_err(|e| format!("リプレイを読めません: {e}"))?;
    parse(&raw)
}

/// 新しい BMZ は同じ内容を圧縮して保存するので、先頭の印で見分ける
pub fn parse(raw: &[u8]) -> Result<Replay, String> {
    let changed = |e: String| format!("リプレイの形が、このツールの知っているものと違います。詳細: {e}");
    let unpacked;
    let bytes = if raw.starts_with(&[0x1f, 0x8b]) {
        unpacked = read_limited(flate2::read::GzDecoder::new(raw), REPLAY_LIMIT)
            .map_err(|e| changed(e.to_string()))?;
        &unpacked
    } else {
        raw
    };
    let text = std::str::from_utf8(bytes).map_err(|e| changed(e.to_string()))?;
    let replay: Replay = toml::from_str(text).map_err(|e| changed(e.message().to_string()))?;
    if replay.version > KNOWN_VERSION {
        return Err(changed(format!("第{}版", replay.version)));
    }
    Ok(replay)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn is_chart_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".bms", ".bme", ".bml", ".pms", ".bmson"].iter().any(|ext| name.ends_with(ext))
}

/// 譜面の中身。曲が zip のままでも読む。中身がプレイした譜面と同じことまで確かめる
pub fn read_chart(location: &str, sha256: &str) -> Result<Vec<u8>, String> {
    let fail = |e: String| format!("譜面を読めません: {e}");
    let Some(split) = location.find("!/") else {
        let bytes = File::open(location)
            .and_then(|f| read_limited(f, CHART_LIMIT))
            .map_err(|e| fail(e.to_string()))?;
        return if sha256_hex(&bytes) == sha256 {
            Ok(bytes)
        } else {
            Err("譜面ファイルが、プレイした時から変わっています。".to_string())
        };
    };
    let (container, entry) = (&location[..split], &location[split + 2..]);
    if !container.to_ascii_lowercase().ends_with(".zip") {
        return Err("zip 以外の圧縮ファイルに入った譜面には、まだ対応していません。".to_string());
    }
    let file = File::open(container).map_err(|e| fail(e.to_string()))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| fail(e.to_string()))?;
    // 日本語の名前は zip によって読み方が違うので、名前が合うものを先に、だめなら中身で探す
    let wanted = entry.replace('\\', "/");
    let mut order: Vec<(bool, usize)> = (0..zip.len())
        .filter_map(|i| {
            let name = zip.name_for_index(i)?.replace('\\', "/");
            is_chart_name(&name).then_some((name != wanted, i))
        })
        .collect();
    order.sort_unstable();
    for (_, index) in order {
        let Ok(found) = zip.by_index(index) else { continue };
        if let Ok(bytes) = read_limited(found, CHART_LIMIT) {
            if sha256_hex(&bytes) == sha256 {
                return Ok(bytes);
            }
        }
    }
    Err("曲のファイルの中に、プレイした譜面が見つかりません。".to_string())
}

/// 実際に叩いた配置の譜面を作る
fn build_chart(replay: &mut Replay, location: &str, bytes: &[u8]) -> Result<PlayableChart, String> {
    let random = BmsRandomSource::Choices {
        random: replay.bms_random_choices.clone().unwrap_or_default(),
        switches: replay.bms_switch_choices.clone().unwrap_or_default(),
    };
    let mut chart =
        import_chart_bytes_with_assets(Path::new(location), bytes, random, AssetLookup::Declared)
            .map_err(|e| format!("譜面を読めません: {e}"))?
            .chart;
    bmz_chart::start_margin::apply_start_note_margin(&mut chart);
    if chart.metadata.conditional.is_some() {
        return Err("プレイ中に変化する譜面なので、場所ごとの分析はできません。".to_string());
    }
    if replay.input_excludes_start_margin {
        let margin = chart.metadata.start_note_margin.0;
        for event in &mut replay.events {
            event.time.0 += margin;
            if let Some(after) = &mut event.applied_after {
                after.0 += margin;
            }
        }
        replay.input_excludes_start_margin = false;
    }
    if !play::apply_ln_policy(&mut chart, &replay.ln_policy) {
        return Err(format!("知らないロングノーツの設定です: {}", replay.ln_policy));
    }
    let option = if replay.arrange.is_empty() { "Normal" } else { &replay.arrange };
    let recorded = arrange::Recorded {
        arrange: ArrangeOption::from_name(option).ok_or_else(|| format!("知らない配置です: {option}"))?,
        seed: replay.arrange_seed,
        pattern: replay.lane_shuffle_pattern.as_deref(),
        legacy_seed: replay.version < 4
            || replay.seed_scheme.is_empty()
            || replay.seed_scheme == "legacy_shared_v3",
        s_random_scheme: (replay.version >= 5).then_some(replay.s_random_scheme.as_str()),
        h_random_threshold_ms: replay.h_random_threshold_ms,
    };
    arrange::apply(&mut chart, &recorded).map_err(|e| format!("配置を再現できません: {e}"))?;
    Ok(chart)
}

/// 譜面を、書かれているとおりの配置で読む
pub fn chart_as_written(location: &str, sha256: &str) -> Result<PlayableChart, String> {
    let bytes = read_chart(location, sha256)?;
    let random = BmsRandomSource::Choices { random: vec![], switches: vec![] };
    import_chart_bytes_with_assets(Path::new(location), &bytes, random, AssetLookup::Declared)
        .map(|c| c.chart)
        .map_err(|e| format!("譜面を読めません: {e}"))
}

pub fn reproduce(mut replay: Replay, sha256: &str, locations: &[String]) -> Result<Played, String> {
    if replay.chart_sha256 != sha256 {
        return Err("リプレイとプレイ記録の譜面が違います。".to_string());
    }
    let options = replay.kaleid.as_ref().map(|k| &k.options);
    let option = |name: &str| options.and_then(|o| o.get(name));
    let rule = option("rule_mode").and_then(|v| v.as_str()).unwrap_or("Beatoraja");
    let rule = RuleMode::from_str_opt(rule).ok_or_else(|| format!("知らない判定ルールです: {rule}"))?;
    if rule == RuleMode::Lr2 || replay.lr2_seed.is_some() {
        return Err("LR2ルールのプレイは、場所ごとの分析に対応していません。".to_string());
    }
    if !matches!(replay.applied_double_option.as_str(), "" | "Off") {
        return Err("DP用オプションのプレイは、場所ごとの分析に対応していません。".to_string());
    }
    if replay.freq_semitones.is_some_and(|s| s != 0) {
        return Err("速度を変えたプレイは、場所ごとの分析に対応していません。".to_string());
    }
    let assists = option("assist_mask").and_then(|v| v.as_u64()).unwrap_or(0);
    if assists & CHART_CHANGING_ASSISTS != 0 {
        return Err("譜面が変わるアシストのプレイは、場所ごとの分析に対応していません。".to_string());
    }
    let windows: Option<JudgeWindows> =
        option("judge_windows").and_then(|v| serde_json::from_value(v.clone()).ok());

    let mut last_error = "曲のファイルの場所が、BMZの譜面データにありません。".to_string();
    let (location, bytes) = locations
        .iter()
        .find_map(|l| match read_chart(l, sha256) {
            Ok(bytes) => Some((l, bytes)),
            Err(e) => {
                last_error = e;
                None
            }
        })
        .ok_or(last_error)?;
    let chart = build_chart(&mut replay, location, &bytes)?;
    let ended_at = replay.kaleid.as_ref().map(|k| k.scored_through.unwrap_or(k.ended_at));
    let chart = Arc::new(chart);
    let judgements = play::run(
        &chart,
        &replay.events,
        &play::Rules {
            rule,
            algorithm: replay.judge_algorithm.unwrap_or_default(),
            windows,
            rates: replay.judge_window_rates.unwrap_or_default(),
            judge_revision: replay.judge_revision,
            ends_at: ended_at,
        },
    );
    Ok(Played {
        ended_at: ended_at.unwrap_or(chart.end_time),
        chart,
        events: replay.events,
        judgements,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use rusqlite::Connection;

    /// 本物の記録の複製で、再現した判定が BMZ の記録と合うかを全プレイで調べる。
    /// JIRIKI_SNAP に、library.db・score.db・replay フォルダのある場所を入れて動かす。
    #[test]
    #[ignore]
    fn reproduced_judgements_match_the_records() {
        let dir = PathBuf::from(std::env::var("JIRIKI_SNAP").unwrap());
        let score = Connection::open(dir.join("score.db")).unwrap();
        let library = Connection::open(dir.join("library.db")).unwrap();
        let rows: Vec<(i64, String, String, Vec<i64>, String)> = score
            .prepare(
                "SELECT id, chart_sha256, replay_path, fast_pgreat, slow_pgreat, fast_great, slow_great, fast_good,
                 slow_good, fast_bad, slow_bad, fast_poor, slow_poor, fast_empty_poor, slow_empty_poor, clear_type
                 FROM score_history ORDER BY id",
            )
            .unwrap()
            .query_map([], |r| {
                let counts = (3..15).map(|i| r.get(i)).collect::<rusqlite::Result<_>>()?;
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, counts, r.get(15)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let locations: Vec<Vec<String>> = rows
            .iter()
            .map(|r| {
                library
                    .prepare_cached(
                        "SELECT f.path FROM charts c JOIN chart_file_links l ON l.chart_id = c.id
                         JOIN chart_files f ON f.id = l.chart_file_id WHERE c.sha256 = ?1 ORDER BY f.id",
                    )
                    .unwrap()
                    .query_map([&r.1], |r| r.get(0))
                    .unwrap()
                    .collect::<rusqlite::Result<_>>()
                    .unwrap()
            })
            .collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let lines = std::sync::Mutex::new(BTreeMap::new());
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some((id, sha, path, want, clear)) = rows.get(i) else { return };
                    let started = std::time::Instant::now();
                    let line = match load(&dir.join(path)).and_then(|r| reproduce(r, sha, &locations[i])) {
                        Err(e) => format!("ERR {e}"),
                        Ok(played) => {
                            let got = crate::analysis::counts(&played).to_vec();
                            if let Ok(out) = std::env::var("JIRIKI_DUMP") {
                                let a = crate::analysis::analyze(&played);
                                std::fs::write(Path::new(&out).join(format!("{id}.json")), serde_json::to_string(&a).unwrap()).unwrap();
                            }
                            if &got == want {
                                format!("OK {:?}", started.elapsed())
                            } else {
                                format!("DIFF {clear} got {got:?} want {want:?}")
                            }
                        }
                    };
                    lines.lock().unwrap().insert(*id, line);
                });
            }
        });
        let lines = lines.into_inner().unwrap();
        let count = |p: &str| lines.values().filter(|l| l.starts_with(p)).count();
        for (id, line) in lines.iter().filter(|(_, l)| !l.starts_with("OK")).take(40) {
            println!("{id}: {line}");
        }
        println!("OK {} DIFF {} ERR {} / {}", count("OK"), count("DIFF"), count("ERR"), lines.len());
        println!("{:?}", lines.values().filter(|l| l.starts_with("OK")).max());
    }

    /// BPM150 の小さな譜面。1小節 1.6 秒
    pub const SMALL: &str = "#PLAYER 1\n#TITLE test\n#BPM 150\n#RANK 3\n#WAV01 a.wav\n\
        #00111:0101010101010101\n#00211:01000000\n#00212:00010000\n#00213:00000100\n#00214:00000001\n\
        #00316:01000100\n#00311:01000000\n#00411:01\n#00413:01\n#00419:01\n";

    /// 全ノーツを、決めたずれと長さで叩いたリプレイ
    pub fn replay_text(chart: &[u8], head: &str, presses: &[(&str, i64, i64)]) -> String {
        let mut t = format!(
            "version = 9\nchart_sha256 = \"{}\"\nln_policy = \"ForceLn\"\njudge_revision = 8\n{head}\n",
            sha256_hex(chart)
        );
        let mut edges: Vec<(i64, &str, &str)> = Vec::new();
        for (lane, at, hold) in presses {
            edges.push((*at, lane, "Press"));
            edges.push((at + hold, lane, "Release"));
        }
        edges.sort();
        for (time, lane, kind) in edges {
            t += &format!("[[events]]\nlane = \"{lane}\"\nkind = \"{kind}\"\ntime = {time}\n");
        }
        t
    }

    pub fn play_small(name: &str, head: &str, presses: &[(&str, i64, i64)]) -> Result<Played, String> {
        let file = crate::bmz::tests::temp_dir(name).join("small.bms");
        std::fs::write(&file, SMALL).unwrap();
        let replay = parse(replay_text(SMALL.as_bytes(), head, presses).as_bytes())?;
        reproduce(replay, &sha256_hex(SMALL.as_bytes()), &[file.to_string_lossy().into_owned()])
    }

    #[test]
    fn only_files_inside_the_replay_folder_are_opened() {
        let dir = Path::new("p");
        assert!(replay_file(dir, "replay/a.toml").is_some());
        assert!(replay_file(dir, "replay\\a.bmzreplay").is_some() || cfg!(not(windows)));
        for ng in ["network.db", "replay", "replay/../network.db", "../x", "/replay/a", "C:/replay/a", ""] {
            assert!(replay_file(dir, ng).is_none(), "{ng}");
        }
    }

    #[test]
    fn plain_and_compressed_replays_read_the_same_and_changes_are_reported() {
        use std::io::Write;
        let text = replay_text(b"x", "", &[("Key1", 1_600_000, 50_000)]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(text.as_bytes()).unwrap();
        assert_eq!(parse(text.as_bytes()).unwrap().events, parse(&gz.finish().unwrap()).unwrap().events);
        for broken in [text.replace("version = 9", "version = 99"), text.replace("chart_sha256", "chart_hash"), text.replace("Press", "Down"), "\u{0}".into()] {
            assert!(parse(broken.as_bytes()).unwrap_err().contains("形が"));
        }
    }

    #[test]
    fn judgements_are_reproduced_from_presses() {
        // 1小節目の1鍵8個: 早い・ぴったり・遅い・見逃し…を順に
        let t = |i: i64| 1_600_000 + i * 200_000;
        let presses =
            [("Key1", t(0), 40_000), ("Key1", t(1) - 40_000, 40_000), ("Key1", t(2) + 40_000, 40_000), ("Key1", t(3) + 100_000, 20_000)];
        let c = crate::analysis::counts(&play_small("judge", "", &presses).unwrap());
        assert_eq!(c[0] + c[1], 1, "{c:?}");
        assert_eq!((c[2], c[3]), (1, 1), "{c:?}");
        assert_eq!((c[4], c[5]), (0, 1), "{c:?}");
        // 残り 18 - 4 個は見逃し
        assert_eq!(c.iter().sum::<i64>() - c[10] - c[11], 18, "{c:?}");
        assert_eq!(c[8] + c[9], 14, "{c:?}");
    }

    #[test]
    fn arranged_lanes_are_the_keys_actually_pressed() {
        let t = |i: i64| 1_600_000 + i * 200_000;
        let presses: Vec<_> = (0..8).map(|i| ("Key7", t(i), 40_000)).collect();
        for head in [
            "arrange = \"Mirror\"",
            "arrange = \"Random\"\nlane_shuffle_pattern = [0, 7, 6, 5, 4, 3, 2, 1, 8, 9, 10, 11, 12, 13, 14, 15]",
        ] {
            let c = crate::analysis::counts(&play_small("mirror", head, &presses).unwrap());
            assert_eq!(c[0] + c[1], 8, "{head} {c:?}");
        }
        assert!(play_small("unknown", "arrange = \"Brandnew\"", &presses).is_err_and(|e| e.contains("知らない配置")));
        assert!(play_small("dp", "applied_double_option = \"Battle\"", &presses).is_err());
    }

    #[test]
    fn chart_is_found_in_a_zip_by_content_and_a_changed_chart_is_refused() {
        use std::io::Write;
        let path = crate::bmz::tests::temp_dir("zip").join("song.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, body) in [("a/other.bms", "#BPM 1"), ("a/readme.txt", "x"), ("a/real.bme", SMALL)] {
            zip.start_file(name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let sha = sha256_hex(SMALL.as_bytes());
        let at = |entry: &str| format!("{}!/{entry}", path.to_string_lossy().replace('\\', "/"));
        assert_eq!(read_chart(&at("a/real.bme"), &sha).unwrap(), SMALL.as_bytes());
        // 名前の読み方が違っても、中身で見つける
        assert_eq!(read_chart(&at("文字化け/real.bme"), &sha).unwrap(), SMALL.as_bytes());
        assert!(read_chart(&at("a/real.bme"), &"0".repeat(64)).is_err());
        assert!(read_chart(&path.with_file_name("none.zip!/a.bms").to_string_lossy().replace('\\', "/"), &sha).is_err());
    }
}
