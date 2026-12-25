//! BMZ を開いたら、このツールも開く。初期設定は OFF で、設定の画面で ON にしたときだけ働く。
//!
//! ON にすると、Windows にサインインしたときに、この exe が `--watch` 付きで起動する (画面は出ない)。
//! BMZ の窓が出るのを待ち、出たらツールを最小化で開く。BMZ が閉じるまでは眠って待つので、プレイ中は何もしない。
//! BMZ 自体には何もしない。

use serde_json::{json, Value};

/// 見張り役として動くための指定
pub const WATCH: &str = "--watch";
/// 見張り役から開かれたしるし。最小化で開き、すでに動いていれば何もしない
pub const BESIDE: &str = "--beside-bmz";

/// Windows の登録に書かれた文から、exe の場所を取り出す
fn program_in(command: &str) -> Option<&str> {
    command.strip_prefix('"')?.split('"').next()
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::win;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenEventW, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
    };
    use winreg::enums::{RegType, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
    use winreg::{RegKey, RegValue};

    const NAME: &str = "BMS地力ノート";
    pub const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Windows の「スタートアップ アプリ」で止めたときに書かれる所
    pub const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const LOOK_EVERY_MS: u32 = 2000;
    const NO_WINDOW: u32 = 0x0800_0000;

    pub fn registered(run: &str) -> Option<String> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(run, KEY_READ).ok()?.get_value(NAME).ok()
    }

    pub fn blocked(approved: &str) -> bool {
        let value: Option<RegValue> = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(approved, KEY_READ).ok().and_then(|k| k.get_raw_value(NAME).ok());
        // 先頭が奇数なら、利用者が止めている
        value.is_some_and(|v| v.vtype == RegType::REG_BINARY && v.bytes.first().is_some_and(|b| b % 2 == 1))
    }

    pub fn register(run: &str, exe: Option<&Path>) -> std::io::Result<()> {
        let root = RegKey::predef(HKEY_CURRENT_USER);
        match exe {
            Some(exe) => root.create_subkey_with_flags(run, KEY_WRITE)?.0.set_value(NAME, &format!("\"{}\" {WATCH}", exe.display())),
            None => match root.open_subkey_with_flags(run, KEY_WRITE).and_then(|k| k.delete_value(NAME)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        }
    }

    fn start(extra: &[&str], rest: &[String]) -> std::io::Result<()> {
        let exe = std::env::current_exe()?;
        let mut command = Command::new(&exe);
        command.args(extra).args(rest).creation_flags(NO_WINDOW);
        if let Some(dir) = exe.parent() {
            command.current_dir(dir);
        }
        command.spawn().map(|_| ())
    }

    pub fn start_watch() -> std::io::Result<()> {
        start(&[WATCH], &[])
    }

    const STOP: &str = "Local\\BMS-jiriki-watch-stop";
    const ONLY: &str = "Local\\BMS-jiriki-watch";

    /// 見張り役に、終わるよう伝える。いなければ何もしない
    pub fn stop_watch() {
        unsafe {
            let stop = OpenEventW(EVENT_MODIFY_STATE, 0, win::wide(STOP).as_ptr());
            if !stop.is_null() {
                SetEvent(stop);
                CloseHandle(stop);
            }
        }
    }

    /// 見張り役の仕事。rest は、開くツールにそのまま渡す指定
    pub fn watch(rest: &[String]) {
        let (only, stop) = unsafe {
            let only = CreateMutexW(std::ptr::null(), 0, win::wide(ONLY).as_ptr());
            if only.is_null() {
                return;
            }
            // 二重には動かさない。止めた直後の古い見張り役が終わるのは、少し待つ
            if !matches!(WaitForSingleObject(only, 3000), WAIT_OBJECT_0 | WAIT_ABANDONED) {
                return;
            }
            let stop = CreateEventW(std::ptr::null(), 1, 0, win::wide(STOP).as_ptr());
            if stop.is_null() {
                return;
            }
            ResetEvent(stop);
            (only, stop)
        };
        // 順番を待っている間に OFF にされていたら、登録がもうない
        let wanted = || registered(RUN).is_some();
        while wanted() && unsafe { WaitForSingleObject(stop, LOOK_EVERY_MS) } != WAIT_OBJECT_0 {
            let Some(game) = win::open_bmz() else { continue };
            let _ = start(&[BESIDE], rest);
            let both: [HANDLE; 2] = [stop, game];
            let woke = unsafe { WaitForMultipleObjects(2, both.as_ptr(), 0, INFINITE) };
            unsafe { CloseHandle(game) };
            if woke == WAIT_OBJECT_0 {
                break;
            }
        }
        unsafe {
            CloseHandle(stop);
            CloseHandle(only);
        }
    }
}

