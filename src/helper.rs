//! BMZ が「いま選んでいる曲」を知らせる機能 (設定の「oraja_helper 連携」) の受け取り役。
//!
//! BMZ は、選んだ曲が1秒変わらないと、このPCの中だけの通り道 (名前付きパイプ) に1行の JSON を
//! 送る。このツールは受け取るだけで、BMZ には何も返さない。BMZ のファイルも変えない。

use crate::App;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

const PIPE: &str = r"\\.\pipe\oraja_helper";
/// 1回に受け取る長さの上限。BMZ が送るのは1KBほど
const LONGEST: usize = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// BMZ の設定が ON か。読めなければ None
    pub enabled: Option<bool>,
    /// 起動してから、曲を受け取ったことがあるか
    pub heard: bool,
    /// ほかのソフトが同じ通り道を使っていて、受け取れない
    pub busy: bool,
    /// 選曲画面で選んでいる譜面
    pub selected: Option<String>,
}

impl State {
    /// ツールの設定の画面に出す中身
    pub fn view(&self) -> Value {
        json!({ "enabled": self.enabled, "heard": self.heard, "busy": self.busy })
    }

    /// 選曲画面に出す曲。BMZ の設定を切った後に、古い曲を出し続けない
    pub fn song(&self) -> Option<String> {
        self.selected.clone().filter(|_| self.enabled != Some(false))
    }
}

/// 選んだ曲の知らせなら、その譜面の目印
fn selected(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let sha = v["sha256"].as_str().filter(|_| v["event"] == "song_select")?;
    (sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then(|| sha.to_ascii_lowercase())
}

fn wanted(app: &App) -> bool {
    app.settings.lock().unwrap().overlay_radar != "off" && !app.quit.load(Ordering::SeqCst)
}

pub fn run(app: Arc<App>) {
    while !app.quit.load(Ordering::SeqCst) {
        if wanted(&app) {
            let opened = pipe::Pipe::open(PIPE);
            app.helper().busy = opened.is_none();
            if let Some(pipe) = opened {
                while wanted(&app) {
                    if let Some(sha) = pipe.line(LONGEST).as_deref().and_then(selected) {
                        let mut state = app.helper();
                        (state.selected, state.heard) = (Some(sha), true);
                    }
                }
                continue;
            }
            std::thread::sleep(Duration::from_secs(4));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// 設定が OFF になったとき、待っている受け取り役に気づかせて、通り道を空けさせる
pub fn wake() {
    let _ = std::fs::OpenOptions::new().write(true).open(PIPE);
}

#[cfg(windows)]
mod pipe {
    use crate::win::wide;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{ReadFile, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
    use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};

    pub struct Pipe(HANDLE);

    impl Pipe {
        /// ほかのソフトが使っているときは None。ほかの PC からはつなげない
        pub fn open(name: &str) -> Option<Self> {
            let name = wide(name);
            let handle = unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    0,
                    8192,
                    0,
                    std::ptr::null(),
                )
            };
            (handle != INVALID_HANDLE_VALUE).then_some(Self(handle))
        }

        /// 相手がつなぐのを待って、1行を読む。何も来なければ、CPU を使わずに待ち続ける
        pub fn line(&self, longest: usize) -> Option<String> {
            // 待ち始める前に、送って閉じ終えていることもある。その分も読める
            let connected = unsafe { ConnectNamedPipe(self.0, std::ptr::null_mut()) != 0 || matches!(GetLastError(), ERROR_PIPE_CONNECTED | ERROR_NO_DATA) };
            if !connected {
                unsafe { DisconnectNamedPipe(self.0) };
                // 続けて失敗しても、空回りしない
                std::thread::sleep(std::time::Duration::from_millis(200));
                return None;
            }
            let mut out: Vec<u8> = Vec::new();
            let mut buffer = [0u8; 4096];
            while out.len() < longest && !out.contains(&b'\n') {
                let mut n = 0;
                let ok = unsafe { ReadFile(self.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut n, std::ptr::null_mut()) };
                if ok == 0 || n == 0 {
                    break;
                }
                out.extend(&buffer[..n as usize]);
            }
            unsafe { DisconnectNamedPipe(self.0) };
            let end = out.iter().position(|b| *b == b'\n').unwrap_or(out.len());
            String::from_utf8(out[..end].to_vec()).ok()
        }
    }

    impl Drop for Pipe {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(not(windows))]
mod pipe {
    pub struct Pipe;
    impl Pipe {
        pub fn open(_name: &str) -> Option<Self> {
            None
        }
        pub fn line(&self, _longest: usize) -> Option<String> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_selected_song_is_taken() {
        let sha = "AB".repeat(32);
        let line = |event: &str, sha: &str| format!("{{\"event\":\"{event}\",\"source\":\"bmz-player\",\"title\":\"t\",\"sha256\":\"{sha}\"}}\n");
        assert_eq!(selected(&line("song_select", &sha)), Some("ab".repeat(32)));
        assert_eq!(selected(&line("song_play", &sha)), None);
        for broken in [line("song_select", "short"), line("song_select", &"zz".repeat(32)), "{".into(), String::new(), "[1]".into()] {
            assert_eq!(selected(&broken), None, "{broken}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn lines_arrive_one_after_another_and_the_way_is_not_shared() {
        use std::io::Write;
        let name = format!(r"\\.\pipe\jiriki-test-{}", std::process::id());
        let pipe = pipe::Pipe::open(&name).unwrap();
        assert!(pipe::Pipe::open(&name).is_none());
        let to = name.clone();
        let sender = std::thread::spawn(move || {
            // BMZ と同じく、空くのを待ってつなぎ、1行だけ送って閉じる
            for text in ["一つ目\nあまり", "二つ目\n", "", "改行なし"] {
                let mut file = loop {
                    match std::fs::OpenOptions::new().write(true).open(&to) {
                        Ok(f) => break f,
                        Err(_) => std::thread::sleep(Duration::from_millis(5)),
                    }
                };
                file.write_all(text.as_bytes()).unwrap();
            }
        });
        let got: Vec<_> = (0..4).map(|_| pipe.line(LONGEST)).collect();
        sender.join().unwrap();
        assert_eq!(got, ["一つ目", "二つ目", "", "改行なし"].map(|s| Some(s.to_string())));
        drop(pipe);
        assert!(pipe::Pipe::open(&name).is_some());
    }
}
