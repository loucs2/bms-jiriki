//! 専用ウィンドウとブラウザに画面を渡す部分。
//!
//! 初期設定ではこの PC の中 (127.0.0.1) からしか見えない。スマホ表示を ON にした
//! ときだけ、家の中のネットワーク向けの入口を追加で開く。設定の変更と終了は PC からだけ。

use crate::{now_unix, settings, settings::Settings, window::Call, App};
use serde_json::{json, Value};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("ui.html");
pub const PING: &str = "bms-jiriki";

/// 家の中のネットワークで使われる番地か
pub fn is_home_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| is_home_address(v4.into())),
    }
}

/// この PC の、家の中での番地。connect は宛先を決めるだけで、通信はしない
fn lan_ip() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if ip.is_private() => Some(ip),
        _ => None,
    }
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("固定のヘッダー")
}

fn reply(request: Request, status: u16, kind: &str, body: String) {
    let response = Response::from_string(body)
        .with_status_code(status)
        .with_header(header("Content-Type", kind))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("X-Content-Type-Options", "nosniff"))
        .with_header(header("Referrer-Policy", "no-referrer"))
        .with_header(header(
            "Content-Security-Policy",
            "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; img-src data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ));
    let _ = request.respond(response);
}

fn reply_json(request: Request, status: u16, body: Value) {
    reply(request, status, "application/json; charset=utf-8", body.to_string());
}

fn header_value<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

/// 入口ごとに「この名前で開かれたときだけ答える」。外部サイト経由の覗き見を防ぐ
fn host_allowed(host: Option<&str>, bound: SocketAddr) -> bool {
    let Some(host) = host else { return false };
    host == bound.to_string() || (bound.ip().is_loopback() && host == format!("localhost:{}", bound.port()))
}

fn handle(app: &Arc<App>, mut request: Request, bound: SocketAddr, for_pc: bool) {
    let peer = request.remote_addr().map(|a| a.ip());
    if !peer.is_some_and(is_home_address) || !host_allowed(header_value(&request, "Host"), bound) {
        return reply_json(request, 403, json!({ "error": "このアドレスからは見られません" }));
    }
    let local = for_pc && peer.is_some_and(|ip| ip.is_loopback());
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    match (request.method().clone(), path) {
        (Method::Get, "/") => reply(request, 200, "text/html; charset=utf-8", crate::overlay::with_radar(PAGE)),
        (Method::Get, "/api/ping") => reply(request, 200, "text/plain", PING.to_string()),
        (Method::Get, "/api/state") => {
            let body = state(app, local);
            let known = query.strip_prefix("rev=").unwrap_or("");
            if body["rev"].as_str() == Some(known) {
                return reply_json(request, 200, json!({ "rev": known, "same": true }));
            }
            reply_json(request, 200, body)
        }
        // BMZ に重ねて出す表示
        (Method::Get, "/overlay") if local => reply(request, 200, "text/html; charset=utf-8", crate::overlay::page()),
        (Method::Get, "/api/growth") => {
            let settings = app.settings.lock().unwrap().clone();
            let growth = app.brain().growth(&settings);
            match growth {
                Some(g) => reply_json(request, 200, g),
                None => reply_json(request, 503, json!({ "error": "準備中です" })),
            }
        }
        (Method::Get, "/api/radar") => {
            let settings = app.settings.lock().unwrap().clone();
            let radar = app.brain().radar_view(&settings, now_unix());
            match radar {
                Some(r) => reply_json(request, 200, r),
                None => reply_json(request, 503, json!({ "error": "準備中です" })),
            }
        }
        // BMZ が難易度表として読みに来る。まだ出せないときはエラーを返すと、BMZ は前の表を残す
        (Method::Get, crate::model::OWN_TABLE) if local => {
            let settings = app.settings.lock().unwrap().clone();
            reply_json(request, 200, crate::scout::table_header(&settings))
        }
        (Method::Get, "/bmz/songs.json") if local => {
            let table = app.brain().table();
            match table {
                Some(songs) => {
                    app.brain().table_sent(&songs);
                    reply_json(request, 200, songs)
                }
                None => reply_json(request, 503, json!({ "error": "準備中です" })),
            }
        }
        (Method::Get, "/api/day") => match day_summary(app, query.strip_prefix("d=")) {
            Some(day) => reply_json(request, 200, day),
            None => reply_json(request, 503, json!({ "error": "記録を読み込んでいます" })),
        },
        // Claude に送る文章。送る前に中身を確かめたり、自分で貼り付けたりするため
        (Method::Get, "/api/skins") if local => {
            reply_json(request, 200, json!(data_dir(app).map(|d| crate::anyskin::list(&d)).unwrap_or_default()))
        }
        (Method::Get, "/api/brief") if local => {
            match query.strip_prefix("d=").and_then(|d| crate::coach::brief_for(app, d)) {
                Some((_, text)) => reply_json(request, 200, json!({ "brief": text, "paste": crate::coach::to_paste(&text) })),
                None => reply_json(request, 503, json!({ "error": "記録を読み込んでいます" })),
            }
        }
        (Method::Get, "/api/analysis") => match query.strip_prefix("id=").and_then(|id| id.parse().ok()) {
            Some(id) => {
                let mut body = crate::detail::get(app, id);
                body["radar"] = json!(crate::overlay::radar_of_play(app, id));
                reply_json(request, 200, body)
            }
            None => reply_json(request, 400, json!({ "error": "曲の番号が正しくありません" })),
        },
        (Method::Post, "/api/settings" | "/api/quit" | "/api/show" | "/api/pick" | "/api/claude" | "/api/overlay" | "/api/follow" | "/api/skin") => {
            // 別のサイトからの操作を防ぐため、この画面だけが付ける目印を求める
            if !local || header_value(&request, "X-Jiriki") != Some("1") {
                return reply_json(request, 403, json!({ "error": "設定の変更はこのPCの画面からだけできます" }));
            }
            if path == "/api/show" {
                return reply_json(request, 200, json!({ "window": app.call_window(Call::Show) }));
            }
            if path == "/api/quit" {
                reply_json(request, 200, json!({ "ok": true }));
                // 返事が画面に届いてから閉じる
                std::thread::sleep(Duration::from_millis(300));
                app.quit.store(true, Ordering::SeqCst);
                app.call_window(Call::Quit);
                return;
            }
            let mut body = String::new();
            let _ = request.as_reader().take(16 * 1024).read_to_string(&mut body);
            if path == "/api/pick" {
                return match change_picks(app, &body) {
                    Ok(()) => reply_json(request, 200, json!({ "ok": true })),
                    Err(e) => reply_json(request, 400, json!({ "error": e })),
                };
            }
            if path == "/api/overlay" {
                let scene = serde_json::from_str::<Value>(&body).ok().and_then(|b| b["try"].as_str().map(String::from));
                return match crate::overlay::try_out(app, scene.as_deref().unwrap_or("")) {
                    Ok(()) => reply_json(request, 200, json!({ "ok": true })),
                    Err(e) => reply_json(request, 400, json!({ "error": e })),
                };
            }
            if path == "/api/skin" {
                let dir = data_dir(app).ok_or("BMZの記録を読み込んでから、もう一度押してください。".to_string());
                let name = serde_json::from_str::<Value>(&body).ok().and_then(|b| b["name"].as_str().map(String::from)).unwrap_or_default();
                return match dir.and_then(|d| crate::anyskin::install(&d, &name)) {
                    Ok(()) => reply_json(request, 200, json!({ "ok": true })),
                    Err(e) => reply_json(request, 400, json!({ "error": e })),
                };
            }
            if path == "/api/follow" {
                let on = serde_json::from_str::<Value>(&body).ok().and_then(|b| b["on"].as_bool());
                let done = on.ok_or("入力した値が正しくありません".to_string()).and_then(crate::follow::set);
                return match done {
                    Ok(()) => reply_json(request, 200, json!({ "ok": true })),
                    Err(e) => reply_json(request, 400, json!({ "error": e })),
                };
            }
            if path == "/api/claude" {
                return match claude(app, &body) {
                    Ok(()) => reply_json(request, 200, json!({ "ok": true })),
                    Err(e) => reply_json(request, 400, json!({ "error": e })),
                };
            }
            match apply_settings(app, &body) {
                Ok(()) => reply_json(request, 200, json!({ "ok": true })),
                Err(e) => reply_json(request, 400, json!({ "error": e })),
            }
        }
        _ => reply_json(request, 404, json!({ "error": "見つかりません" })),
    }
}

/// 「別の曲にする」と「10曲を選び直す」
fn change_picks(app: &App, body: &str) -> Result<(), String> {
    let wanted: Value = serde_json::from_str(body).map_err(|_| "入力を読み取れませんでした".to_string())?;
    let settings = app.settings.lock().unwrap().clone();
    match wanted["skip"].as_str() {
        Some(sha) => app.brain().skip(sha, &settings),
        None if wanted["shuffle"] == json!(true) => app.brain().shuffle(&settings, false),
        None if wanted["shuffle"] == json!("tomorrow") => app.brain().shuffle_tomorrow(&settings),
        None if wanted["shuffle"] == json!("menu") => app.brain().remake_menu(&settings),
        None if wanted["shuffle"] == json!("all") => app.brain().shuffle(&settings, true),
        None => return Err("入力した値が正しくありません".to_string()),
    }
    Ok(())
}

/// 1日のまとめに、もらってあるコメントを添える
fn day_summary(app: &App, wanted: Option<&str>) -> Option<Value> {
    let goal = app.settings.lock().unwrap().goal;
    let mut day = app.brain().day(wanted, goal)?;
    let comment = app.coach().comment(day["day"].as_str()?).cloned();
    day["comment"] = json!(comment);
    Some(day)
}

/// コメントを頼む ({"ask": 日}) か、鍵を保存する ({"key": 鍵}、空なら消す)
fn claude(app: &App, body: &str) -> Result<(), String> {
    let wanted: Value = serde_json::from_str(body).map_err(|_| "入力を読み取れませんでした".to_string())?;
    if let Some(key) = wanted["key"].as_str() {
        return crate::coach::save_key(app, key);
    }
    let day = wanted["ask"].as_str().ok_or("入力した値が正しくありません")?;
    let goal = app.settings.lock().unwrap().goal;
    let found = app.brain().day(Some(day), goal).ok_or("記録を読み込んでいます")?;
    if found["day"].as_str() != Some(day) || found["plays"] == json!(0) {
        return Err("この日は遊んだ記録がありません".to_string());
    }
    app.coach().ask(day)
}

fn apply_settings(app: &App, body: &str) -> Result<(), String> {
    let patch: Value = serde_json::from_str(body).map_err(|_| "入力を読み取れませんでした".to_string())?;
    let mut current = app.settings.lock().unwrap();
    let mut merged = serde_json::to_value(&*current).map_err(|e| e.to_string())?;
    for key in ["goal", "day_start_hour", "lan_enabled", "bmz_data_dir", "profile", "recommend_skip_days", "recommend_tabled_only", "claude_auto", "about_me", "overlay_result", "overlay_select", "overlay_radar", "overlay_size", "pace", "f5_note", "again_folder", "menu_minutes"] {
        if let Some(v) = patch.get(key) {
            merged[key] = v.clone();
        }
    }
    let next: Settings =
        serde_json::from_value(merged).map_err(|_| "入力した値が正しくありません".to_string())?;
    let next = next.normalized();
    settings::save_json(&app.settings_path, &next)?;
    let rules = |s: &Settings| (s.recommend_skip_days, s.recommend_tabled_only);
    let changed = rules(&current) != rules(&next);
    let extras = |s: &Settings| (s.again_folder, s.menu_minutes);
    let extras_changed = extras(&current) != extras(&next);
    let radar_changed = current.overlay_radar != next.overlay_radar;
    *current = next;
    drop(current);
    if radar_changed {
        crate::helper::wake();
    }
    if changed {
        app.brain().settings_changed();
    }
    if extras_changed {
        app.brain().settings_changed_extras();
    }
    app.wake.store(true, Ordering::SeqCst);
    Ok(())
}

/// BMZ のデータフォルダ
fn data_dir(app: &App) -> Option<std::path::PathBuf> {
    Some(app.profile_dir.lock().unwrap().as_ref()?.parent()?.parent()?.to_path_buf())
}

fn state(app: &App, local: bool) -> Value {
    let settings = app.settings.lock().unwrap().clone();
    let view = app.view.lock().unwrap().clone();
    let lan = app.lan.lock().unwrap().clone();
    let mut body = json!({
        "window": app.window.lock().unwrap().is_some(),
        "report": view.report,
        "error": view.error,
        "library_error": view.library_error,
        "profile": view.profile,
        "local": local,
        "lan_on": settings.lan_enabled,
        "next": app.brain().view(&settings),
        "pace": app.brain().pace_view(&settings, now_unix()),
        "radar": app.brain().radar_mark(),
        "comments": app.coach().view()["count"],
    });
    if local {
        body["settings"] = json!(settings);
        body["coach"] = app.coach().view();
        body["follow"] = crate::follow::view();
        body["helper"] = app.helper().view();

        // 設定をまだ1度も保存していない
        body["fresh"] = json!(!app.settings_path.exists());
        body["lan"] = json!({ "url": lan.url, "qr": lan.qr, "error": lan.error });
    }
    // 中身が同じなら同じ番号になる。画面はこの番号で「変化なし」を見分ける
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    body.to_string().hash(&mut h);
    body["rev"] = json!(format!("{:016x}", h.finish()));
    body["checked_at"] = json!(view.checked_at);
    body["now"] = json!(now_unix());
    body
}

/// 画面への入口。何かが起きて閉じてしまっても、close するまでは同じ番地で開き直す
struct Door {
    closing: AtomicBool,
    server: Mutex<Option<Arc<Server>>>,
}

impl Door {
    fn open(app: Arc<App>, bound: SocketAddr, for_pc: bool) -> Result<Arc<Self>, String> {
        let first = Arc::new(Server::http(bound).map_err(|e| e.to_string())?);
        let door = Arc::new(Self { closing: AtomicBool::new(false), server: Mutex::new(Some(first)) });
        let own = door.clone();
        std::thread::spawn(move || {
            while !own.closing.load(Ordering::SeqCst) {
                let server = own.server.lock().unwrap().clone();
                if let Some(server) = server {
                    for request in server.incoming_requests() {
                        let app = app.clone();
                        // 1つの返事で失敗したり時間がかかったりしても、ほかの返事を止めない
                        let _ = std::thread::Builder::new().spawn(move || handle(&app, request, bound, for_pc));
                    }
                }
                // ここに来るのは、入口が閉じたときだけ
                *own.server.lock().unwrap() = None;
                while !own.closing.load(Ordering::SeqCst) {
                    match Server::http(bound) {
                        Ok(server) => {
                            *own.server.lock().unwrap() = Some(Arc::new(server));
                            break;
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(200)),
                    }
                }
            }
            *own.server.lock().unwrap() = None;
        });
        Ok(door)
    }

    fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
        if let Some(server) = &*self.server.lock().unwrap() {
            server.unblock();
        }
    }
}

