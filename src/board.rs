//! スキンに組み込んだ、おすすめ曲とリザルトの詳細に出す文を作って渡す。
//!
//! 1行に「場所の名前・色・文」をタブで区切って書く。並べ方はスキンの側で決める。
//! 書くのは、地力ノートの部品が入っているスキンの data フォルダの中だけ。

use crate::model;
use crate::skin;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Instant;

const SELECT: [&str; 3] = ["customize", "advanced", "jiriki_next"];
const RESULT: [&str; 2] = ["result", "jiriki"];

// 色の名前。スキンの board.lua と同じ
const WHITE: &str = "w";
const MUTED: &str = "m";
const GOOD: &str = "g";
const BAD: &str = "r";
const GOLD: &str = "y";

#[derive(Default)]
struct Lines(String);

impl Lines {
    fn put(&mut self, key: &str, tone: &str, text: impl AsRef<str>) {
        // 曲名に改行やタブがあっても、行の形を崩さない
        let text: String = text.as_ref().chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let text = text.trim();
        if !text.is_empty() {
            self.0 += &format!("{key}\t{tone}\t{text}\n");
        }
    }
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// 3桁ごとに区切る
fn num(v: f64) -> String {
    let digits = (v.round().abs() as i64).to_string();
    let parts: Vec<&str> = digits.as_bytes().rchunks(3).rev().map(|c| std::str::from_utf8(c).unwrap_or("")).collect();
    format!("{}{}", if v.round() < 0.0 { "-" } else { "" }, parts.join(","))
}

/// 今回と前の差。良くなったかどうかを色にする
/// 形の名前から、かっこの説明を省く
fn short(name: &str) -> &str {
    name.split('（').next().unwrap_or(name)
}

fn title(song: &Value) -> String {
    [text(&song["title"]), text(&song["subtitle"])].join(" ").trim().to_string()
}

fn level(song: &Value) -> &str {
    list(&song["levels"]).first().map_or("", text)
}

/// 幅に入らない曲名は、横につぶさずに「…」で切る。width は全角の字の数
fn cut(name: &str, width: f64) -> String {
    let wide = |c: char| match c {
        ' ' | '!' | '\'' | ',' | '.' | ':' | ';' | 'i' | 'j' | 'l' | 'I' | '|' | '(' | ')' | '[' | ']' | '/' => 0.36,
        'm' | 'w' | 'M' | 'W' | '@' => 0.9,
        'A'..='Z' | '&' | '%' | '#' => 0.68,
        c if c.is_ascii() => 0.59,
        '\u{ff61}'..='\u{ff9f}' => 0.5,
        _ => 1.0,
    };
    if name.chars().map(wide).sum::<f64>() <= width {
        return name.to_string();
    }
    let mut left = width - 1.0;
    let kept: String = name.chars().take_while(|c| { left -= wide(*c); left >= 0.0 }).collect();
    format!("{}…", kept.trim_end())
}

/// ふだんの速さで続けたら、あと何曲で、何時ごろ目標に届くか
fn pace(left: f64, p: &Value) -> Option<String> {
    let (per_hour, per_song, now) = (p["per_hour"].as_f64()?, p["per_song"].as_f64()?, p["now"].as_i64()?);
    let hour = p["hour"].as_u64()? as u8;
    let end = model::day_ends(now, hour)?;
    let finish = (((now as f64 + left * 3600.0 / per_hour) / 300.0).ceil() * 300.0) as i64;
    if finish > end {
        let can = (per_hour * (end - now) as f64 / 3600e3).floor() * 1000.0;
        return (can > 0.0).then(|| format!("{hour}時までに約+{}", num(can)));
    }
    Some(format!("あと{}曲・{}ごろ", num((left / per_song).ceil()), model::clock(finish)?))
}

fn today(out: &mut Lines, t: &Value) {
    let (notes, goal) = (f(&t["notes"]), f(&t["goal"]));
    let left = goal - notes;
    // 日付が変わったら、スキンの側で今日の分を消す。ツールが途中で止められても、きのうの数字を残さない
    if let Some(end) = t["until"].as_i64() {
        out.put("until", MUTED, end.to_string());
    }
    out.put("today", WHITE, format!("今日 {} / {}", num(notes), num(goal)));
    let lit = if left <= 0.0 { 50.0 } else if notes > 0.0 { (notes * 50.0 / goal).floor().max(1.0) } else { 0.0 };
    out.put("gauge", WHITE, format!("{lit}"));
    match left {
        _ if left <= 0.0 => out.put("left", GOOD, "今日の目標達成！"),
        _ => out.put("left", MUTED, pace(left, &t["pace"]).unwrap_or_else(|| format!("今日あと {}ノーツ", num(left)))),
    }
}

/// 選曲画面の、おすすめ3曲
pub fn select(d: &Value) -> String {
    let mut out = Lines::default();
    let menu = &d["menu"];
    out.put("head", MUTED, if menu.is_null() { "次のおすすめ".into() } else { format!("{} 残り{}曲", text(&menu["stage"]), num(f(&menu["left"]))) });
    today(&mut out, &d["today"]);
    let behind = f(&d["behind"]);
    // お知らせを出すときは、3曲目の場所を使う
    for (i, s) in list(&d["next"]).iter().take(if behind > 0.0 { 2 } else { 3 }).enumerate() {
        out.put(&format!("song{}_title", i + 1), WHITE, cut(&title(s), 12.6));
        out.put(&format!("song{}_level", i + 1), GOLD, level(s));
    }
    if behind > 0.0 {
        out.put("note", GOOD, format!("新しい曲が{}曲：フォルダでE4", num(behind)));
    }
    out.0
}

/// リザルトの詳細。最初の行は、どの1回の結果かを、スキンが確かめるためのもの。
/// ランプ・BP・スコアの変化はスキンにもともと出ているので、目標との差を主に書く
pub fn result(d: &Value) -> String {
    let mut out = Lines::default();
    out.put("for", text(&d["sha"]), num(f(&d["ex"])).replace(',', ""));
    goal(&mut out, d);
    if let Some(error) = d["error"].as_str() {
        out.put("spot", MUTED, error);
    } else {
        let spots = &list(&d["spots"])[..list(&d["spots"]).len().min(3)];
        if spots.is_empty() {
            out.put("spot", MUTED, "集中した場所はありません");
        }
        let most = spots.iter().map(|s| f(&s["misses"])).fold(1.0, f64::max);
        for (i, s) in spots.iter().enumerate() {
            let key = |name: &str| format!("spot{}_{name}", i + 1);
            let from = f(&s["from"]);
            out.put(&key("at"), WHITE, format!("{}:{:02}", (from / 60.0).floor(), (from % 60.0).floor()));
            let mut what: Vec<&str> = Vec::new();
            for name in list(&s["kinds"]).iter().map(|k| short(text(k))).chain(list(&s["keys"]).iter().map(text)) {
                if !what.contains(&name) {
                    what.push(name);
                }
            }
            what.truncate(2);
            out.put(&key("what"), WHITE, what.join("・"));
            out.put(&key("bar"), WHITE, format!("{}", (f(&s["misses"]) * 50.0 / most).round().max(1.0)));
            out.put(&key("n"), WHITE, num(f(&s["misses"])));
        }
        if let Some(advice) = advice(d) {
            out.put("advice", GOLD, advice);
        }
    }
    let radar = &d["radar"];
    if radar.is_object() {
        out.put("radar_song", WHITE, list(&radar["song"]).iter().map(|v| (f(v).round() as i64).to_string()).collect::<Vec<_>>().join(" "));
        let by = |u: &Value| f(&u["to"]) - f(&u["from"]);
        // 0.1 に満たない伸びは、+0.0 と出てしまうので省く
        let mut up: Vec<&Value> = list(&radar["up"]).iter().filter(|u| by(u) >= 0.05).collect();
        up.sort_by(|a, b| by(b).total_cmp(&by(a)));
        out.put("up_head", MUTED, "伸びた項目");
        for (i, u) in up.iter().take(3).enumerate() {
            out.put(&format!("up{}", i + 1), WHITE, text(&u["axis"]));
            out.put(&format!("up{}_by", i + 1), GOOD, format!("+{:.1}", by(u)));
        }
        if up.is_empty() {
            out.put("up1", MUTED, "なし");
        }
    }
    if let Some(s) = list(&d["next"]).first() {
        out.put("next_title", WHITE, cut(&title(s), 19.5));
        out.put("next_goal", MUTED, format!("{}　目標 {}", level(s), text(&s["goal_lamp"])));
    }
    today(&mut out, &d["today"]);
    out.0
}

/// いちばん上の、大きく出す行
fn goal(out: &mut Lines, d: &Value) {
    let (lamp, bp, best) = (text(&d["lamp"]), f(&d["bp"]), &d["best"]);
    if d["menu_done"] == true {
        out.put("goal_head", MUTED, "今日のメニュー");
        out.put("goal", GOOD, "全部遊びました！");
        return;
    }
    let done = &d["done"];
    if done.is_object() {
        out.put("goal_head", MUTED, "目標");
        let (want, ok) = (text(&done["lamp"]), done["lamp_ok"] == true);
        let left = bp - f(&done["bp"]);
        let bp_ok = done["bp_ok"] == true;
        match want {
            "" => out.put("goal", if bp_ok { WHITE } else { MUTED }, format!("BP {} {}", num(f(&done["bp"])), if bp_ok { "達成" } else { "未達成" })),
            _ => out.put("goal", if ok { WHITE } else { MUTED }, format!("{want} {}", if ok { "達成" } else { "未達成" })),
        }
        match () {
            _ if d["cut"] == true => out.put("goal_note", MUTED, "途中まで"),
            _ if bp_ok => out.put("goal_note", GOOD, "BPも達成"),
            _ if left > 0.0 => out.put("goal_note", MUTED, format!("BPはあと{}", num(left))),
            _ => {}
        }
        return;
    }
    out.put("goal_head", MUTED, "結果");
    out.put("goal", WHITE, lamp);
    match () {
        _ if d["cut"] == true => out.put("goal_note", MUTED, "途中まで"),
        _ if d["lamp_up"] == true && !best.is_null() => out.put("goal_note", GOOD, format!("{} から", text(&best["lamp"]))),
        _ if best.is_null() => out.put("goal_note", MUTED, "はじめての曲"),
        _ if best["finished_before"] == true => {
            let by = f(&d["bp"]) - f(&best["bp"]);
            let tone = if by == 0.0 { MUTED } else if by < 0.0 { GOOD } else { BAD };
            out.put("goal_note", tone, if by == 0.0 { "BP ±0".into() } else { format!("BP {}{}", if by > 0.0 { "+" } else { "" }, num(by)) });
        }
        _ => {}
    }
}

/// いちばん伝えたい1つだけ。崩れた形、離しの遅れ、押すタイミングの順に選ぶ
fn advice(d: &Value) -> Option<String> {
    if let Some(t) = list(&d["trouble"]).first() {
        return Some(format!("{}で崩れています（曲全体の{:.1}倍）", short(text(&t["name"])), f(&t["times"])));
    }
    if let Some(late) = d["late_ms"].as_f64() {
        return Some(format!("後半、離しが{}ms遅れています", num(late)));
    }
    let (fast, slow) = (f(&d["fast"]), f(&d["slow"]));
    let share = (slow * 100.0 / (fast + slow).max(1.0)).round();
    match () {
        _ if fast + slow == 0.0 => None,
        _ if share >= 60.0 => Some(format!("押すのが遅れぎみです（SLOW {share}%）")),
        _ if share <= 40.0 => Some(format!("押すのが早すぎます（FAST {}%）", 100.0 - share)),
        _ => None,
    }
}

/// スキンの部品の、文を置く場所
#[derive(Default)]
pub struct Board {
    looked: Option<Instant>,
    select: Vec<PathBuf>,
    result: Vec<PathBuf>,
    told: [String; 2],
}

impl Board {
    /// 部品の入ったスキンがあるか。data_dir は BMZ のデータフォルダ
    pub fn look(&mut self, data_dir: &Path) {
        if self.looked.is_some_and(|at| at.elapsed() < skin::AGAIN) {
            return;
        }
        self.looked = Some(Instant::now());
        self.select = skin::places(data_dir, &SELECT);
        self.result = skin::places(data_dir, &RESULT);
        // スキンの側で消えたり、作り直されたりした分も、次に書き直す
        self.told = Default::default();
    }

