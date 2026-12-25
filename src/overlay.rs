//! BMZ の画面の上に重ねて出す表示。リザルトでは分析を、選曲では次の曲を出す。
//!
//! 場面は BMZ のウィンドウの題名 (bmz-player - Result など) で見分ける。BMZ には何もしない。
//! プレイ中は表示を消し、題名を見る以外の仕事をしない。

use crate::board::{self, Board};
use crate::model;
use crate::win::{self, Rect, Scene};
use crate::scout::shape;
use crate::window::{Call, Slot};
use crate::{detail, now_unix, App};
use crate::settings::Settings;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// レーダーの絵。ツールの画面と共通なので、別のファイルに分けて、画面を渡すときに入れる
pub fn with_radar(page: &str) -> String {
    page.replace("/*RADAR-CSS*/", include_str!("radar.css")).replace("/*RADAR*/", include_str!("radar.js"))
}

pub fn page() -> String {
    with_radar(include_str!("overlay.html"))
}
const LOOK_EVERY: Duration = Duration::from_millis(150);
const REDRAW_EVERY: Duration = Duration::from_millis(500);
/// 「試しに出す」で出しておく時間
const TRY_FOR: Duration = Duration::from_secs(8);
/// リザルトに入ってから、記録を急いで探す時間
const HURRY_FOR: Duration = Duration::from_secs(15);
/// 後半の離しがこれより遅ければ、力みの可能性を知らせる (ミリ秒)。ツールの画面と同じ基準
const TENSION_MS: f64 = 8.0;

/// どの形で出すか
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Full,
    /// 選曲画面の空きに収める、小さい形
    Small,
    /// 選んでいる曲のレーダー
    Radar,
}

/// ふつうの大きさでの幅
const WIDTH: f64 = 400.0;
const SMALL_WIDTH: f64 = 312.0;
const RADAR_WIDTH: f64 = 417.0;
const RADAR_HEIGHT: f64 = 224.0;
// m-select スキンの空いている場所 (1920x1080 の画面での位置)。
// 選曲は、左のリプレイのボタンの下から、跳ねるキャラの頭の上まで。左上の位置で決める
const FREE_SELECT: (f64, f64) = (10.0, 616.0);
const FREE_SELECT_BOTTOM: f64 = 757.0;
// レーダーは「譜面傾向」の枠にちょうど重ねる (この枠の数字のうち、皿・ロング・最大密度は、レーダーの横にも書く)
const FREE_RADAR: (f64, f64) = (663.0, 615.0);
// リザルトは、IR の順位表がある下の帯のすぐ上。右下の位置で決める
const FREE_RESULT: (f64, f64) = (1898.0, 690.0);

/// 出す中身と場所
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub json: String,
    /// 重ねる相手の画面
    pub over: Rect,
    /// settings::PLACES のどれか
    pub place: String,
    pub size: String,
    pub kind: Kind,
}

impl Panel {
    /// 1080p の画面での1ドットを、何ドットにするか
    pub fn scale(&self) -> f64 {
        let size = match self.size.as_str() {
            // 決まった枠に重ねるので、いつも同じ大きさ
            _ if self.kind == Kind::Radar && self.place == "free" => 1.0,
            "s" => 0.85,
            // 小さい形は空きの広さに合わせてあるので、それより大きくしない
            "l" if self.kind != Kind::Small => 1.25,
            _ => 1.0,
        };
        (f64::from(self.over.h) / 1080.0 * size).clamp(0.6, 4.0)
    }

    pub fn width(&self) -> i32 {
        let width = match self.kind {
            Kind::Full => WIDTH,
            Kind::Small => SMALL_WIDTH,
            Kind::Radar => RADAR_WIDTH,
        };
        (width * self.scale()).round() as i32
    }

    /// これより高くしない。高すぎる中身は下を切る
    pub fn max_height(&self) -> i32 {
        let limit = match (self.place.as_str(), self.kind) {
            ("free", Kind::Radar) => RADAR_HEIGHT,
            ("free", Kind::Small) => FREE_SELECT_BOTTOM - FREE_SELECT.1,
            ("free", Kind::Full) => FREE_RESULT.1 - 40.0,
            _ => 1080.0 * 0.96,
        };
        (f64::from(self.over.h) * limit / 1080.0) as i32
    }

