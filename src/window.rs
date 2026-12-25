//! ツールの専用ウィンドウ。中身はブラウザ版と同じ画面で、Windows 11 に入っている部品で表示する。

use crate::overlay::Panel;
use crate::win::{self, Rect};
use crate::{settings, App};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::platform::windows::{IconExtWindows, WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Icon, Window, WindowBuilder};
use wry::{NewWindowResponse, PageLoadEvent, WebContext, WebView, WebViewBuilder};

/// ほかの部分からウィンドウへの合図。合図がない間、ウィンドウ側は何もせずに待つ
#[derive(Debug, Clone)]
pub enum Call {
    Show,
    Quit,
    /// BMZ に重ねて出す中身。None なら消す
    Overlay(Slot, Option<Box<Panel>>),
    /// 重ねて出す画面の準備ができた
    OverlayReady(Slot),
    /// 重ねて出す中身の高さ (ドット)。何回目に出した中身かと組にする
    OverlayHeight(Slot, u32, i32),
    /// 画面の読み込みが終わった (失敗して、つながらないと出ているときも)
    Loaded(Page),
    /// つながらなかった画面を、読み込み直す
    Reload(Page),
}

/// 重ねて出す窓。おすすめや結果の窓と、レーダーの窓は、同時に別の場所に出る
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Slot {
    Notes,
    Radar,
}

impl Slot {
    pub const ALL: [Self; 2] = [Self::Notes, Self::Radar];
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Page {
    Main,
    Overlay(Slot),
}

/// 読み込みに失敗していたら、少し待って読み込み直す合図を出す
fn check_loaded(view: &WebView, page: Page, calls: &EventLoopProxy<Call>) {
    let calls = calls.clone();
    // このツールの画面にだけある名前で見分ける
    let mark = if page == Page::Main { "typeof drawGrowth" } else { "typeof draw" };
    let _ = view.evaluate_script_with_callback(&format!("{mark} === 'function'"), move |answer| {
        if answer != "true" {
            let calls = calls.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(2));
                let _ = calls.send_event(Call::Reload(page));
            });
        }
    });
}

fn tell_loaded(page: Page, calls: EventLoopProxy<Call>) -> impl Fn(PageLoadEvent, String) + 'static {
    move |event, _| {
        if matches!(event, PageLoadEvent::Finished) {
            let _ = calls.send_event(Call::Loaded(page));
        }
    }
}

/// 少しだけ後ろが透ける (0〜255)
const OVERLAY_ALPHA: u8 = 240;

/// BMZ の上に重ねて出す窓。マウスもキーも受け取らず、下のゲームにそのまま通す
struct Overlay {
    // 窓より先に中身を片付けるので、この順に並べる
    view: WebView,
    window: Window,
    ready: bool,
    panel: Option<Box<Panel>>,
    /// 消えた状態から出した回数。前に出した中身の高さが遅れて届いても、使わないため
    turn: u32,
}

impl Overlay {
    fn new(target: &EventLoopWindowTarget<Call>, context: &mut WebContext, home: &str, calls: EventLoopProxy<Call>, slot: Slot) -> Option<Self> {
        let window = WindowBuilder::new()
            .with_title("BMS地力ノートの表示")
            .with_decorations(false)
            .with_undecorated_shadow(false)
            .with_resizable(false)
            .with_always_on_top(true)
            .with_skip_taskbar(true)
            .with_focused(false)
            .with_focusable(false)
            .with_visible(false)
            .build(target)
            .ok()?;
        window.set_ignore_cursor_events(true).ok()?;
        let page = format!("{home}overlay");
        let allowed = page.clone();
        let loaded = tell_loaded(Page::Overlay(slot), calls.clone());
        let view = WebViewBuilder::new_with_web_context(context)
            .with_url(&page)
            .with_focused(false)
            .with_background_color((20, 22, 26, 255))
            .with_navigation_handler(move |url| url == allowed)
            .with_on_page_load_handler(loaded)
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_devtools(false)
            .with_ipc_handler(move |message| {
                let call = match message.body().as_str() {
                    "ready" => Some(Call::OverlayReady(slot)),
                    text => text.strip_prefix("h:").and_then(|t| t.split_once(':')).and_then(|(turn, h)| Some(Call::OverlayHeight(slot, turn.parse().ok()?, h.parse().ok()?))),
                };
                if let Some(call) = call {
                    let _ = calls.send_event(call);
                }
            })
            .build(&window)
            .ok()?;
        let _ = view.set_visible(false);
        Some(Self { view, window, ready: false, panel: None, turn: 0 })
    }

