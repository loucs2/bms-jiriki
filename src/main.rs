//! BMS地力ノート: BMZ Player の記録を読むだけで集計し、専用のウィンドウに表示する。
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod analysis;
mod bmz;
mod board;
mod coach;
mod day;
mod detail;
mod embed;
mod anyskin;
mod follow;
mod growth;
mod helper;
mod model;
mod overlay;
mod pick;
mod radar;
mod replay;
mod scout;
mod server;
mod settings;
mod skill;
mod skin;
mod win;
mod window;

use settings::{Settings, Tally};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 記録の変化を調べる間隔
const CHECK_EVERY: Duration = Duration::from_secs(2);
/// 変化がなくても読み直す間隔 (日付の切り替わりと、見落としへの保険)
const REFRESH_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default)]
pub struct View {
    pub report: Option<model::Report>,
    pub error: Option<String>,
    pub library_error: Option<String>,
    pub profile: String,
    pub checked_at: i64,
}

pub struct App {
    pub settings: Mutex<Settings>,
    pub settings_path: PathBuf,
    pub view: Mutex<View>,
    pub lan: Mutex<server::LanState>,
    /// リプレイのあるフォルダの親
    pub profile_dir: Mutex<Option<PathBuf>>,
    pub details: detail::Store,
    /// 実力の見積もりと、おすすめの曲
    pub brain: Mutex<scout::Brain>,
    /// BMZ で選んでいる曲
    pub helper: Mutex<helper::State>,
    /// Claude のコメント
    pub coach: Mutex<coach::Coach>,
    /// 設定が変わったので、すぐ読み直す
    pub wake: AtomicBool,
    pub quit: AtomicBool,
    /// リザルトに入った直後。記録を見に行く間隔を短くする
    pub hurry: AtomicBool,
    /// 重ねて出す表示の「試しに出す」を押した時刻
    pub overlay_try: Mutex<Option<(win::Scene, Instant)>>,
    /// 専用ウィンドウへの合図の送り先。ブラウザで表示しているときは空
    pub window: Mutex<Option<tao::event_loop::EventLoopProxy<window::Call>>>,
}

impl App {
    fn new(settings: Settings, settings_path: PathBuf) -> Self {
        Self {
            settings: Mutex::new(settings),
            settings_path,
            view: Mutex::default(),
            lan: Mutex::default(),
            profile_dir: Mutex::default(),
            details: detail::Store::default(),
            brain: Mutex::default(),
            helper: Mutex::default(),
            coach: Mutex::default(),
            wake: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            hurry: AtomicBool::new(false),
            overlay_try: Mutex::default(),
            window: Mutex::default(),
        }
    }

    pub fn brain(&self) -> std::sync::MutexGuard<'_, scout::Brain> {
        self.brain.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn coach(&self) -> std::sync::MutexGuard<'_, coach::Coach> {
        self.coach.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn helper(&self) -> std::sync::MutexGuard<'_, helper::State> {
        self.helper.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// ウィンドウに合図を送る。ウィンドウがあれば true
    pub fn call_window(&self, call: window::Call) -> bool {
        self.window.lock().unwrap().as_ref().is_some_and(|w| w.send_event(call).is_ok())
    }
}

pub fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

struct Monitor {
    app: Arc<App>,
    dir: PathBuf,
    paths: Option<bmz::BmzPaths>,
    score_mark: Vec<u8>,
    library_mark: Vec<u8>,
    library: Option<model::Library>,
    tally: Tally,
    last_full: Option<Instant>,
}

impl Monitor {
    fn new(app: Arc<App>, dir: PathBuf) -> Self {
        let tally = settings::load_json(&dir.join("tally.json")).unwrap_or_default();
        Self {
            app,
            dir,
            paths: None,
            score_mark: vec![],
            library_mark: vec![],
            library: None,
            tally,
            last_full: None,
        }
    }

    /// 譜面データ (約60MB) の複製。起動時と、曲が終わった直後にだけ行う
    fn refresh_library(&mut self, paths: &bmz::BmzPaths) {
        let mark = bmz::signature(&paths.library_db);
        if self.library.is_some() && mark == self.library_mark {
            return;
        }
        self.library = None; // 複製を置き換えるので、先に閉じる
        let copy = self.dir.join("library-copy.db");
        let result = bmz::snapshot(&paths.library_db, &copy).and_then(|_| model::Library::open(&copy));
        // 読み終えるまで時間がかかることがある。画面を待たせないよう、先に全部読んでから渡す
        let result = result.map(|library| (library.catalog(), library.own_table(), library));
        let mut view = self.app.view.lock().unwrap();
        match result {
            Ok((catalog, own_table, library)) => {
                self.app.brain().set_library(catalog, own_table);
                self.library = Some(library);
                self.library_mark = mark;
                view.library_error = None;
            }
            Err(e) => {
                self.app.brain().set_library(Err(e.clone()), None);
                view.library_error = Some(format!("曲名を表示できません。{e}"));
            }
        }
    }