    /// 幅と高さが決まったときの、左上の位置
    pub fn place(&self, w: i32, h: i32) -> (i32, i32) {
        if self.place == "free" {
            let at = |(x, y): (f64, f64)| (self.over.x + (f64::from(self.over.w) * x / 1920.0) as i32, self.over.y + (f64::from(self.over.h) * y / 1080.0) as i32);
            return match self.kind {
                Kind::Small => at(FREE_SELECT),
                Kind::Radar => at(FREE_RADAR),
                Kind::Full => {
                    let (right, bottom) = at(FREE_RESULT);
                    (right - w, bottom - h)
                }
            };
        }
        let gap = (f64::from(self.over.h) * 0.02) as i32;
        let (right, bottom) = (self.place.starts_with("right"), self.place.ends_with("bottom"));
        let x = if right { self.over.x + self.over.w - w - gap } else { self.over.x + gap };
        let y = if bottom { self.over.y + self.over.h - h - gap } else { self.over.y + gap };
        (x, y)
    }
}

/// 目立ってミスした形と鍵盤。曲全体の割合と比べる
fn trouble(a: &Value) -> Vec<Value> {
    let f = |v: &Value| v.as_f64().unwrap_or(0.0);
    let base = f(&a["misses"]) / f(&a["notes"]).max(1.0);
    let row = |name: &Value, misses: f64, notes: f64| {
        let times = misses / notes.max(1.0) / base.max(1e-9);
        (notes >= 10.0 && misses >= 5.0 && times >= 1.4).then(|| (times, json!({ "name": name, "times": (times * 10.0).round() / 10.0, "misses": misses })))
    };
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut found: Vec<(f64, Value)> = list(&a["kinds"]).iter().filter_map(|k| row(&k["name"], f(&k["misses"]), f(&k["notes"]))).collect();
    found.extend(list(&a["keys"]).iter().filter(|k| k["name"] != "皿").filter_map(|k| row(&k["name"], f(&k["bad"]) + f(&k["poor"]), f(&k["notes"]))));
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.into_iter().take(3).map(|x| x.1).collect()
}

/// 遊んだ曲のレーダーと、その1回であなたのレーダーがどう変わったか
pub fn radar_of_play(app: &App, id: i64) -> Option<Value> {
    let sha = app.brain().sha_of_play(id)?;
    shape::ensure(app, &sha);
    let brain = app.brain();
    brain.radar_play(id)
}

/// 選んでいる曲のレーダー。試すときに選んでいる曲が分からなければ、次のおすすめの曲で出す
fn radar(app: &App, trying: bool) -> Option<String> {
    let sha = app.helper().song();
    let sha = match sha {
        None if trying => app.brain().upcoming(1, now_unix()).first()?["sha"].as_str()?.to_string(),
        other => other?,
    };
    shape::ensure(app, &sha);
    let made = app.brain().radar_song(&sha)?;
    Some(made.to_string())
}

/// 直前の1曲の結果。from より後の記録がまだなければ None
fn result(app: &App, from: i64) -> Option<Value> {
    let play = app.view.lock().unwrap().report.as_ref()?.latest.clone().filter(|p| p.played_at >= from)?;
    let got = detail::get(app, play.id);
    let a = &got["analysis"];
    let late = |t: &Value| Some((t["second_ms"].as_f64()? - t["first_ms"].as_f64()?).round());
    let title = [play.title.as_str(), play.subtitle.as_str()].join(" ");
    let radar = radar_of_play(app, play.id);
    let brain = app.brain();
    let sha = brain.sha_of_play(play.id);
    Some(json!({
        "scene": "result", "sha": sha,
        "title": title.trim(),
        "lamp": play.lamp, "lamp_up": play.lamp_up, "cut": play.unplayed > 0, "bp": play.bp_played, "ex": play.ex, "rank": play.rank,
        "best": play.best, "fast": play.fast, "slow": play.slow,
        "done": brain.done(play.id),
        "spots": a["spots"].as_array().map(|s| s.iter().take(3).cloned().collect::<Vec<_>>()),
        "trouble": trouble(a),
        "late_ms": late(&a["tension"]).filter(|d| *d > TENSION_MS),
        "error": if got["retry"] == json!(true) { json!("分析しています…") } else { got["error"].clone() },
        "next": brain.upcoming(1, now_unix()),
        "menu_done": brain.finished_menu(play.id),
        "radar": radar,
    }))
}

fn select(app: &App) -> Option<Value> {
    let settings = app.settings.lock().unwrap().clone();
    app.brain().overlay_select(&settings, now_unix())
}

fn content(app: &App, scene: Scene, from: i64, compact: bool) -> Option<Value> {
    let mut out = match scene {
        Scene::Result => result(app, from)?,
        Scene::Select => select(app)?,
        _ => return None,
    };
    let today = app.view.lock().unwrap().report.as_ref()?.today.clone();
    let settings = app.settings.lock().unwrap().clone();
    out["today"] = json!({ "notes": today.notes, "goal": today.goal, "pace": app.brain().pace_view(&settings, now_unix()), "until": model::day_ends(now_unix(), settings.day_start_hour) });
    out["compact"] = json!(compact);
    Some(out)
}