    fn float(&self, panel: &Panel, h: i32, alpha: u8) {
        let w = panel.width();
        // 長くなっても、決めた場所からはみ出させない
        let h = h.clamp(1, panel.max_height());
        let (x, y) = panel.place(w, h);
        win::float(self.window.hwnd(), Rect { x, y, w, h }, alpha);
    }

    fn set(&mut self, panel: Option<Box<Panel>>) {
        let was_hidden = self.panel.is_none();
        self.panel = panel;
        match &self.panel {
            None => {
                win::hide(self.window.hwnd());
                let _ = self.view.set_visible(false);
            }
            Some(panel) if self.ready => {
                if was_hidden {
                    self.turn += 1;
                    // 高さが決まるまでは、見えないまま置いておく
                    self.float(panel, 400, 0);
                    let _ = self.view.set_visible(true);
                }
                let _ = self.view.zoom(panel.scale() / self.window.scale_factor());
                let room = f64::from(panel.max_height()) / panel.scale();
                let _ = self.view.evaluate_script(&format!("draw({}, {}, {room:.0})", panel.json, self.turn));
            }
            Some(_) => {}
        }
    }

    fn call(&mut self, call: Call) {
        match call {
            Call::Overlay(_, panel) => self.set(panel),
            Call::OverlayReady(_) => {
                self.ready = true;
                if let Some(panel) = self.panel.take() {
                    self.set(Some(panel));
                }
            }
            Call::OverlayHeight(_, turn, h) => {
                if let Some(panel) = self.panel.as_ref().filter(|_| turn == self.turn) {
                    self.float(panel, h, OVERLAY_ALPHA);
                }
            }
            Call::Show | Call::Quit | Call::Loaded(_) | Call::Reload(_) => {}
        }
    }
}

/// 前回の大きさと位置
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Place {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
}

/// build.rs が exe に入れたアイコン
fn icon(size: u32) -> Option<Icon> {
    Icon::from_resource(1, Some(PhysicalSize::new(size, size))).ok()
}

/// 前回の位置に戻す。外した画面の上に出て見えなくなるときは、位置だけ戻さない
fn restore(window: &Window, place: &Place, quiet: bool) {
    if place.width < 300 || place.height < 300 {
        return;
    }
    window.set_inner_size(PhysicalSize::new(place.width, place.height));
    let visible = window.available_monitors().any(|m| {
        let (p, s) = (m.position(), m.size());
        place.x + 100 > p.x && place.x + 100 < p.x + s.width as i32 && place.y + 20 > p.y && place.y + 20 < p.y + s.height as i32
    });
    if visible {
        window.set_outer_position(PhysicalPosition::new(place.x, place.y));
    }
    // 最大化すると窓が前に出るので、静かに開くときは show_minimized に任せる
    if !quiet {
        window.set_maximized(place.maximized);
    }
}

fn remember(window: &Window, path: &Path, before: &Place) {
    if window.is_minimized() {
        return;
    }
    let mut place = Place { maximized: window.is_maximized(), ..before.clone() };
    if !place.maximized {
        let size = window.inner_size();
        (place.width, place.height) = (size.width, size.height);
        if let Ok(p) = window.outer_position() {
            (place.x, place.y) = (p.x, p.y);
        }
    }
    if place != *before {
        let _ = settings::save_json(path, &place);
    }
}