    fn step(&mut self) {
        let settings = self.app.settings.lock().unwrap().clone();
        let forced = self.app.wake.swap(false, Ordering::SeqCst);
        let due = forced || self.last_full.is_none_or(|t| t.elapsed() >= REFRESH_EVERY);
        if due || self.paths.is_none() {
            match bmz::locate(&settings.bmz_data_dir, &settings.profile) {
                Ok(paths) => {
                    if self.paths.as_ref() != Some(&paths) {
                        self.score_mark.clear();
                        self.library = None;
                        *self.app.profile_dir.lock().unwrap() = paths.score_db.parent().map(PathBuf::from);
                        self.app.details.clear();
                        self.paths = Some(paths);
                    }
                }
                Err(e) => {
                    self.paths = None;
                    self.app.view.lock().unwrap().error = Some(e);
                    return;
                }
            }
        }
        let Some(paths) = self.paths.clone() else { return };
        self.app.helper().enabled = bmz::helper_enabled(&paths);
        let mark = bmz::signature(&paths.score_db);
        let changed = mark != self.score_mark;
        if changed || due {
            // 曲が終わった直後 (または起動時) だけ、譜面データの更新も確かめる
            if changed {
                self.refresh_library(&paths);
            }
            let result = self.read_scores(&paths, &settings);
            if let Ok(report) = &result {
                let source = paths.score_db.to_string_lossy();
                win::promptly(|| self.app.brain().set_history(report.history.clone(), &source));
                self.app.coach().set_source(&source);
            }
            let mut view = self.app.view.lock().unwrap();
            view.profile = paths.profile.clone();
            match result {
                Ok(report) => {
                    view.report = Some(report);
                    view.error = None;
                    self.score_mark = mark;
                    self.last_full = Some(Instant::now());
                }
                // 前の結果は残したまま、理由を表示する。目印を更新しないので次の回に再挑戦する
                Err(e) => view.error = Some(e),
            }
            let latest = view.report.as_ref().and_then(|r| r.latest.as_ref()).map(|p| p.id);
            drop(view);
            // 曲が終わった直後に分析しておき、画面を見たときに待たせない
            if let Some(id) = latest.filter(|_| changed) {
                detail::get(&self.app, id);
            }
        }
        self.app.view.lock().unwrap().checked_at = now_unix();
    }

    fn read_scores(&mut self, paths: &bmz::BmzPaths, settings: &Settings) -> Result<model::Report, String> {
        let copy = self.dir.join("score-copy.db");
        bmz::snapshot(&paths.score_db, &copy)?;
        let before = self.tally.clone();
        let source = paths.score_db.to_string_lossy().into_owned();
        let report = model::build(
            &model::Input {
                score_copy: &copy,
                library: self.library.as_ref(),
                source: &source,
                now: now_unix(),
                goal: settings.goal,
                day_start_hour: settings.day_start_hour,
            },
            &mut self.tally,
        )?;
        if before != self.tally {
            settings::save_json(&self.dir.join("tally.json"), &self.tally)?;
        }
        Ok(report)
    }
}