/// スキンに組み込んだ部品に出す文を書き直す。おすすめは、リザルトの間に次の分まで用意しておく
fn feed(app: &App, board: &mut Board, scene: Option<Scene>, from: i64) {
    if board.has_result() && scene == Some(Scene::Result) {
        if let Some(d) = content(app, Scene::Result, from, false) {
            board.tell_result(board::result(&d));
        }
    }
    if board.has_select() {
        if let Some(d) = content(app, Scene::Select, from, true) {
            board.tell_select(board::select(&d));
        }
    }
}

/// レーダーの窓に出すもの。選曲画面のときだけ
fn radar_panel(app: &App, scene: Scene, over: Rect, settings: &Settings, trying: bool) -> Option<Panel> {
    if scene != Scene::Select || settings.overlay_radar == "off" {
        return None;
    }
    Some(Panel { json: radar(app, trying)?, over, place: settings.overlay_radar.clone(), size: settings.overlay_size.clone(), kind: Kind::Radar })
}

/// 「試しに出す」。直前の結果か、次の曲を、いまの画面に出す
pub fn try_out(app: &App, scene: &str) -> Result<(), String> {
    let scene = match scene {
        "result" => Scene::Result,
        "select" => Scene::Select,
        _ => return Err("入力した値が正しくありません".to_string()),
    };
    if content(app, scene, 0, false).is_none() {
        return Err("まだ出せる内容がありません。1曲遊ぶか、準備が終わるのを待ってください".to_string());
    }
    *app.overlay_try.lock().unwrap() = Some((scene, Instant::now()));
    Ok(())
}