/// 見張り役として動く。--watch のときだけ呼ぶ
pub fn watch(rest: &[String]) {
    #[cfg(windows)]
    windows::watch(rest);
    #[cfg(not(windows))]
    let _ = rest;
}

/// 画面に出す、いまの状態
pub fn view() -> Value {
    #[cfg(windows)]
    {
        let on = windows::registered(windows::RUN).is_some();
        json!({ "on": on, "blocked": on && windows::blocked(windows::APPROVED) })
    }
    #[cfg(not(windows))]
    json!({ "on": false, "blocked": false })
}

pub fn set(on: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let failed = |e: std::io::Error| format!("Windowsへの登録を変えられませんでした: {e}");
        if on {
            let exe = std::env::current_exe().map_err(failed)?;
            windows::register(windows::RUN, Some(&exe)).map_err(failed)?;
            windows::start_watch().map_err(failed)?;
        } else {
            windows::register(windows::RUN, None).map_err(failed)?;
            windows::stop_watch();
        }
        Ok(())
    }
    #[cfg(not(windows))]
    Err(format!("このPCでは使えません ({on})"))
}

/// ON なのに見張り役がいないときの手当て。exe を別の場所へ移していたら、登録も直す
pub fn keep() {
    #[cfg(windows)]
    {
        let Some(command) = windows::registered(windows::RUN) else { return };
        let Ok(exe) = std::env::current_exe() else { return };
        let place = program_in(&command).map(std::path::PathBuf::from);
        let ours = place.as_ref() == Some(&exe);
        if !ours {
            if place.is_some_and(|p| p.exists()) || windows::register(windows::RUN, Some(&exe)).is_err() {
                return;
            }
        }
        if !windows::blocked(windows::APPROVED) {
            let _ = windows::start_watch();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_taken_out_of_the_registered_line() {
        assert_eq!(program_in(r#""D:\BMZ Player\bms-jiriki.exe" --watch"#), Some(r"D:\BMZ Player\bms-jiriki.exe"));
        assert_eq!(program_in("bms-jiriki.exe --watch"), None);
    }

    /// 本物の登録場所ではなく、試し用の場所で確かめる
    #[cfg(windows)]
    #[test]
    fn registering_can_be_undone_and_a_stop_by_windows_is_noticed() {
        use winreg::enums::{RegType, HKEY_CURRENT_USER};
        let base = format!(r"Software\BMS-jiriki-test-{}", std::process::id());
        let (run, approved) = (format!(r"{base}\Run"), format!(r"{base}\Approved"));
        assert_eq!(windows::registered(&run), None);
        windows::register(&run, None).unwrap();
        windows::register(&run, Some(std::path::Path::new(r"D:\BMZ Player\bms-jiriki.exe"))).unwrap();
        assert_eq!(windows::registered(&run).unwrap(), r#""D:\BMZ Player\bms-jiriki.exe" --watch"#);
        assert!(!windows::blocked(&approved));
        let root = winreg::RegKey::predef(HKEY_CURRENT_USER);
        let key = root.create_subkey(&approved).unwrap().0;
        for (first, blocked) in [(2u8, false), (3, true)] {
            key.set_raw_value("BMS地力ノート", &winreg::RegValue { bytes: vec![first, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], vtype: RegType::REG_BINARY }).unwrap();
            assert_eq!(windows::blocked(&approved), blocked);
        }
        windows::register(&run, None).unwrap();
        assert_eq!(windows::registered(&run), None);
        root.delete_subkey_all(&base).unwrap();
    }
}