    pub fn has_select(&self) -> bool {
        !self.select.is_empty()
    }

    pub fn has_result(&self) -> bool {
        !self.result.is_empty()
    }

    pub fn tell_select(&mut self, text: String) {
        tell(&self.select, "next.txt", text, &mut self.told[0]);
    }

    pub fn tell_result(&mut self, text: String) {
        tell(&self.result, "result.txt", text, &mut self.told[1]);
    }

    /// ツールを終えるとき。おすすめは残し、時間がたつと合わなくなる文だけを消す
    pub fn leave(&mut self) {
        let keep = |l: &&str| !["until\t", "today\t", "left\t", "gauge\t", "note\t"].iter().any(|k| l.starts_with(k));
        let text: String = self.told[0].lines().filter(keep).map(|l| format!("{l}\n")).collect();
        if !text.is_empty() {
            self.tell_select(text);
        }
        if self.has_result() {
            self.tell_result("\n".into());
        }
    }
}

/// 変わったときだけ書く。書けなければ、次に作ったときにまた試す
fn tell(places: &[PathBuf], name: &str, text: String, told: &mut String) {
    if places.is_empty() || *told == text {
        return;
    }
    let write = |dir: &PathBuf| std::fs::create_dir_all(dir).and_then(|_| skin::put(dir, name, &text));
    if places.iter().try_for_each(write).is_ok() {
        *told = text;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn next() -> Value {
        json!({ "title": "曲\tA", "subtitle": "[HYPER]", "class": "weak", "levels": ["★6", "SB1"], "goal_lamp": "EASY", "goal_bp": 40, "goal_ex": null })
    }

    #[test]
    fn select_has_three_songs_or_a_note() {
        let mut d = json!({ "menu": { "stage": "今日① 苦手を伸ばす", "left": 12 }, "behind": null, "next": [next(), next(), next()], "today": { "notes": 38000, "goal": 100000, "pace": null, "until": 1797962400 } });
        let out = select(&d);
        for line in ["head\tm\t今日① 苦手を伸ばす 残り12曲", "song1_title\tw\t曲 A [HYPER]", "song3_level\ty\t★6", "gauge\tw\t19", "until\tm\t1797962400", "left\tm\t今日あと 62,000ノーツ"] {
            assert!(out.lines().any(|l| l == line), "{line}\n{out}");
        }
        assert!(!out.contains("note\t") && out.lines().all(|l| l.split('\t').count() == 3));
        d["behind"] = json!(4);
        let out = select(&d);
        assert!(out.contains("新しい曲が4曲") && out.contains("song2_title") && !out.contains("song3"));
    }

    #[test]
    fn long_names_end_with_dots() {
        assert_eq!(cut("短い名前 [HYPER]", 11.6), "短い名前 [HYPER]");
        let long = cut("ザァコレンダー [HYPER] とても長い曲名", 11.6);
        assert!(long.ends_with('…') && long.chars().count() < 16, "{long}");
        assert_eq!(cut("あいうえお", 3.0), "あい…");
    }

    fn played() -> Value {
        json!({
            "sha": "ab", "ex": 2139, "bp": 30, "lamp": "EASY CLEAR", "lamp_up": true, "cut": false, "fast": 30, "slow": 70, "late_ms": 12.0,
            "best": { "lamp": "FAILED", "bp": 36, "ex": 2200, "finished_before": true },
            "done": { "lamp": "EASY", "lamp_ok": true, "bp": 25, "bp_ok": false, "ex": null, "ex_ok": false },
            "spots": [{ "from": 65.2, "to": 65.5, "misses": 8, "kinds": ["縦連（同じ鍵盤の連打）", "皿"], "keys": ["皿", "5鍵"] }, { "from": 9.0, "to": 9.5, "misses": 2, "kinds": [], "keys": ["1鍵"] }],
            "trouble": [{ "name": "皿", "times": 4.0 }], "error": null, "next": [next()], "menu_done": false,
            "radar": { "song": [1.4, 2.6, 0, 0, 0, 200], "mine": [50, 1, 2, 3, 4, 5], "up": [{ "axis": "PEAK", "from": 50.0, "to": 50.4 }, { "axis": "CHORD", "from": 50.0, "to": 50.01 }, { "axis": "NOTES", "from": 40.0, "to": 42.0 }] },
            "today": { "notes": 100000, "goal": 100000, "pace": null },
        })
    }

    #[track_caller]
    fn has(out: &str, lines: &[&str]) {
        for line in lines {
            assert!(out.lines().any(|l| l == *line), "{line}\n{out}");
        }
    }

    #[test]
    fn result_names_the_play_and_says_one_thing() {
        let mut d = played();
        let out = result(&d);
        assert_eq!(out.lines().next(), Some("for\tab\t2139"));
        has(&out, &["goal_head\tm\t目標", "goal\tw\tEASY 達成", "goal_note\tm\tBPはあと5", "spot1_at\tw\t1:05", "spot1_what\tw\t縦連・皿", "spot1_bar\tw\t50", "spot2_bar\tw\t13", "spot2_n\tw\t2",
            "advice\ty\t皿で崩れています（曲全体の4.0倍）", "radar_song\tw\t1 3 0 0 0 200", "up1\tw\tNOTES", "up1_by\tg\t+2.0", "up2_by\tg\t+0.4", "next_goal\tm\t★6　目標 EASY", "left\tg\t今日の目標達成！", "gauge\tw\t50"]);
        assert!(!out.contains("up3") && !out.contains("離し"));
        d["trouble"] = json!([]);
        has(&result(&d), &["advice\ty\t後半、離しが12ms遅れています"]);
        d["late_ms"] = Value::Null;
        has(&result(&d), &["advice\ty\t押すのが遅れぎみです（SLOW 70%）"]);
        // おすすめに出ていなかった曲
        d["done"] = Value::Null;
        has(&result(&d), &["goal_head\tm\t結果", "goal\tw\tEASY CLEAR", "goal_note\tg\tFAILED から"]);
        d["lamp_up"] = json!(false);
        has(&result(&d), &["goal_note\tg\tBP -6"]);
        d["menu_done"] = json!(true);
        has(&result(&d), &["goal\tg\t全部遊びました！"]);
        // はじめての曲で、記録も分析もまだない
        let out = result(&json!({ "sha": "ab", "lamp": "FAILED", "cut": true, "ex": 10, "error": "分析しています…" }));
        has(&out, &["spot\tm\t分析しています…", "goal\tw\tFAILED", "goal_note\tm\t途中まで"]);
        assert!(!out.contains("advice") && !out.contains("up_head"));
        has(&result(&json!({ "sha": "ab", "lamp": "FAILED", "ex": 0, "bp": 28 })), &["goal_note\tm\tはじめての曲"]);
    }

    #[test]
    fn pace_uses_the_end_of_the_day() {
        // 1時間に6万ノーツ。残り3万なら30分後に終わる
        let now = 1_797_933_900 / 300 * 300;
        let end = model::day_ends(now, 5).unwrap();
        assert!(end > now && end <= now + 86_400);
        let p = |now: i64| json!({ "per_hour": 60000, "per_song": 1000, "now": now, "hour": 5 });
        assert_eq!(pace(30000.0, &p(end - 7200)).unwrap(), "あと30曲・3:30ごろ");
        assert_eq!(pace(30000.0, &p(end - 600)).unwrap(), "5時までに約+10,000");
    }

    #[test]
    fn only_the_parts_get_text_and_leaving_drops_what_goes_stale() {
        let data = crate::bmz::tests::temp_dir("skin-board");
        let _ = std::fs::remove_dir_all(data.join("skins"));
        let mut board = Board::default();
        board.look(&data);
        assert!(!board.has_select() && !board.has_result());
        board.tell_select("head\tw\tx\n".into());
        assert!(!data.join("skins").exists());

        let part = data.join("skins/a/customize/advanced/jiriki_next");
        std::fs::create_dir_all(&part).unwrap();
        std::fs::write(part.join("parts.lua"), "").unwrap();
        let mut board = Board::default();
        board.look(&data);
        assert!(board.has_select() && !board.has_result());
        board.tell_select("head\tw\tx\ntoday\tw\ty\nnote\tg\tz\n".into());
        board.tell_result("for\n".into());
        let read = || std::fs::read_to_string(part.join("data/next.txt")).unwrap();
        assert!(read().contains("today"));
        board.leave();
        assert_eq!(read(), "head\tw\tx\n");
        assert!(!data.join("skins/a/result").exists());

        // 入れる部品には、スキンを探すときの目印のファイルがある
        for part in ["jiriki_radar", "jiriki_next", "result"] {
            assert!(Path::new(env!("CARGO_MANIFEST_DIR")).join("skin").join(part).join("parts.lua").is_file(), "{part}");
        }
        let part = data.join("skins/a/result/jiriki");
        std::fs::create_dir_all(&part).unwrap();
        std::fs::write(part.join("parts.lua"), "").unwrap();
        let mut board = Board::default();
        board.look(&data);
        assert!(board.has_result());
        board.tell_result("for\tab\t1\n".into());
        let read = || std::fs::read_to_string(part.join("data/result.txt")).unwrap();
        assert_eq!(read(), "for\tab\t1\n");
        board.leave();
        assert_eq!(read(), "\n");
    }
}
