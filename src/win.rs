//! Windows の小さな機能: ブラウザを開く、お知らせの窓、処理の優先度を下げる、BMZ の場面を見分ける。

#[cfg(windows)]
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
pub fn open_browser(url: &str) {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let (verb, url) = (wide("open"), wide(url));
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

#[cfg(windows)]
pub fn message(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING};
    let (text, title) = (wide(text), wide("BMS地力ノート"));
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONWARNING);
    }
}

thread_local! {
    static QUIET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// このスレッドの仕事を、BMZ が前に出ている間だけ、CPU とディスクの両方で一番後回しにする。
/// ほかのソフトがディスクを使っていると、後回しの仕事はほとんど進まなくなる。だから普段は使わない。
pub fn step_aside(quiet: bool) {
    if QUIET.replace(quiet) != quiet {
        set_background(quiet);
    }
}

/// 画面が待つ仕事 (短いもの) を、後回しにせずに済ませる
pub fn promptly<T>(work: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            step_aside(self.0);
        }
    }
    let _restore = Restore(QUIET.get());
    step_aside(false);
    work()
}

#[cfg(windows)]
fn set_background(on: bool) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
    };
    unsafe {
        SetThreadPriority(GetCurrentThread(), if on { THREAD_MODE_BACKGROUND_BEGIN } else { THREAD_MODE_BACKGROUND_END });
    }
}

/// CPU の順番だけを、少し後ろにする
#[cfg(windows)]
pub fn lower_priority() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(not(windows))]
pub fn open_browser(_url: &str) {}
#[cfg(not(windows))]
pub fn message(text: &str) {
    eprintln!("{text}");
}
#[cfg(not(windows))]
pub fn lower_priority() {}
#[cfg(not(windows))]
fn set_background(_on: bool) {}

/// 2回目の起動から、すでにあるウィンドウを前に出せるようにする
#[cfg(windows)]
pub fn allow_other_to_front() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
    unsafe {
        AllowSetForegroundWindow(ASFW_ANY);
    }
}
#[cfg(not(windows))]
pub fn allow_other_to_front() {}

/// BMZ のどの場面か
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    Select,
    Decide,
    Play,
    Result,
    /// 題名の形が変わったとき。じゃまをしないよう、プレイ中と同じに扱う
    Unknown,
}

impl Scene {
    pub fn is_play(self) -> bool {
        !matches!(self, Self::Select | Self::Result)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub struct Game {
    pub scene: Scene,
    /// 画面の中で BMZ が映っている所
    pub over: Rect,
}

/// BMZ は、場面が変わるたびにウィンドウの題名を変える
fn scene_of(title: &str) -> Scene {
    let name = title.strip_prefix("bmz-player - ").and_then(|t| t.split_whitespace().next());
    match name {
        Some("Select") => Scene::Select,
        Some("Decide") => Scene::Decide,
        Some("Play") => Scene::Play,
        Some("Result") => Scene::Result,
        _ => Scene::Unknown,
    }
}

/// BMZ が前に出ているときの、場面と場所。ウィンドウの題名と位置を見るだけで、BMZ には何も送らない
#[cfg(windows)]
pub fn game() -> Option<Game> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowTextW};
    // 調べている間に別の窓が前に来ても取り違えないよう、窓は1回だけ決める
    let window = front_window();
    program_of(window).filter(|p| is_bmz(p))?;
    let mut text = [0u16; 128];
    let mut size = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut at = POINT { x: 0, y: 0 };
    let n = unsafe {
        GetClientRect(window, &mut size);
        ClientToScreen(window, &mut at);
        GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32)
    };
    let title = String::from_utf16_lossy(&text[..n.max(0) as usize]);
    Some(Game { scene: scene_of(&title), over: Rect { x: at.x, y: at.y, w: size.right, h: size.bottom } })
}
#[cfg(not(windows))]
pub fn game() -> Option<Game> {
    None
}

/// 前に出ているウィンドウがある画面の広さ
#[cfg(windows)]
pub fn front_screen() -> Option<Rect> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let ok = unsafe { GetMonitorInfoW(MonitorFromWindow(front_window(), MONITOR_DEFAULTTOPRIMARY), &mut info) };
    let r = info.rcMonitor;
    (ok != 0).then_some(Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top })
}
#[cfg(not(windows))]
pub fn front_screen() -> Option<Rect> {
    None
}

/// 重ねて出す窓を、透け具合と場所を決めて、前のソフトの操作を奪わずに出す。alpha が 0 なら見えない
#[cfg(windows)]
pub fn float(window: isize, at: Rect, alpha: u8) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetLayeredWindowAttributes, SetWindowPos, HWND_TOPMOST, LWA_ALPHA, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };
    let window = window as windows_sys::Win32::Foundation::HWND;
    unsafe {
        // 出す前に透け具合を決めておかないと、一瞬だけ中身のない窓が見える
        SetLayeredWindowAttributes(window, 0, alpha, LWA_ALPHA);
        // 拡大率の違う画面へ移ると大きさが変えられてしまうので、移ってからもう一度合わせる
        for _ in 0..2 {
            SetWindowPos(window, HWND_TOPMOST, at.x, at.y, at.w, at.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}
#[cfg(not(windows))]
pub fn float(_window: isize, _at: Rect, _alpha: u8) {}

#[cfg(windows)]
pub fn hide(window: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    unsafe {
        ShowWindow(window as windows_sys::Win32::Foundation::HWND, SW_HIDE);
    }
}
#[cfg(not(windows))]
pub fn hide(_window: isize) {}

#[cfg(windows)]
fn front_window() -> windows_sys::Win32::Foundation::HWND {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }
}

/// いま前に出ているウィンドウの、プログラムの場所
#[cfg(windows)]
fn front_program() -> Option<String> {
    program_of(front_window())
}

#[cfg(windows)]
fn program_of(window: windows_sys::Win32::Foundation::HWND) -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    let ok = unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len);
        CloseHandle(process);
        ok != 0
    };
    ok.then(|| String::from_utf16_lossy(&buffer[..len as usize]))
}
#[cfg(not(windows))]
fn front_program() -> Option<String> {
    None
}

