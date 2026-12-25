//! 複製した DB から、画面に出す内容を組み立てる。

use crate::settings::Tally;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// 中身を確かめた BMZ の DB の版。これより新しくても、必要な列があれば動かす
pub const KNOWN_SCORE_VERSION: i64 = 51;
pub const KNOWN_LIBRARY_VERSION: i64 = 51;

const SCORE_COLUMNS: &[&str] = &[
    "id", "chart_sha256", "played_at", "clear_type", "gauge_type", "total_notes", "ex_score", "bp",
    "max_combo", "fast_pgreat", "slow_pgreat", "fast_great", "slow_great", "fast_good", "slow_good",
    "fast_bad", "slow_bad", "fast_poor", "slow_poor", "fast_empty_poor", "slow_empty_poor", "arrange",
    "assist_mask", "autoplay", "source_kind", "course_score_id", "old_clear_type", "old_ex_score", "old_bp",
];
const CHART_COLUMNS: &[&str] = &["id", "sha256", "md5", "title", "subtitle", "artist", "play_level"];

/// 叩いたノーツ数。BMZ の「今日のノーツ」と同じく PGREAT+GREAT+GOOD+BAD
const HIT: &str = "(fast_pgreat+slow_pgreat+fast_great+slow_great+fast_good+slow_good+fast_bad+slow_bad)";
/// BMZ の1日の集計と同じ条件 (自分で遊んだ記録だけ)
const MINE: &str = "source_kind = 'Local' AND autoplay = 0";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Judges {
    pub pgreat: i64,
    pub great: i64,
    pub good: i64,
    pub bad: i64,
    pub poor: i64,
    pub empty_poor: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Best {
    pub lamp: String,
    pub ex: i64,
    pub bp: i64,
    /// これまで最後まで遊んだことがあるか
    pub finished_before: bool,
}

/// そのプレイの前の自己ベスト
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Before {
    /// LAMPS の番号
    pub lamp: usize,
    pub ex: i64,
    pub bp: i64,
}

/// 選曲と1日のまとめに使う、過去の1プレイ
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Past {
    pub id: i64,
    pub at: i64,
    pub sha: String,
    pub replay_path: Option<String>,
    pub total: i64,
    pub counts: [i64; 12],
    pub gauge: String,
    pub clear: String,
    pub assists: i64,
    pub course: bool,
    /// どの日の分か (2026-12-21 の形)。日付が変わる時刻の設定に合わせる
    pub day: String,
    pub old: Option<Before>,
}

impl Past {
    fn sum(&self, judges: std::ops::Range<usize>) -> i64 {
        self.counts[judges.start * 2..judges.end * 2].iter().sum()
    }
    /// 判定まで進んだノーツ数
    pub fn reached(&self) -> i64 {
        self.sum(0..5)
    }
    pub fn finished(&self) -> bool {
        self.total > 0 && self.reached() >= self.total
    }
    pub fn bp(&self) -> i64 {
        self.sum(3..6)
    }
    pub fn ex(&self) -> i64 {
        self.sum(0..1) * 2 + self.sum(1..2)
    }
}

/// 過去のプレイ (古い順) と、曲ごとの最高ランプ
#[derive(Debug, Clone, Default, PartialEq)]
pub struct History {
    pub plays: Vec<Past>,
    pub lamps: HashMap<String, usize>,
    pub today: String,
    /// 日ごとの、履歴に残らなかったノーツ数
    pub unrecorded: BTreeMap<String, i64>,
}

/// 持っている7鍵の譜面
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chart {
    pub sha: String,
    pub title: String,
    pub subtitle: String,
    pub artist: String,
    pub levels: Vec<String>,
    /// 難易度表にあるか
    pub tabled: bool,
    pub notes: i64,
    pub total: f64,
    pub seconds: i64,
    pub speed_changes: bool,
    pub locations: Vec<String>,
}

/// 分析に使う、画面には送らない情報
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    pub replay_path: Option<String>,
    /// PGREAT, GREAT, GOOD, BAD, POOR, 空POOR のそれぞれ FAST, SLOW
    pub counts: [i64; 12],
    /// 譜面ファイルの場所 (同じ譜面が複数の場所にあることもある)
    pub locations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Play {
    pub id: i64,
    pub played_at: i64,
    pub clock: String,
    pub day: String,
    pub sha256: String,
    pub title: String,
    pub subtitle: String,
    pub artist: String,
    pub levels: Vec<String>,
    /// 判定用の名前 (BMZ のまま) と、画面用の名前
    pub clear: String,
    pub lamp: String,
    pub gauge: String,
    pub total_notes: i64,
    pub hit: i64,
    /// まだ来ていなかったノーツ数。0 より大きければ途中終了
    pub unplayed: i64,
    pub ex: i64,
    pub rate: f64,
    pub rank: &'static str,
    /// BMZ が記録した BP (途中終了なら残りのノーツも含む)
    pub bp: i64,
    /// 実際に出した BAD+POOR+空POOR
    pub bp_played: i64,
    pub max_combo: i64,
    pub judges: Judges,
    /// PGREAT 以外の FAST / SLOW (見逃しは含めない)
    pub fast: i64,
    pub slow: i64,
    pub options: Vec<String>,
    pub course: bool,
    pub best: Option<Best>,
    pub lamp_up: bool,
    pub score_up: bool,
    pub bp_up: bool,
    #[serde(skip)]
    pub source: Source,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Today {
    pub label: String,
    /// 合計 (履歴に残るプレイ + 残らないプレイ)
    pub notes: i64,
    pub unrecorded_notes: i64,
    pub plays: i64,
    pub goal: i64,
    pub remaining: i64,
    /// このペースならあと何曲か
    pub songs_left: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Report {
    pub latest: Option<Play>,
    pub today: Today,
    pub plays: Vec<Play>,
    pub notices: Vec<String>,
    #[serde(skip)]
    pub history: Arc<History>,
}

fn columns(con: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    con.prepare(&format!("PRAGMA table_info({table})"))?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect()
}

fn check_columns(con: &Connection, file: &str, table: &str, need: &[&str]) -> Result<(), String> {
    let have = columns(con, table).map_err(|e| broken(file, &e.to_string()))?;
    if have.is_empty() {
        return Err(broken(file, &format!("表「{table}」がありません")));
    }
    let missing: Vec<&str> = need.iter().copied().filter(|c| !have.contains(*c)).collect();
    if !missing.is_empty() {
        return Err(broken(file, &format!("{table} に {} がありません", missing.join(", "))));
    }
    Ok(())
}

fn broken(file: &str, detail: &str) -> String {
    format!(
        "BMZの記録ファイル ({file}) の形が、このツールの知っているものと違います。\
         BMZの更新で変わった可能性があります。詳細: {detail}"
    )
}

fn version_notice(con: &Connection, file: &str, known: i64) -> Option<String> {
    let v: i64 = con.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap_or(0);
    (v > known).then(|| {
        format!(
            "BMZの記録ファイル ({file}) が、確認済みの版より新しくなっています (第{v}版)。\
             必要な項目はそろっているので集計は続けます。"
        )
    })
}

fn open_copy(path: &Path, file: &str) -> Result<Connection, String> {
    let con = Connection::open(path).map_err(|e| broken(file, &e.to_string()))?;
    // 壊れたファイルなら、ここで気付く
    con.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
        .map_err(|e| broken(file, &e.to_string()))?;
    Ok(con)
}

pub struct Library {
    con: Connection,
    has_tables: bool,
    has_files: bool,
    pub notice: Option<String>,
}

#[derive(Default)]
struct Song {
    title: String,
    subtitle: String,
    artist: String,
    levels: Vec<String>,
}

impl Library {
    pub fn open(path: &Path) -> Result<Self, String> {
        let con = open_copy(path, "library.db")?;
        check_columns(&con, "library.db", "charts", CHART_COLUMNS)?;
        let has_tables = check_columns(&con, "library.db", "difficulty_tables", &["id", "symbol", "source_url"]).is_ok()
            && check_columns(
                &con,
                "library.db",
                "difficulty_table_entries",
                &["id", "table_id", "level", "md5", "sha256"],
            )
            .is_ok();
        let has_files = check_columns(&con, "library.db", "chart_files", &["id", "path"]).is_ok()
            && check_columns(&con, "library.db", "chart_file_links", &["chart_id", "chart_file_id"]).is_ok();
        let notice = if has_tables {
            version_notice(&con, "library.db", KNOWN_LIBRARY_VERSION)
        } else {
            Some("難易度表の形が変わったため、レベルは譜面に書かれた数字で表示します。".to_string())
        };
        Ok(Self { con, has_tables, has_files, notice })
    }

    /// BMZ に登録された、このツールの表の場所
    pub fn own_table(&self) -> Option<String> {
        if !self.has_tables {
            return None;
        }
        let sql = "SELECT source_url FROM difficulty_tables WHERE source_url LIKE '%' || ?1 ORDER BY id DESC LIMIT 1";
        self.con.query_row(sql, [OWN_TABLE], |r| r.get(0)).ok()
    }

    /// 譜面ファイルの場所。見つからないときや、表の形が変わったときは空
    fn locations(&self, sha256: &str) -> Vec<String> {
        if !self.has_files {
            return vec![];
        }
        let find = || -> rusqlite::Result<Vec<String>> {
            self.con
                .prepare_cached(
                    "SELECT f.path FROM charts c JOIN chart_file_links l ON l.chart_id = c.id
                     JOIN chart_files f ON f.id = l.chart_file_id WHERE c.sha256 = ?1 ORDER BY f.id",
                )?
                .query_map([sha256], |r| r.get(0))?
                .collect()
        };
        find().unwrap_or_default()
    }

    /// おすすめの候補になる、7鍵の譜面すべて
    pub fn catalog(&self) -> Result<Vec<Chart>, String> {
        const NEED: &[&str] =
            &["mode", "total_notes", "gauge_total", "length_ms", "min_bpm", "max_bpm", "has_bms_random"];
        check_columns(&self.con, "library.db", "charts", NEED)?;
        check_columns(&self.con, "library.db", "chart_files", &["id", "path", "root_id"])?;
        check_columns(&self.con, "library.db", "chart_file_links", &["chart_id", "chart_file_id"])?;
        check_columns(&self.con, "library.db", "roots", &["id", "enabled"])?;
        self.read_catalog().map_err(|e| broken("library.db", &e.to_string()))
    }

    fn read_catalog(&self) -> rusqlite::Result<Vec<Chart>> {
        let mut levels: HashMap<String, Vec<(i64, String)>> = HashMap::new();
        if self.has_tables {
            let mut stmt = self.con.prepare(
                "SELECT e.md5, e.sha256, t.id, t.symbol || e.level FROM difficulty_table_entries e
                 JOIN difficulty_tables t ON t.id = e.table_id WHERE t.source_url NOT LIKE '%' || ?1",
            )?;
            let mut rows = stmt.query([OWN_TABLE])?;
            while let Some(r) = rows.next()? {
                let level = (r.get(2)?, r.get(3)?);
                for key in [r.get::<_, String>(0)?, r.get::<_, String>(1)?].into_iter().filter(|k| !k.is_empty()) {
                    levels.entry(key).or_default().push(level.clone());
                }
            }
        }
        let mut stmt = self.con.prepare(
            "SELECT c.sha256, c.md5, c.title, c.subtitle, c.artist, c.play_level, c.total_notes, c.gauge_total,
                    c.length_ms, c.min_bpm, c.max_bpm, f.path
             FROM charts c JOIN chart_file_links l ON l.chart_id = c.id JOIN chart_files f ON f.id = l.chart_file_id
             LEFT JOIN roots r ON r.id = f.root_id
             WHERE c.mode = '7K' AND COALESCE(c.has_bms_random, 0) = 0 AND COALESCE(r.enabled, 1) <> 0
             ORDER BY c.id, f.id",
        )?;
        let mut rows = stmt.query([])?;
        let mut out: Vec<Chart> = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        while let Some(r) = rows.next()? {
            let sha: String = r.get(0)?;
            let location: String = r.get(11)?;
            // 同じ譜面が複数の場所にあるときは、1つにまとめる
            if let Some(i) = seen.get(&sha) {
                out[*i].locations.push(location);
                continue;
            }
            let md5: String = r.get(1)?;
            let mut found: Vec<(i64, String)> =
                [&md5, &sha].into_iter().filter_map(|k| levels.get(k)).flatten().cloned().collect();
            found.sort();
            found.dedup();
            let tabled = !found.is_empty();
            let mut names: Vec<String> = found.into_iter().map(|l| l.1).collect();
            let written: String = r.get(5)?;
            if names.is_empty() && !written.is_empty() {
                names.push(format!("表なし Lv{written}"));
            }
            let (slow, fast): (Option<f64>, Option<f64>) = (r.get(9)?, r.get(10)?);
            seen.insert(sha.clone(), out.len());
            out.push(Chart {
                sha,
                title: r.get(2)?,
                subtitle: r.get(3)?,
                artist: r.get(4)?,
                levels: names,
                tabled,
                notes: r.get(6)?,
                total: r.get::<_, Option<f64>>(7)?.unwrap_or(0.0),
                seconds: r.get::<_, Option<i64>>(8)?.unwrap_or(0) / 1000,
                speed_changes: slow != fast,
                locations: vec![location],
            });
        }
        Ok(out)
    }

    fn song(&self, sha256: &str) -> rusqlite::Result<Option<Song>> {
        // 同じ譜面が複数の場所にあることがあるので1件に絞る
        let found = self
            .con
            .prepare_cached(
                "SELECT title, subtitle, artist, play_level, md5 FROM charts WHERE sha256 = ?1 ORDER BY id LIMIT 1",
            )?
            .query_row([sha256], |r| {
                Ok((
                    Song { title: r.get(0)?, subtitle: r.get(1)?, artist: r.get(2)?, levels: vec![] },
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .optional()?;
        let Some((mut song, play_level, md5)) = found else { return Ok(None) };
        if self.has_tables {
            let mut stmt = self.con.prepare_cached(
                "SELECT DISTINCT t.id, t.symbol || e.level FROM difficulty_table_entries e
                 JOIN difficulty_tables t ON t.id = e.table_id
                 WHERE e.id IN (SELECT id FROM difficulty_table_entries WHERE md5 = ?1 AND md5 <> ''
                          UNION SELECT id FROM difficulty_table_entries WHERE sha256 = ?2 AND sha256 <> '')
                   AND t.source_url NOT LIKE '%' || ?3
                 ORDER BY t.id",
            )?;
            song.levels =
                stmt.query_map([md5.as_str(), sha256, OWN_TABLE], |r| r.get(1))?.collect::<rusqlite::Result<_>>()?;
        }
        if song.levels.is_empty() && !play_level.is_empty() {
            song.levels.push(format!("表なし Lv{play_level}"));
        }
        Ok(Some(song))
    }
}

/// このツールが BMZ に渡す表。自分の表を「難易度表にある曲」と数えないための目印でもある
pub const OWN_TABLE: &str = "/bmz/jiriki.json";

pub const LAMPS: [(&str, &str); 11] = [
    ("NoPlay", "記録なし"),
    ("Failed", "FAILED"),
    ("AssistEasy", "ASSIST EASY"),
    ("LightAssistEasy", "LIGHT ASSIST EASY"),
    ("Easy", "EASY CLEAR"),
    ("Normal", "CLEAR"),
    ("Hard", "HARD CLEAR"),
    ("ExHard", "EX HARD CLEAR"),
    ("FullCombo", "FULL COMBO"),
    ("Perfect", "PERFECT"),
    ("Max", "MAX"),
];

/// 知らない名前は、BMZ の名前のまま表示する
fn lamp_name(clear: &str) -> &str {
    LAMPS.iter().find(|l| l.0 == clear).map_or(clear, |l| l.1)
}

pub fn lamp_rank(clear: &str) -> usize {
    LAMPS.iter().position(|l| l.0 == clear).unwrap_or(0)
}

fn gauge_name(gauge: &str) -> &str {
    match gauge {
        "AssistEasy" => "ASSIST EASY",
        "Easy" => "EASY",
        "Normal" => "NORMAL",
        "Hard" => "HARD",
        "ExHard" => "EX HARD",
        "Hazard" => "HAZARD",
        "Class" => "段位",
        "ExClass" => "EX段位",
        "ExHardClass" => "EXHARD段位",
        other => other,
    }
}

fn arrange_name(arrange: &str) -> &str {
    match arrange {
        "Normal" => "正規",
        "Mirror" => "MIRROR",
        "Random" => "RANDOM",
        "RRandom" => "R-RANDOM",
        "SRandom" => "S-RANDOM",
        "Spiral" => "SPIRAL",
        "HRandom" => "H-RANDOM",
        "AllScratch" => "ALL-SCR",
        "RandomEx" => "RANDOM-EX",
        "SRandomEx" => "S-RANDOM-EX",
        "FRandom" => "F-RANDOM",
        "MFRandom" => "MF-RANDOM",
        other => other,
    }
}

/// assist_mask の各ビットの意味
const ASSISTS: [&str; 8] = [
    "EXPAND JUDGE", "CONSTANT", "JUDGE AREA", "LEGACY NOTE", "MARK NOTE", "BPM GUIDE", "NO MINE", "EXTRA NOTE",
];

fn rank_name(ex: i64, total: i64) -> &'static str {
    let max = total * 2;
    if max <= 0 {
        return "-";
    }
    (2..=8)
        .rev()
        .find(|k| ex * 9 >= max * k)
        .map_or("F", |k| ["E", "D", "C", "B", "A", "AA", "AAA"][k as usize - 2])
}

fn play_from_row(r: &Row<'_>) -> rusqlite::Result<Play> {
    let n = |name: &str| r.get::<_, i64>(name);
    let pair = |judge: &str| -> rusqlite::Result<(i64, i64)> {
        Ok((n(&format!("fast_{judge}"))?, n(&format!("slow_{judge}"))?))
    };
    let sum = |p: (i64, i64)| p.0 + p.1;
    let (pg, gr, gd) = (pair("pgreat")?, pair("great")?, pair("good")?);
    let (bd, pr, ep) = (pair("bad")?, pair("poor")?, pair("empty_poor")?);
    let counts = [pg.0, pg.1, gr.0, gr.1, gd.0, gd.1, bd.0, bd.1, pr.0, pr.1, ep.0, ep.1];
    let total_notes = n("total_notes")?;
    let hit = sum(pg) + sum(gr) + sum(gd) + sum(bd);
    let clear: String = r.get("clear_type")?;
    let (ex, bp) = (n("ex_score")?, n("bp")?);
    // 段位・コースの1曲は、BMZ がランプなし (NoPlay) として保存する
    let course = r.get::<_, Option<i64>>("course_score_id")?.is_some() || clear == "NoPlay";
    let finished_before: bool = r.get("finished_before")?;
    let old_clear: Option<String> = r.get("old_clear_type")?;
    let old_ex: Option<i64> = r.get("old_ex_score")?;
    let old_bp: Option<i64> = r.get("old_bp")?;
    let best = match (&old_clear, old_ex, old_bp) {
        (Some(c), Some(ex), Some(bp)) => {
            Some(Best { lamp: lamp_name(c).to_string(), ex, bp, finished_before })
        }
        _ => None,
    };
    let mask = n("assist_mask")?;
    let mut options = vec![arrange_name(&r.get::<_, String>("arrange")?).to_string()];
    options.extend(ASSISTS.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, s)| s.to_string()));
    Ok(Play {
        id: n("id")?,
        played_at: n("played_at")?,
        clock: r.get("clock")?,
        day: r.get("day")?,
        sha256: r.get("chart_sha256")?,
        title: String::new(),
        subtitle: String::new(),
        artist: String::new(),
        levels: vec![],
        lamp: if course { "段位・コースの1曲".to_string() } else { lamp_name(&clear).to_string() },
        gauge: gauge_name(&r.get::<_, String>("gauge_type")?).to_string(),
        total_notes,
        hit,
        unplayed: (total_notes - hit - sum(pr)).max(0),
        ex,
        rate: if total_notes > 0 { ex as f64 * 100.0 / (total_notes * 2) as f64 } else { 0.0 },
        rank: rank_name(ex, total_notes),
        bp,
        bp_played: sum(bd) + sum(pr) + sum(ep),
        max_combo: n("max_combo")?,
        judges: Judges {
            pgreat: sum(pg),
            great: sum(gr),
            good: sum(gd),
            bad: sum(bd),
            poor: sum(pr),
            empty_poor: sum(ep),
        },
        fast: gr.0 + gd.0 + bd.0,
        slow: gr.1 + gd.1 + bd.1,
        options,
        lamp_up: !course && lamp_rank(&clear) > old_clear.as_deref().map_or(0, lamp_rank),
        score_up: old_ex.is_some_and(|old| ex > old),
        bp_up: old_bp.is_some_and(|old| bp < old),
        // なくても集計はできるので、列がなければ空にする
        source: Source { replay_path: r.get("replay_path").unwrap_or(None), counts, locations: vec![] },
        course,
        clear,
        best,
    })
}

/// その時刻が入る1日の終わり
pub fn day_ends(now: i64, start_hour: u8) -> Option<i64> {
    day_range(&Connection::open_in_memory().ok()?, now, start_hour).ok().map(|r| r.1)
}

/// この PC の時刻で「時:分」
pub fn clock(at: i64) -> Option<String> {
    let text: String = Connection::open_in_memory().ok()?.query_row("SELECT strftime('%H:%M', ?1, 'unixepoch', 'localtime')", [at], |r| r.get(0)).ok()?;
    Some(text.strip_prefix('0').map_or(text.clone(), str::to_string))
}

/// 今日の始まりと終わり (Unix 秒)。BMZ と同じ計算式
pub fn day_range(con: &Connection, now: i64, start_hour: u8) -> rusqlite::Result<(i64, i64)> {
    con.query_row(
        "SELECT CAST(strftime('%s', date(?1, 'unixepoch', 'localtime', ?2), ?3, 'utc') AS INTEGER),
                CAST(strftime('%s', date(?1, 'unixepoch', 'localtime', ?2), '+1 day', ?3, 'utc') AS INTEGER)",
        params![now, format!("-{start_hour} hours"), format!("+{start_hour} hours")],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

fn has_table(con: &Connection, name: &str) -> bool {
    con.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1", [name], |_| Ok(())).is_ok()
}

/// 履歴に残らないプレイのノーツを、累計との差から数える。
/// 表の形が変わって読めないときは、この分だけ数えるのをやめる。
fn update_tally(con: &Connection, tally: &mut Tally, source: &str, day_start: i64) {
    if !has_table(con, "player_stats") || !has_table(con, "score_unrecorded_plays") {
        return;
    }
    let gap = con.query_row(
        &format!(
            "SELECT (SELECT {HIT} FROM player_stats WHERE id = 1)
                  - (SELECT COALESCE(SUM({HIT}), 0) FROM score_history WHERE {MINE})"
        ),
        [],
        |r| r.get::<_, Option<i64>>(0),
    );
    let Ok(Some(gap)) = gap else { return };
    if tally.source != source {
        *tally = Tally { source: source.to_string(), ..Default::default() };
    }
    if let Some(last) = tally.last_gap {
        // ツールを閉じていた間に前の日の分が混ざったら、分けられないので数えない (多く数えるより安全)
        let mixed: i64 = con
            .query_row(
                "SELECT count(*) FROM score_unrecorded_plays WHERE played_at > ?1 AND played_at < ?2",
                [tally.last_play, day_start],
                |r| r.get(0),
            )
            .unwrap_or(1);
        if gap > last && mixed == 0 {
            *tally.by_day.entry(day_start).or_insert(0) += gap - last;
        }
    }
    tally.last_gap = Some(gap);
    tally.last_play = con
        .query_row("SELECT COALESCE(MAX(played_at), 0) FROM score_unrecorded_plays", [], |r| r.get(0))
        .unwrap_or(tally.last_play);
}

/// 選曲に使う過去の記録。自分で遊んだものだけ
fn history(con: &Connection, now: i64, start_hour: u8, tally: &Tally) -> rusqlite::Result<History> {
    let has_replay = columns(con, "score_history")?.contains("replay_path");
    let shift = format!("-{start_hour} hours");
    let mut stmt = con.prepare(&format!(
        "SELECT id, played_at, chart_sha256, {}, total_notes, gauge_type, clear_type, assist_mask, course_score_id,
                fast_pgreat, slow_pgreat, fast_great, slow_great, fast_good, slow_good, fast_bad, slow_bad,
                fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
                date(played_at, 'unixepoch', 'localtime', ?1), old_clear_type, old_ex_score, old_bp
         FROM score_history WHERE {MINE} ORDER BY played_at, id",
        if has_replay { "replay_path" } else { "NULL" }
    ))?;
    let plays: Vec<Past> = stmt
        .query_map([&shift], |r| {
            let mut counts = [0; 12];
            for (i, c) in counts.iter_mut().enumerate() {
                *c = r.get(9 + i)?;
            }
            let clear: String = r.get(6)?;
            let old = match (r.get::<_, Option<String>>(22)?, r.get(23)?, r.get(24)?) {
                (Some(c), Some(ex), Some(bp)) => Some(Before { lamp: lamp_rank(&c), ex, bp }),
                _ => None,
            };
            Ok(Past {
                id: r.get(0)?,
                at: r.get(1)?,
                sha: r.get(2)?,
                replay_path: r.get(3)?,
                total: r.get(4)?,
                counts,
                gauge: r.get(5)?,
                assists: r.get(7)?,
                course: r.get::<_, Option<i64>>(8)?.is_some() || clear == "NoPlay",
                clear,
                day: r.get(21)?,
                old,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut lamps: HashMap<String, usize> = HashMap::new();
    let mut raise = |sha: &str, clear: &str| {
        let lamp = lamps.entry(sha.to_string()).or_default();
        *lamp = lamp_rank(clear).max(*lamp);
    };
    for p in &plays {
        raise(&p.sha, &p.clear);
    }
    // ほかのソフトから取り込んだランプは、こちらにだけある。表の形が違えば使わない
    if check_columns(con, "score.db", "score_best", &["chart_sha256", "clear_type"]).is_ok() {
        let mut stmt = con.prepare("SELECT chart_sha256, clear_type FROM score_best")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            raise(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?);
        }
    }
    let today = con.query_row("SELECT date(?1, 'unixepoch', 'localtime', ?2)", params![now, shift], |r| r.get(0))?;
    let mut unrecorded = BTreeMap::new();
    for (start, notes) in &tally.by_day {
        // 控えは日の始まりの時刻。後で「日付が変わる時刻」を変えても同じ日になるよう、昼の時刻で日付を決める
        let day: String = con.query_row(
            "SELECT date(?1, 'unixepoch', 'localtime', '+12 hours', ?2)",
            params![start, shift],
            |r| r.get(0),
        )?;
        *unrecorded.entry(day).or_insert(0) += notes;
    }
    Ok(History { plays, lamps, today, unrecorded })
}

pub struct Input<'a> {
    pub score_copy: &'a Path,
    pub library: Option<&'a Library>,
    pub source: &'a str,
    pub now: i64,
    pub goal: i64,
    pub day_start_hour: u8,
}

pub fn build(input: &Input<'_>, tally: &mut Tally) -> Result<Report, String> {
    let con = open_copy(input.score_copy, "score.db")?;
    check_columns(&con, "score.db", "score_history", SCORE_COLUMNS)?;
    let fail = |e: rusqlite::Error| broken("score.db", &e.to_string());
    let mut report = Report::default();
    report.notices.extend(version_notice(&con, "score.db", KNOWN_SCORE_VERSION));

    let (start, end) = day_range(&con, input.now, input.day_start_hour).map_err(fail)?;
    let select = format!(
        "SELECT h.*, strftime('%H:%M', h.played_at, 'unixepoch', 'localtime') AS clock,
                ltrim(strftime('%m', h.played_at, 'unixepoch', 'localtime'), '0') || '/' ||
                ltrim(strftime('%d', h.played_at, 'unixepoch', 'localtime'), '0') AS day,
                EXISTS (SELECT 1 FROM score_history p WHERE p.chart_sha256 = h.chart_sha256 AND p.id < h.id
                        AND p.fast_pgreat+p.slow_pgreat+p.fast_great+p.slow_great+p.fast_good+p.slow_good
                           +p.fast_bad+p.slow_bad+p.fast_poor+p.slow_poor >= p.total_notes) AS finished_before
         FROM score_history h WHERE h.source_kind = 'Local' AND h.autoplay = 0"
    );
    report.plays = con
        .prepare(&format!("{select} AND h.played_at >= ?1 AND h.played_at < ?2 ORDER BY h.played_at DESC, h.id DESC"))
        .and_then(|mut s| s.query_map([start, end], play_from_row)?.collect())
        .map_err(fail)?;
    report.latest = match report.plays.first() {
        Some(p) => Some(p.clone()),
        None => con
            .query_row(&format!("{select} ORDER BY h.played_at DESC, h.id DESC LIMIT 1"), [], play_from_row)
            .optional()
            .map_err(fail)?,
    };
    update_tally(&con, tally, input.source, start);
    report.history = Arc::new(history(&con, input.now, input.day_start_hour, tally).map_err(fail)?);

    let mut lookup_error = None;
    for play in report.plays.iter_mut().chain(report.latest.iter_mut()) {
        play.source.locations = input.library.map(|l| l.locations(&play.sha256)).unwrap_or_default();
        let song = match input.library.map(|l| l.song(&play.sha256)) {
            Some(Ok(song)) => song,
            Some(Err(e)) => {
                lookup_error = Some(broken("library.db", &e.to_string()));
                None
            }
            None => None,
        };
        match song {
            Some(s) => {
                (play.title, play.subtitle, play.artist, play.levels) = (s.title, s.subtitle, s.artist, s.levels);
            }
            None => play.title = "(曲名が見つからない譜面)".to_string(),
        }
    }
    report.notices.extend(lookup_error);
    if let Some(l) = input.library {
        report.notices.extend(l.notice.clone());
    }

    let unrecorded = tally.by_day.get(&start).copied().unwrap_or(0);
    let notes = report.plays.iter().map(|p| p.hit).sum::<i64>() + unrecorded;
    let remaining = (input.goal - notes).max(0);
    // 「あと何曲」は、最後まで遊んだ曲の平均から出す。すぐやめた曲で平均が下がらないようにする
    let full: Vec<i64> = report.plays.iter().filter(|p| p.unplayed == 0 && p.hit > 0).map(|p| p.hit).collect();
    let songs_left = (!full.is_empty()).then(|| {
        let sum: i64 = full.iter().sum();
        (remaining * full.len() as i64 + sum - 1) / sum
    });
    let label = con
        .query_row(
            "SELECT ltrim(strftime('%m', ?1, 'unixepoch', 'localtime'), '0') || '/' ||
                    ltrim(strftime('%d', ?1, 'unixepoch', 'localtime'), '0')",
            [start],
            |r| r.get(0),
        )
        .map_err(fail)?;
    report.today = Today {
        label,
        notes,
        unrecorded_notes: unrecorded,
        plays: report.plays.len() as i64,
        goal: input.goal,
        remaining,
        songs_left,
    };
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bmz::tests::temp_dir;
    use std::path::PathBuf;

    const NOW: i64 = 1_797_861_600; // 2026-12-21 23:00 (日本時間)

    fn score_db(name: &str) -> (PathBuf, Connection) {
        let path = temp_dir(name).join("score.db");
        let con = Connection::open(&path).unwrap();
        con.execute_batch(
            "CREATE TABLE score_history (id INTEGER PRIMARY KEY, chart_sha256 TEXT, played_at INTEGER, clear_type TEXT,
               gauge_type TEXT, total_notes INTEGER, ex_score INTEGER, bp INTEGER, max_combo INTEGER,
               fast_pgreat INTEGER, slow_pgreat INTEGER, fast_great INTEGER, slow_great INTEGER, fast_good INTEGER, slow_good INTEGER,
               fast_bad INTEGER, slow_bad INTEGER, fast_poor INTEGER, slow_poor INTEGER, fast_empty_poor INTEGER, slow_empty_poor INTEGER,
               arrange TEXT, assist_mask INTEGER, autoplay INTEGER, source_kind TEXT, course_score_id INTEGER,
               old_clear_type TEXT, old_ex_score INTEGER, old_bp INTEGER);
             CREATE TABLE player_stats (id INTEGER PRIMARY KEY, fast_pgreat INTEGER, slow_pgreat INTEGER, fast_great INTEGER, slow_great INTEGER,
               fast_good INTEGER, slow_good INTEGER, fast_bad INTEGER, slow_bad INTEGER);
             INSERT INTO player_stats VALUES (1,0,0,0,0,0,0,0,0);
             CREATE TABLE score_unrecorded_plays (played_at INTEGER);",
        )
        .unwrap();
        (path, con)
    }

    /// 叩いた数 = pg + 10 (GREAT) + 4 (GOOD) + 2 (BAD)、見逃し 3、空POOR 1
    fn add(con: &Connection, id: i64, at: i64, clear: &str, total: i64, pg: i64, old: Option<(&str, i64, i64)>) {
        let unplayed = total - pg - 19;
        con.execute(
            "INSERT INTO score_history VALUES (?1,'aa',?2,?3,'Easy',?4,?5,?6,50, ?7,0, 7,3, 4,0, 0,2, 0,3, 1,0,'Mirror',34,0,'Local',NULL,?8,?9,?10)",
            params![id, at, clear, total, pg * 2 + 10, 6 + unplayed, pg, old.map(|o| o.0), old.map(|o| o.1), old.map(|o| o.2)],
        )
        .unwrap();
        con.execute("UPDATE player_stats SET fast_pgreat = fast_pgreat + ?1 + 16", [pg]).unwrap();
    }

    fn run(path: &Path, now: i64, tally: &mut Tally) -> Result<Report, String> {
        build(&Input { score_copy: path, library: None, source: "x", now, goal: 100_000, day_start_hour: 0 }, tally)
    }

    #[test]
    fn plays_are_put_on_the_day_the_player_means() {
        let (path, con) = score_db("days");
        // NOW は 23:00。4時間後は、暦では次の日の 3:00
        add(&con, 1, NOW, "Easy", 1000, 981, None);
        add(&con, 2, NOW + 4 * 3600, "Normal", 1000, 981, Some(("Easy", 1900, 30)));
        let local = |now: i64| -> String { con.query_row("SELECT date(?1,'unixepoch','localtime')", [now], |r| r.get(0)).unwrap() };
        let read = |hour: u8, tally: &mut Tally| {
            let input = Input { score_copy: &path, library: None, source: "x", now: NOW + 5 * 3600, goal: 1, day_start_hour: hour };
            build(&input, tally).unwrap().history
        };
        let mut tally = Tally::default();
        let h = read(0, &mut tally);
        assert_eq!((h.plays[0].day.clone(), h.plays[1].day.clone()), (local(NOW), local(NOW + 4 * 3600)));
        assert_eq!(h.today, local(NOW + 5 * 3600));
        assert_eq!(h.plays[1].old, Some(Before { lamp: lamp_rank("Easy"), ex: 1900, bp: 30 }));
        // 朝5時までを前の日にすると、同じ日になる
        let h = read(5, &mut tally);
        assert_eq!((&h.plays[1].day, &h.today), (&h.plays[0].day, &h.plays[0].day));
        // 履歴に残らなかった分は、区切りの時刻を変えても同じ日に付く
        let start: i64 = con.query_row("SELECT CAST(strftime('%s', date(?1,'unixepoch','localtime'), 'utc') AS INTEGER)", [NOW], |r| r.get(0)).unwrap();
        tally.by_day.insert(start, 77);
        for hour in [0, 5] {
            assert_eq!(read(hour, &mut tally).unrecorded.get(&local(NOW)), Some(&77));
        }
    }

    #[test]
    fn finished_play_is_compared_with_previous_best() {
        let (path, con) = score_db("finished");
        add(&con, 1, NOW - 600, "Failed", 1000, 5, None);
        add(&con, 2, NOW - 300, "Easy", 1000, 981, Some(("Failed", 20, 982)));
        let r = run(&path, NOW, &mut Tally::default()).unwrap();
        let p = r.latest.unwrap();
        assert_eq!((p.id, p.hit, p.unplayed, p.ex, p.bp, p.bp_played), (2, 997, 0, 1972, 6, 6));
        assert_eq!((p.lamp_up, p.score_up, p.bp_up), (true, true, true));
        assert_eq!((p.fast, p.slow), (11, 5));
        assert_eq!(p.rank, "AAA");
        assert_eq!(p.options, ["MIRROR", "CONSTANT", "BPM GUIDE"]);
        // 前回は途中終了しかないので「はじめての完走」と分かる
        assert!(!p.best.unwrap().finished_before);
        let first = &r.plays[1];
        assert_eq!((first.unplayed, first.bp, first.bp_played), (976, 982, 6));
        assert!(first.best.is_none());
        // 合計は叩いた数だけ。途中でやめた曲の残りは入らない
        assert_eq!(r.today.notes, 997 + 21);
        assert_eq!(r.today.remaining, 100_000 - 1018);
        assert_eq!(r.today.songs_left, Some(100)); // 98982 / 997 の切り上げ
    }

    #[test]
    fn yesterday_autoplay_and_imports_are_not_counted_today() {
        let (path, con) = score_db("filter");
        let (start, end) = day_range(&con, NOW, 0).unwrap();
        assert_eq!(end - start, 86_400);
        add(&con, 1, start - 1, "Easy", 1000, 981, None);
        add(&con, 2, start, "Easy", 1000, 981, None);
        add(&con, 3, start + 5, "Easy", 1000, 981, None);
        add(&con, 4, start + 6, "Easy", 1000, 981, None);
        con.execute_batch(
            "UPDATE score_history SET autoplay=1 WHERE id=3; UPDATE score_history SET source_kind='Beatoraja' WHERE id=4",
        )
        .unwrap();
        let r = run(&path, NOW, &mut Tally::default()).unwrap();
        assert_eq!(r.plays.iter().map(|p| p.id).collect::<Vec<_>>(), [2]);
        assert_eq!(r.today.notes, 997);
        // 翌日になると 0 に戻り、直前の結果は残る
        let next = run(&path, end, &mut Tally::default()).unwrap();
        assert_eq!((next.today.notes, next.latest.unwrap().id), (0, 2));
        // 切り替わり時刻を5時にすると、1時台は前の日になる
        let (s5, _) = day_range(&con, start + 3600, 5).unwrap();
        assert_eq!(s5, start - 86_400 + 5 * 3600);
    }

    #[test]
    fn unrecorded_notes_are_added_only_when_the_day_is_certain() {
        let (path, con) = score_db("tally");
        add(&con, 1, NOW - 600, "Easy", 1000, 981, None);
        con.execute("UPDATE player_stats SET fast_pgreat = fast_pgreat + 5000", []).unwrap();
        let mut tally = Tally::default();
        // 初回は過去の差を今日の分にしない
        assert_eq!(run(&path, NOW, &mut tally).unwrap().today.notes, 997);
        con.execute("UPDATE player_stats SET fast_pgreat = fast_pgreat + 800", []).unwrap();
        con.execute("INSERT INTO score_unrecorded_plays VALUES (?1)", [NOW + 60]).unwrap();
        let r = run(&path, NOW + 90, &mut tally).unwrap();
        assert_eq!((r.today.notes, r.today.unrecorded_notes), (1797, 800));
        // 同じ状態を読み直しても増えない
        assert_eq!(run(&path, NOW + 120, &mut tally).unwrap().today.notes, 1797);
        // 前の日と今日が混ざった分は数えない
        let (_, end) = day_range(&con, NOW, 0).unwrap();
        con.execute("UPDATE player_stats SET fast_pgreat = fast_pgreat + 700", []).unwrap();
        con.execute("INSERT INTO score_unrecorded_plays VALUES (?1)", [end - 10]).unwrap();
        assert_eq!(run(&path, end + 3600, &mut tally).unwrap().today.notes, 0);
    }

    #[test]
    fn changed_database_gives_a_message_instead_of_a_crash() {
        let (path, con) = score_db("changed");
        con.execute("ALTER TABLE score_history RENAME COLUMN bp TO miss_count", []).unwrap();
        let e = run(&path, NOW, &mut Tally::default()).unwrap_err();
        assert!(e.contains("bp") && e.contains("形が"), "{e}");
        con.execute("DROP TABLE score_history", []).unwrap();
        assert!(run(&path, NOW, &mut Tally::default()).is_err());
        // 数字の列に文字が入るようになった場合
        let (path, con) = score_db("types");
        add(&con, 1, NOW - 5, "Easy", 1000, 981, None);
        con.execute("UPDATE score_history SET ex_score = 'abc'", []).unwrap();
        assert!(run(&path, NOW, &mut Tally::default()).is_err());
        // DB ですらない場合
        let junk = path.with_file_name("junk.db");
        std::fs::write(&junk, vec![7u8; 5000]).unwrap();
        assert!(run(&junk, NOW, &mut Tally::default()).is_err());
    }

    #[test]
    fn newer_version_with_extra_columns_still_works_with_a_notice() {
        let (path, con) = score_db("newer");
        add(&con, 1, NOW - 5, "NewLamp", 1000, 981, None);
        con.execute_batch("ALTER TABLE score_history ADD COLUMN freq_semitones INTEGER; PRAGMA user_version = 99;")
            .unwrap();
        let r = run(&path, NOW, &mut Tally::default()).unwrap();
        assert_eq!(r.notices.len(), 1);
        assert_eq!(r.latest.unwrap().lamp, "NewLamp");
    }

    #[test]
    fn course_stage_is_not_shown_as_no_play() {
        let (path, con) = score_db("course");
        add(&con, 1, NOW - 5, "NoPlay", 1000, 981, None);
        let p = run(&path, NOW, &mut Tally::default()).unwrap().latest.unwrap();
        assert!(p.course && !p.lamp_up);
        assert_eq!(p.lamp, "段位・コースの1曲");
    }

    /// 本物の記録の複製で合計を照合する: JIRIKI_SCORE_DB と JIRIKI_NOW を指定して --ignored で実行
    #[test]
    #[ignore]
    fn totals_from_a_real_copy() {
        let path = PathBuf::from(std::env::var("JIRIKI_SCORE_DB").unwrap());
        let now = std::env::var("JIRIKI_NOW").unwrap().parse().unwrap();
        let r = run(&path, now, &mut Tally::default()).unwrap();
        println!("{} notes={} plays={}", r.today.label, r.today.notes, r.today.plays);
    }

    #[test]
    fn ranks_match_the_ninths_rule() {
        assert_eq!(rank_name(1778, 1000), "AAA");
        assert_eq!(rank_name(1777, 1000), "AA");
        assert_eq!(rank_name(0, 1000), "F");
        assert_eq!(rank_name(0, 0), "-");
    }

    #[test]
    fn our_own_table_is_not_counted_as_a_difficulty_table() {
        let path = temp_dir("own-table").join("library.db");
        let con = Connection::open(&path).unwrap();
        con.execute_batch(
            "CREATE TABLE charts (id INTEGER PRIMARY KEY, sha256 TEXT, md5 TEXT, title TEXT, subtitle TEXT, artist TEXT, play_level TEXT,
               total_notes INTEGER, gauge_total REAL, length_ms INTEGER, min_bpm REAL, max_bpm REAL, mode TEXT, has_bms_random INTEGER);
             CREATE TABLE roots (id INTEGER PRIMARY KEY, enabled INTEGER);
             CREATE TABLE chart_files (id INTEGER PRIMARY KEY, path TEXT, root_id INTEGER);
             CREATE TABLE chart_file_links (chart_id INTEGER, chart_file_id INTEGER);
             CREATE TABLE difficulty_tables (id INTEGER PRIMARY KEY, symbol TEXT, source_url TEXT);
             CREATE TABLE difficulty_table_entries (id INTEGER PRIMARY KEY, table_id INTEGER, level TEXT, md5 TEXT, sha256 TEXT);
             INSERT INTO charts VALUES (1,'aa','m1','A','','','11',900,300,90000,150,150,'7K',0), (2,'bb','m2','B','','','12',900,300,90000,150,150,'7K',0);
             INSERT INTO chart_files VALUES (1,'a.bms',NULL), (2,'b.bms',NULL);
             INSERT INTO chart_file_links VALUES (1,1), (2,2);
             INSERT INTO difficulty_tables VALUES (1,'sl','https://example.com/sl.html');
             INSERT INTO difficulty_table_entries VALUES (1,1,'3','m1','');",
        )
        .unwrap();
        let read = || {
            let library = Library::open(&path).unwrap();
            let songs = ["aa", "bb"].map(|sha| library.song(sha).unwrap().unwrap().levels);
            (library.catalog().unwrap(), songs, library.own_table())
        };
        let before = read();
        assert_eq!(before.2, None);
        assert_eq!(before.0.iter().map(|c| c.tabled).collect::<Vec<_>>(), [true, false]);
        assert_eq!(before.1, [vec!["sl3".to_string()], vec!["表なし Lv12".to_string()]]);
        // 自分の表が BMZ に登録されても、曲の見え方は変わらない
        let url = format!("http://127.0.0.1:8765{OWN_TABLE}");
        con.execute("INSERT INTO difficulty_tables VALUES (2,'',?1)", [&url]).unwrap();
        con.execute_batch("INSERT INTO difficulty_table_entries VALUES (2,2,'挑戦','','aa'), (3,2,'苦手','','bb')").unwrap();
        let after = read();
        assert_eq!((after.0, after.1), (before.0, before.1));
        assert_eq!(after.2, Some(url));
    }
}