fn run_monitor(app: Arc<App>, dir: PathBuf) {
    win::lower_priority();
    let mut monitor = Monitor::new(app.clone(), dir);
    loop {
        win::step_aside(win::bmz_playing());
        // 想定外の失敗でもツール全体は止めず、画面に知らせて続ける
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| monitor.step()));
        if result.is_err() {
            app.view.lock().unwrap_or_else(|e| e.into_inner()).error =
                Some("集計中に想定外の問題が起きました。BMZの記録には影響ありません。".to_string());
        }
        for i in 0..CHECK_EVERY.as_millis() / 100 {
            if app.wake.load(Ordering::SeqCst) || i >= 2 && app.hurry.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// 裏の仕事を始める。想定外の失敗で止まっても、少し待ってやり直す
fn keep_working(app: &Arc<App>, work: impl Fn(Arc<App>) + Send + 'static) {
    let app = app.clone();
    std::thread::spawn(move || {
        while !app.quit.load(Ordering::SeqCst) {
            let again = app.clone();
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(again))).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// 想定外の失敗の場所を errors.txt に残す。次に直すときの手がかりで、曲名や記録は書かない
fn note_failures(dir: PathBuf) {
    let path = dir.join("errors.txt");
    std::panic::set_hook(Box::new(move |info| {
        let small = std::fs::metadata(&path).map_or(true, |m| m.len() < 100_000);
        let file = std::fs::OpenOptions::new().create(true).append(small).truncate(!small).write(true).open(&path);
        if let (Ok(mut file), Some(at)) = (file, info.location()) {
            let _ = writeln!(file, "{} v{} {}:{}", now_unix(), env!("CARGO_PKG_VERSION"), at.file(), at.line());
        }
    }));
}

/// すでに動いているこのツールへの、短い問い合わせ
fn ask(port: u16, line: &str) -> std::io::Result<String> {
    let mut stream = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    write!(
        stream,
        "{line} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Jiriki: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )?;
    let mut text = String::new();
    stream.take(4096).read_to_string(&mut text)?;
    Ok(text)
}

/// その番号で、すでにこのツールが動いているか
fn already_running(port: u16) -> bool {
    ask(port, "GET /api/ping").is_ok_and(|t| t.trim_end().ends_with(server::PING))
}

/// すでに動いている方の画面を前に出す
fn show_running(port: u16) -> Result<(), String> {
    win::allow_other_to_front();
    let answer = ask(port, "POST /api/show").unwrap_or_default();
    if answer.contains("\"window\":true") {
        return Ok(());
    }
    win::open_browser(&format!("http://127.0.0.1:{port}/"));
    if answer.contains(" 404 ") {
        return Err("前の版の「BMS地力ノート」がまだ動いています。\n\
                    開いた画面の「設定」にある「ツールを終了」を押してから、もう一度起動してください。"
            .to_string());
    }
    Ok(())
}

/// 起動時の指定。ふだんは不要で、動作確認のときだけ使う
struct Args {
    data_dir: Option<String>,
    port: Option<u16>,
    window: bool,
    /// BMZ が開いたのに合わせて、見張り役から開かれた
    beside: bool,
    /// スマホ用の入口を、この PC の中だけで試すときの番地
    lan_ip: Option<std::net::Ipv4Addr>,
}

fn parse_args() -> Args {
    let mut out = Args { data_dir: None, port: None, window: true, beside: false, lan_ip: None };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--bmz-data" => out.data_dir = args.next(),
            "--port" => out.port = args.next().and_then(|p| p.parse().ok()),
            follow::BESIDE => out.beside = true,
            "--no-window" => out.window = false,
            "--test-lan-ip" => out.lan_ip = args.next().and_then(|p| p.parse().ok()).filter(|ip: &std::net::Ipv4Addr| ip.is_loopback()),
            _ => {}
        }
    }
    out
}

fn start() -> Result<(), String> {
    let args = parse_args();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("exeの場所が分かりません")?.join("bms-jiriki-data");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("{} を作れません。書き込めるフォルダにexeを置いてください。\n{e}", dir.display()))?;
    note_failures(dir.clone());
    let settings_path = dir.join("settings.json");
    let mut settings = settings::load_json::<Settings>(&settings_path)
        .map_err(|e| format!("設定ファイルが壊れています。直すか、削除すると初期設定に戻ります。\n{e}"))?
        .normalized();
    if let Some(d) = args.data_dir {
        settings.bmz_data_dir = d;
    }
    let first_port = args.port.unwrap_or(settings.port);

    let app = Arc::new(App::new(settings, settings_path));
    let mut last_error = String::new();
    let mut port = None;
    for p in first_port..=first_port.saturating_add(9) {
        // 2回起動しても二重に動かさず、いまある画面を前に出す
        if already_running(p) {
            return if args.window && !args.beside { show_running(p) } else { Ok(()) };
        }
        match server::start_local(&app, p) {
            Ok(()) => {
                port = Some(p);
                break;
            }
            Err(e) => last_error = e,
        }
    }
    let port = port.ok_or(format!("画面を表示する準備ができませんでした。\n{last_error}"))?;

    // 見張り役から開かれたときは、見張り役はもういる
    if args.window && !args.beside {
        follow::keep();
    }
    let scout_dir = dir.clone();
    keep_working(&app, move |app| scout::run(app, scout_dir.clone()));
    let monitor_dir = dir.clone();
    keep_working(&app, move |app| run_monitor(app, monitor_dir.clone()));
    let coach_dir = dir.clone();
    keep_working(&app, move |app| coach::run(app, &coach_dir));
    keep_working(&app, move |app| server::run_lan(app, port, args.lan_ip));
    // 窓がなくても、スキンに出す文は書く
    keep_working(&app, overlay::run);
    if args.window {
        keep_working(&app, helper::run);
        // ふだんはここから戻らず、ウィンドウを閉じるとツールも終わる
        let reason = window::run(app.clone(), port, &dir, args.beside);
        win::open_browser(&format!("http://127.0.0.1:{port}/"));
        win::message(&format!(
            "専用ウィンドウを開けなかったので、代わりにブラウザで表示します。\n\
             終わるときは、画面の「設定」にある「ツールを終了」を押してください。\n\n{reason}"
        ));
    }
    while !app.quit.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(200));
    }
    // 終了ボタンへの返事が届くのを待つ
    std::thread::sleep(Duration::from_millis(300));
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == follow::WATCH) {
        return follow::watch(&args[1..]);
    }
    if let Err(e) = start() {
        win::message(&e);
        std::process::exit(1);
    }
}