/// ウィンドウを開き、閉じられるまで動かす。開けなかったときだけ戻ってくる。
/// quiet なら、ゲームのじゃまをしないように最小化で開く
pub fn run(app: Arc<App>, port: u16, dir: &Path, quiet: bool) -> String {
    let event_loop = EventLoopBuilder::<Call>::with_user_event().build();
    let built = WindowBuilder::new()
        .with_title("BMS地力ノート")
        .with_inner_size(LogicalSize::new(920.0, 960.0))
        .with_min_inner_size(LogicalSize::new(360.0, 420.0))
        .with_window_icon(icon(32))
        .with_visible(false)
        .with_focused(!quiet)
        .build(&event_loop);
    let window = match built {
        Ok(w) => w,
        Err(e) => return e.to_string(),
    };
    let place_path = dir.join("window.json");
    let place: Place = settings::load_json(&place_path).unwrap_or_default();
    restore(&window, &place, quiet);

    let home = format!("http://127.0.0.1:{port}/");
    let mut context = WebContext::new(Some(dir.join("window-data")));
    let allowed = home.clone();
    let view = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(&home)
        // このツールの画面以外へは移動しない
        .with_navigation_handler(move |url| url.starts_with(&allowed))
        .with_on_page_load_handler(tell_loaded(Page::Main, event_loop.create_proxy()))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_devtools(false)
        .build(&window);
    let view = match view {
        Ok(v) => v,
        Err(e) => return e.to_string(),
    };
    if quiet {
        win::show_minimized(window.hwnd(), place.maximized);
    } else {
        window.set_visible(true);
    }
    let calls = event_loop.create_proxy();
    *app.window.lock().unwrap() = Some(event_loop.create_proxy());
    let mut overlays: [Option<Overlay>; 2] = [None, None];

    event_loop.run(move |event, target, flow| {
        *flow = ControlFlow::Wait;
        let closing = match &event {
            Event::WindowEvent { window_id, event: WindowEvent::CloseRequested, .. } => *window_id == window.id(),
            Event::UserEvent(Call::Quit) => true,
            _ => false,
        };
        match event {
            Event::UserEvent(Call::Show) => {
                win::unminimize(window.hwnd());
                window.set_visible(true);
                window.set_minimized(false);
                window.set_focus();
            }
            Event::UserEvent(Call::Loaded(page)) => match page {
                Page::Main => check_loaded(&view, page, &calls),
                Page::Overlay(slot) => {
                    if let Some(o) = &overlays[slot as usize] {
                        check_loaded(&o.view, page, &calls);
                    }
                }
            },
            Event::UserEvent(Call::Reload(page)) => {
                let _ = match page {
                    Page::Main => view.load_url(&home),
                    Page::Overlay(slot) => overlays[slot as usize].as_ref().map_or(Ok(()), |o| o.view.load_url(&format!("{home}overlay"))),
                };
            }
            Event::UserEvent(call) if !closing => {
                let slot = match &call {
                    Call::Overlay(slot, _) | Call::OverlayReady(slot) | Call::OverlayHeight(slot, ..) => *slot,
                    _ => return,
                };
                let overlay = &mut overlays[slot as usize];
                // 使わない人のために、はじめて出すときに作る
                if overlay.is_none() && matches!(call, Call::Overlay(_, Some(_))) {
                    *overlay = Overlay::new(target, &mut context, &home, calls.clone(), slot);
                }
                if let Some(o) = overlay {
                    o.call(call);
                }
            }
            _ => {}
        }
        if closing {
            remember(&window, &place_path, &place);
            app.quit.store(true, std::sync::atomic::Ordering::SeqCst);
            // スキンに出した文の片付けが終わるのを待つ
            window.set_visible(false);
            std::thread::sleep(std::time::Duration::from_millis(400));
            *flow = ControlFlow::Exit;
        }
    })
}
