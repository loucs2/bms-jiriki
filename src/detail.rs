//! 1曲ぶんの分析を用意する。曲が終わった直後の1回と、画面で前の曲を選んだときだけ動かす。

use crate::model::Play;
use crate::{analysis, now_unix, replay, win, App};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// 分析の結果。譜面や記録は後から変わらないので、同じプレイは計算し直さない
#[derive(Default)]
pub struct Store {
    results: Mutex<HashMap<(i64, i64), Value>>,
}

const KEEP: usize = 300;
/// リプレイは記録より少し遅れて書かれることがあるので、この秒数までは待つ
const REPLAY_WAIT: i64 = 60;

fn compute(profile_dir: PathBuf, play: &Play) -> Result<Value, (String, bool)> {
    let fail = |e: String| (e, false);
    let recorded = play.source.replay_path.as_deref().filter(|p| !p.is_empty());
    let recorded = recorded.ok_or_else(|| fail("このプレイにはリプレイが保存されていません。".to_string()))?;
    let file = replay::replay_file(&profile_dir, recorded)
        .ok_or_else(|| fail("リプレイの場所が、このツールの知っているものと違います。".to_string()))?;
    if !file.is_file() {
        let fresh = now_unix() - play.played_at < REPLAY_WAIT + play.total_notes;
        return Err(("リプレイのファイルが見つかりません。".to_string(), fresh));
    }
    let played = replay::load(&file)
        .and_then(|r| replay::reproduce(r, &play.sha256, &play.source.locations))
        .map_err(fail)?;
    let got = analysis::counts(&played);
    let differ: i64 = (0..6)
        .map(|j| {
            let sum = |c: &[i64; 12]| c[j * 2] + c[j * 2 + 1];
            (sum(&got) - sum(&play.source.counts)).abs()
        })
        .sum();
    // 再現が記録と大きくずれるなら、間違った分析を見せるより出さない
    if differ > (play.total_notes * 3 / 100).max(5) {
        return Err(fail(format!(
            "再現した判定がBMZの記録と合いません（{differ}個ちがい）。BMZの更新で判定の仕組みが変わった可能性があるため、分析を表示しません。"
        )));
    }
    Ok(json!({ "analysis": analysis::analyze(&played), "differ": differ }))
}

pub fn get(app: &App, id: i64) -> Value {
    let play = {
        let view = app.view.lock().unwrap();
        view.report.as_ref().and_then(|r| r.plays.iter().chain(&r.latest).find(|p| p.id == id).cloned())
    };
    let dir = app.profile_dir.lock().unwrap().clone();
    let (Some(play), Some(dir)) = (play, dir) else {
        return json!({ "error": "このプレイは、もう今日の一覧にありません。" });
    };
    let key = (play.id, play.played_at);
    // 計算中は次の依頼を待たせて、2つ以上を同時に動かさない
    let mut results = app.details.results.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(found) = results.get(&key) {
        return found.clone();
    }
    let done = std::thread::spawn(move || {
        win::lower_priority();
        win::step_aside(win::bmz_playing());
        compute(dir, &play)
    })
    .join();
    match done {
        Ok(Ok(value)) => {
            if results.len() >= KEEP {
                results.clear();
            }
            results.insert(key, value.clone());
            value
        }
        Ok(Err((error, retry))) => json!({ "error": error, "retry": retry }),
        Err(_) => json!({ "error": "この譜面の分析中に想定外の問題が起きました。BMZの記録には影響ありません。" }),
    }
}

impl Store {
    pub fn clear(&self) {
        self.results.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}