pub fn start_local(app: &Arc<App>, port: u16) -> Result<(), String> {
    let bound = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    Door::open(app.clone(), bound, true).map(|_| ())
}

#[derive(Debug, Clone, Default)]
pub struct LanState {
    pub url: Option<String>,
    pub qr: Option<String>,
    pub error: Option<String>,
}

fn qr_svg(url: &str) -> Option<String> {
    let code = qrcode::QrCode::new(url).ok()?;
    Some(code.render::<qrcode::render::svg::Color>().min_dimensions(180, 180).build())
}

/// 手放したら閉じる入口。仕事が途中で失敗しても、スマホ用の入口を開けたままにしない
struct Held(Arc<Door>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// 設定の ON/OFF と、家の中での番地の変化に合わせて、スマホ用の入口を開け閉めする
pub fn run_lan(app: Arc<App>, port: u16, test_ip: Option<Ipv4Addr>) {
    let mut open: Option<(Ipv4Addr, Held)> = None;
    loop {
        let wanted = app.settings.lock().unwrap().lan_enabled;
        let ip = if wanted { test_ip.or_else(lan_ip) } else { None };
        if open.as_ref().map(|o| o.0) != ip {
            open = None;
        }
        let mut next = LanState::default();
        match (wanted, ip) {
            (true, None) => next.error = Some("家の中のネットワーク (Wi-Fiなど) につながっていません。".to_string()),
            (true, Some(ip)) => {
                let bound = SocketAddr::from((ip, port));
                if open.is_none() {
                    match Door::open(app.clone(), bound, false) {
                        Ok(door) => open = Some((ip, Held(door))),
                        Err(e) => next.error = Some(format!("スマホ用の入口を開けませんでした: {e}")),
                    }
                }
                if open.is_some() {
                    let url = format!("http://{bound}/");
                    next.qr = qr_svg(&url);
                    next.url = Some(url);
                }
            }
            _ => {}
        }
        *app.lan.lock().unwrap() = next;
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(at: SocketAddr, path: &str) -> String {
        use std::io::Write;
        let Ok(mut s) = std::net::TcpStream::connect_timeout(&at, Duration::from_secs(1)) else { return "つながらない".into() };
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", at.port());
        let mut text = String::new();
        let _ = s.read_to_string(&mut text);
        text
    }

    #[test]
    fn a_failure_in_one_answer_or_a_closed_door_does_not_stop_the_tool() {
        let at = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let app = Arc::new(App::new(Settings::default(), Default::default()));
        let door = Door::open(app.clone(), at, true).unwrap();
        assert!(get(at, "/api/ping").ends_with(PING));
        // 返事を作る途中で必ず失敗する状態にする
        let broken = app.clone();
        let _ = std::thread::spawn(move || {
            let _held = broken.lan.lock().unwrap();
            panic!("test");
        })
        .join();
        for _ in 0..3 {
            assert!(!get(at, "/api/state").contains("200 OK"));
            assert!(get(at, "/api/ping").ends_with(PING));
        }
        // 入口が勝手に閉じても、開き直す
        for _ in 0..3 {
            door.server.lock().unwrap().as_ref().unwrap().unblock();
            std::thread::sleep(Duration::from_millis(100));
            assert!((0..50).any(|_| get(at, "/api/ping").ends_with(PING) || { std::thread::sleep(Duration::from_millis(100)); false }));
        }
        // 止めたら、開き直さない
        door.close();
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(get(at, "/api/ping"), "つながらない");
    }

    #[test]
    fn only_home_addresses_are_allowed() {
        for ok in ["127.0.0.1", "192.168.1.20", "10.0.0.5", "172.16.3.4", "::1", "::ffff:192.168.0.9"] {
            assert!(is_home_address(ok.parse().unwrap()), "{ok}");
        }
        for ng in ["8.8.8.8", "172.32.0.1", "100.64.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!is_home_address(ng.parse().unwrap()), "{ng}");
        }
    }

    #[test]
    fn requests_under_another_host_name_are_refused() {
        let pc: SocketAddr = "127.0.0.1:8765".parse().unwrap();
        assert!(host_allowed(Some("127.0.0.1:8765"), pc));
        assert!(host_allowed(Some("localhost:8765"), pc));
        assert!(!host_allowed(Some("evil.example:8765"), pc));
        assert!(!host_allowed(None, pc));
        let lan: SocketAddr = "192.168.1.2:8765".parse().unwrap();
        assert!(host_allowed(Some("192.168.1.2:8765"), lan));
        assert!(!host_allowed(Some("localhost:8765"), lan));
    }
}