/// いま前に出ているのが BMZ か。前に出ている間は、譜面を調べる重い処理を休む
pub fn bmz_in_front() -> bool {
    front_program().is_some_and(|path| is_bmz(&path))
}

/// いま曲を遊んでいるか。リザルトと選曲は含めない
pub fn bmz_playing() -> bool {
    scene().is_some_and(Scene::is_play)
}

/// 開いている BMZ の場面。別の窓が前にあっても見分ける
#[cfg(windows)]
pub fn scene() -> Option<Scene> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let window = find_bmz()?;
    let mut text = [0u16; 128];
    let n = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
    Some(scene_of(&String::from_utf16_lossy(&text[..n.max(0) as usize])))
}
#[cfg(not(windows))]
pub fn scene() -> Option<Scene> {
    None
}

/// 開いている BMZ の窓。窓のない動かし方 (曲の読み込みなどの命令) は数えない
#[cfg(windows)]
fn find_bmz() -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, IsWindowVisible};
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
        let mut text = [0u16; 32];
        let n = GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32).max(0) as usize;
        let title = String::from_utf16_lossy(&text[..n]);
        if IsWindowVisible(window) != 0 && title.starts_with("bmz-player") && program_of(window).is_some_and(|p| is_bmz(&p)) {
            *(found as *mut HWND) = window;
            return 0;
        }
        1
    }
    let mut window: HWND = std::ptr::null_mut();
    unsafe { EnumWindows(Some(look), &mut window as *mut HWND as LPARAM) };
    (!window.is_null()).then_some(window)
}

/// BMZ の窓が出ていれば、閉じるのを待つための持ち手を返す。使い終わったら CloseHandle する
#[cfg(windows)]
pub fn open_bmz() -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let window = find_bmz()?;
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        (!process.is_null()).then_some(process)
    }
}

/// 窓を、前のソフトの操作を奪わずに最小化で出す。元に戻したときに最大化するかも決めておく
#[cfg(windows)]
pub fn show_minimized(window: isize, maximized: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, SetWindowPlacement, SW_SHOWMINNOACTIVE, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED};
    let window = window as windows_sys::Win32::Foundation::HWND;
    unsafe {
        let mut place: WINDOWPLACEMENT = std::mem::zeroed();
        place.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        GetWindowPlacement(window, &mut place);
        place.showCmd = SW_SHOWMINNOACTIVE as u32;
        place.flags = if maximized { WPF_RESTORETOMAXIMIZED } else { 0 };
        SetWindowPlacement(window, &place);
    }
}
#[cfg(not(windows))]
pub fn show_minimized(_window: isize, _maximized: bool) {}

/// 最小化されていたら、元に戻す
#[cfg(windows)]
pub fn unminimize(window: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, ShowWindow, SW_RESTORE};
    let window = window as windows_sys::Win32::Foundation::HWND;
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
    }
}
#[cfg(not(windows))]
pub fn unminimize(_window: isize) {}

fn is_bmz(path: &str) -> bool {
    path.rsplit(['\\', '/']).next().is_some_and(|name| name.to_ascii_lowercase().starts_with("bmz-player"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn stepping_aside_is_paused_for_short_work_even_if_it_fails() {
        use super::{promptly, step_aside, QUIET};
        step_aside(true);
        assert!(!promptly(|| QUIET.get()) && QUIET.get());
        assert!(std::panic::catch_unwind(|| promptly(|| panic!("test"))).is_err());
        assert!(QUIET.get());
        step_aside(false);
        assert!(!promptly(|| QUIET.get()) && !QUIET.get());
    }

    /// 前に出ているプログラムの名前を、窓を動かさずに確かめる
    #[test]
    #[ignore]
    fn the_program_in_front_can_be_named() {
        let path = super::front_program().unwrap();
        println!("in front: {}", path.rsplit('\\').next().unwrap());
        assert!(path.to_lowercase().ends_with(".exe"));
    }

    #[test]
    fn scenes_are_told_by_the_title_and_unknown_ones_count_as_playing() {
        use super::{scene_of, Scene};
        assert_eq!(scene_of("bmz-player - Result"), Scene::Result);
        assert_eq!(scene_of("bmz-player - Select — 遅延検証"), Scene::Select);
        assert!(scene_of("bmz-player - Play").is_play() && scene_of("bmz-player - Decide").is_play());
        assert!(scene_of("bmz-player").is_play() && scene_of("").is_play());
        assert!(!scene_of("bmz-player - Select").is_play());
    }

    #[test]
    fn only_the_game_itself_is_taken_for_bmz() {
        assert!(super::is_bmz("D:\\BMZ Player\\bmz-player.exe"));
        assert!(!super::is_bmz("D:\\BMZ Player\\bms-jiriki.exe"));
        assert!(!super::is_bmz("C:\\Windows\\explorer.exe"));
    }
}