pub fn run(app: Arc<App>) {
    // やり直しのときに、前の表示を残さない
    for slot in Slot::ALL {
        app.call_window(Call::Overlay(slot, None));
    }
    let mut scene = None;
    // ツールを後から起動したときは、少し前の結果までを「いまの結果」とみなす
    let mut play_from = now_unix() - 600;
    let mut result_at = Instant::now();
    // 重ねる窓ごとの、いま出しているもの (おすすめや結果、レーダーの順)
    let mut shown: [Option<Panel>; 2] = [None, None];
    let mut over_was: Option<Rect> = None;
    let mut drawn = Instant::now();
    let mut board = Board::default();
    let mut fed = None::<Instant>;
    while !app.quit.load(Ordering::SeqCst) {
        std::thread::sleep(LOOK_EVERY);
        let game = win::game();
        // スキンに出す分は、別の窓が前にあっても続ける
        let now = game.as_ref().map(|g| g.scene).or_else(win::scene);
        if now != scene {
            match now {
                // 選曲に戻ると、BMZ がもう一度知らせてくる
                Some(Scene::Play | Scene::Decide) => {
                    play_from = now_unix();
                    app.helper().selected = None;
                    // 前の曲の結果を、次のリザルトに出さない
                    if board.has_result() {
                        board.tell_result("\n".into());
                    }
                }
                Some(Scene::Result) => result_at = Instant::now(),
                _ => {}
            }
            scene = now;
            fed = None;
        }
        let trying = app.overlay_try.lock().unwrap().filter(|t| t.1.elapsed() < TRY_FOR).map(|t| t.0);
        let playing = now.is_some_and(Scene::is_play);
        let wanted = match (&game, trying) {
            _ if playing => None,
            (_, Some(scene)) => win::front_screen().map(|over| (scene, over, 0)),
            (Some(g), None) => Some((g.scene, g.over, play_from)),
            (None, None) => None,
        };
        app.hurry.store(scene == Some(Scene::Result) && result_at.elapsed() < HURRY_FOR, Ordering::SeqCst);
        // BMZ が開いていないときは、間をあける
        let wait = if scene.is_some() { REDRAW_EVERY } else { REDRAW_EVERY * 10 };
        if !playing && fed.is_none_or(|at| at.elapsed() >= wait) {
            fed = Some(Instant::now());
            if let Some(data) = app.profile_dir.lock().unwrap().as_deref().and_then(Path::parent).and_then(Path::parent) {
                board.look(data);
            }
            feed(&app, &mut board, scene, play_from);
        }
        let settings = app.settings.lock().unwrap().clone();
        let over = wanted.map(|w| w.1);
        // 出している間は、中身の作り直しを控えめにする
        if over.is_some() && over == over_was && drawn.elapsed() < REDRAW_EVERY {
            continue;
        }
        over_was = over;
        let next = match wanted {
            None => [None, None],
            Some((scene, over, from)) => {
                drawn = Instant::now();
                let place = if scene == Scene::Result { &settings.overlay_result } else { &settings.overlay_select };
                // 試すときは、OFF にしてあっても出す
                let place = if place == "off" && trying.is_some() { "free" } else { place.as_str() };
                let kind = if scene == Scene::Select && place == "free" { Kind::Small } else { Kind::Full };
                let made = (place != "off").then(|| content(&app, scene, from, kind == Kind::Small)).flatten();
                let main = made.map(|d| Panel { json: d.to_string(), over, place: place.to_string(), size: settings.overlay_size.clone(), kind });
                let radar = radar_panel(&app, scene, over, &settings, trying.is_some());
                // 作っている間に次の曲が始まっていたら、出さない
                if win::game().is_some_and(|g| g.scene.is_play()) { [None, None] } else { [main, radar] }
            }
        };
        for ((slot, next), shown) in Slot::ALL.into_iter().zip(next).zip(&mut shown) {
            if next != *shown {
                app.call_window(Call::Overlay(slot, next.clone().map(Box::new)));
                *shown = next;
            }
        }
    }
    board.leave();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_stays_inside_the_game_screen() {
        let over = Rect { x: 100, y: -1440, w: 2560, h: 1440 };
        let make = |place: &str, size: &str, kind| Panel { json: String::new(), over, place: place.into(), size: size.into(), kind };
        let panel = |place: &str| make(place, "m", Kind::Full);
        for place in crate::settings::PLACES {
            for (size, kind) in ["s", "m", "l"].into_iter().flat_map(|s| [(s, Kind::Full), (s, Kind::Small), (s, Kind::Radar)]) {
                let p = make(place, size, kind);
                let (w, h) = (p.width(), p.max_height());
                let (x, y) = p.place(w, h);
                assert!(x >= over.x && y >= over.y && x + w <= over.x + over.w && y + h <= over.y + over.h, "{place} {size} {kind:?}");
            }
        }
        assert_eq!(panel("left_top").place(533, 700), (128, -1412));
        assert!((panel("left_top").scale() - 1440.0 / 1080.0).abs() < 1e-9);
    }

    /// m-select スキンの部品 (左, 上, 右, 下) に、いちばん大きくしても重ならない
    #[test]
    fn the_free_place_hides_nothing_of_the_skin() {
        const SELECT: [(&str, [i32; 4]); 8] = [
            ("今日の打鍵数", [0, 900, 112, 1022]), ("跳ねたキャラ", [32, 758, 288, 1030]), ("リプレイのボタン", [14, 500, 370, 612]), ("曲の画像", [14, 234, 342, 482]),
            ("IRの順位と相手", [324, 614, 661, 1005]), ("譜面傾向", [663, 615, 1080, 839]), ("スコア", [663, 840, 1080, 1001]), ("曲の一覧", [1170, 0, 1920, 1080]),
        ];
        const RESULT: [(&str, [i32; 4]); 4] = [("下の帯とIRの順位表", [0, 700, 1920, 1080]), ("曲名", [600, 0, 1320, 75]), ("FPS", [1850, 14, 1900, 34]), ("操作の説明", [20, 20, 420, 230])];
        for over in [Rect { x: 0, y: 0, w: 1920, h: 1080 }, Rect { x: 0, y: -1440, w: 2560, h: 1440 }] {
            for size in ["s", "m", "l"] {
                // レーダーは「譜面傾向」の枠だけに重ねる
                let radar: Vec<_> = SELECT.into_iter().filter(|p| p.0 != "譜面傾向").collect();
                for (kind, parts) in [(Kind::Small, &SELECT[..]), (Kind::Full, &RESULT[..]), (Kind::Radar, &radar[..])] {
                    let p = Panel { json: String::new(), over, place: "free".into(), size: size.into(), kind };
                    let (w, h) = (p.width(), p.max_height());
                    let (x, y) = p.place(w, h);
                    let to = |v: i32| v * over.h / 1080;
                    for (name, [l, t, r, b]) in parts {
                        let apart = x + w <= over.x + to(*l) || x >= over.x + to(*r) || y + h <= over.y + to(*t) || y >= over.y + to(*b);
                        assert!(apart, "{name} {size}: {x},{y} {w}x{h}");
                    }
                }
            }
        }
    }

    #[test]
    fn only_clear_trouble_in_the_song_is_named() {
        let a = json!({ "notes": 1000, "misses": 50,
            "kinds": [{ "name": "皿", "notes": 100, "misses": 20 }, { "name": "階段", "notes": 500, "misses": 25 }, { "name": "縦連", "notes": 9, "misses": 9 }],
            "keys": [{ "name": "皿", "notes": 100, "bad": 10, "poor": 10 }, { "name": "5鍵", "notes": 100, "bad": 5, "poor": 5 }] });
        let names: Vec<_> = trouble(&a).iter().map(|t| (t["name"].as_str().unwrap().to_string(), t["times"].as_f64().unwrap())).collect();
        assert_eq!(names, [("皿".to_string(), 4.0), ("5鍵".to_string(), 2.0)]);
        assert!(trouble(&Value::Null).is_empty());
    }
}
