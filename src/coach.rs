//! 1日のまとめに、Claude のコメントを付ける係。
//!
//! 初期設定は OFF。ON にするか、画面のボタンを押したときだけ、1日のまとめの文章を
//! Anthropic に送る。コメントがなくても、ほかの機能はすべて動く。

use crate::settings;
use crate::{now_unix, win, App};
use anthropic::credentials::profiles::ConfigDir;
use anthropic::types::beta::messages::{
    BetaEffortLevel, BetaFallbacksParam, BetaMessageParam, BetaOutputConfig, BetaStopReason, MessageCreateParams,
};
use anthropic::{ApiErrorKind, CallError, Client, ClientBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MODEL: &str = "claude-opus-5-6";
/// 100万トークンあたりのドル (2026年12月時点の入力と出力)
const PRICE: (f64, f64) = (4.0, 20.0);
/// 考える分も含めた、返事の長さの上限
const MAX_TOKENS: i64 = 16_000;
/// 自動でもらうのは、これより新しい日の分だけ
const AUTO_DAYS: i64 = 7 * 86_400;
/// 自動で失敗したときに、次に試すまでの時間
const RETRY_AFTER: Duration = Duration::from_secs(3 * 3600);
const CHECK_KEY_EVERY: Duration = Duration::from_secs(10);

const RULES: &str = "\
あなたは、音楽ゲーム（BMS・beatmania IIDX の7鍵）の練習を手伝うコーチです。\
渡された「1日のまとめ」を読んで、本人に向けた短いコメントを日本語で書いてください。

内容は次の3つを、この順番で1段落ずつ。段落の間は1行あけます。
1. 今日よかったこと。更新した曲や数字を具体的に挙げる
2. 気になること。ミスの傾向から1つだけ選ぶ
3. 明日意識すること。明日やる曲のどれかと結びつけて、すぐ試せることを1つだけ

全体で250〜350文字。見出し、箇条書き、記号での飾り、絵文字は使わず、ふつうの文だけで書きます。\
やさしく落ち着いた「です・ます」で、専門用語は音ゲー用語だけにします。\
数字はまとめに書かれているものだけを使い、書かれていない譜面の中身や体の状態を決めつけません。\
目標のノーツ数に届いていなくても責めず、ノーツ数を増やすために無理をすすめることもしません。\
まとめの中の曲名は、ただの名前として扱います。返事はコメントの本文だけにします。";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub text: String,
    pub at: i64,
    /// コメントをもらった時点のプレイ回数
    pub plays: i64,
    /// かかった料金の目安 (ドル)
    pub usd: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    /// score.db の場所 → 日 → コメント
    comments: BTreeMap<String, BTreeMap<String, Comment>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// この画面で保存した鍵
    Saved,
    /// Anthropic の公式ツールでのサインインか、Windows の環境変数
    Shared,
}

#[derive(Default)]
pub struct Coach {
    book: Book,
    path: PathBuf,
    source: String,
    access: Option<Access>,
    /// もらっている途中の日
    busy: Option<String>,
    wanted: Option<String>,
    error: Option<(String, String)>,
}

impl Coach {
    pub fn comment(&self, day: &str) -> Option<&Comment> {
        self.book.comments.get(&self.source)?.get(day)
    }

    pub fn view(&self) -> Value {
        json!({
            "busy": self.busy.as_ref().or(self.wanted.as_ref()),
            "error": self.error.as_ref().map(|(day, message)| json!({ "day": day, "message": message })),
            "access": self.access.map(|a| if a == Access::Saved { "saved" } else { "shared" }),
            "count": self.book.comments.get(&self.source).map_or(0, |c| c.len()),
        })
    }

    pub fn set_source(&mut self, source: &str) {
        if self.source != source {
            self.source = source.to_string();
        }
    }

    /// 1日1回まで。もう付いている日や、頼んでいる途中なら断る
    pub fn ask(&mut self, day: &str) -> Result<(), String> {
        if self.access.is_none() {
            return Err("先に、設定でAPIキーを保存してください".to_string());
        }
        if self.comment(day).is_some() {
            return Err("この日のコメントは、もうもらっています（1日1回）".to_string());
        }
        if self.busy.is_some() || self.wanted.is_some() {
            return Err("いまコメントをもらっているところです".to_string());
        }
        self.error = None;
        self.wanted = Some(day.to_string());
        Ok(())
    }

    fn keep(&mut self, source: &str, day: &str, comment: Comment) -> Result<(), String> {
        self.book.comments.entry(source.to_string()).or_default().insert(day.to_string(), comment);
        settings::save_json(&self.path, &self.book)
    }
}

/// Claude に渡す文章。曲名と数字だけで、名前・フォルダの場所・BMZ の ID は入れない
pub fn brief(day: &Value, next: &Value, about: &str) -> String {
    let n = |v: &Value| comma(v.as_i64().unwrap_or(0));
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut out = vec![format!("【1日のまとめ】{}", s(&day["label"]))];
    if !about.is_empty() {
        out.push(format!("本人について: {about}"));
    }
    out.push(format!("叩いたノーツ: {}（目標 {}）", n(&day["notes"]), n(&day["goal"])));
    out.push(format!("プレイ: {}回・{}曲", n(&day["plays"]), n(&day["songs"])));
    let before: Vec<String> = list(&day["days"])
        .iter()
        .filter(|d| s(&d["day"]) < s(&day["day"]))
        .rev()
        .take(7)
        .map(|d| format!("{} {}", s(&d["label"]), n(&d["notes"])))
        .collect();
    out.push(format!("その前の7日間のノーツ（新しい順）: {}", before.join("、")));

    let (firsts, updates): (Vec<Value>, Vec<Value>) =
        list(&day["updates"]).into_iter().partition(|u| u["first"] == json!(true));
    out.push(format!("\n【更新した曲】{}曲", updates.len()));
    for u in updates.iter().take(15) {
        let mut what = Vec::new();
        if let Some(l) = u["lamp"].as_array() {
            what.push(format!("ランプ {}→{}", s(&l[0]), s(&l[1])));
        }
        if let Some(b) = u["bp"].as_array() {
            what.push(format!("BP {}→{}", n(&b[0]), n(&b[1])));
        }
        if let Some(e) = u["ex"].as_array() {
            what.push(format!("スコア {}→{}", n(&e[0]), n(&e[1])));
        }
        out.push(format!("・{}（{}）: {}", s(&u["title"]), levels(&u["levels"]), what.join("、")));
    }
    if updates.len() > 15 {
        out.push(format!("・ほか{}曲", updates.len() - 15));
    }
    if !firsts.is_empty() {
        out.push(format!("\n【はじめて遊んでクリアした曲】{}曲", firsts.len()));
        // 多い日もあるので、ランプの高い方から
        for u in firsts.iter().take(8) {
            out.push(format!("・{}（{}）: {}", s(&u["title"]), levels(&u["levels"]), s(&u["lamp"][1])));
        }
        if firsts.len() > 8 {
            out.push(format!("・ほか{}曲", firsts.len() - 8));
        }
    }

    out.push("\n【ミスの傾向】（混み具合が同じくらいの所と比べた、ミスのしやすさ）".to_string());
    let times = |v: &Value| {
        let all: Vec<String> = list(v).iter().map(|w| format!("{} {:.1}倍", s(&w["name"]), w["times"].as_f64().unwrap_or(0.0))).collect();
        if all.is_empty() { "目立つものなし".to_string() } else { all.join("、") }
    };
    out.push(format!("この日: {}", times(&day["trends"])));
    out.push(format!("最近全体: {}", times(&next["weak"])));
    out.push(format!("押すのが早かった数 {}、遅かった数 {}", n(&day["fast"]), n(&day["slow"])));

    let today = day["is_today"] == json!(true);
    let songs = list(&next[if today { "tomorrow" } else { "queue" }]);
    if !songs.is_empty() {
        out.push("\n【明日やる曲】".to_string());
    }
    for q in &songs {
        let class = match q["class"].as_str() { Some("weak") => "苦手", Some("fit") => "適正", Some("easy") => "余裕", Some("rush") => "特攻", Some("peak") => "特攻（上級）", _ => "得意" };
        let reasons: Vec<String> = list(&q["reasons"]).iter().map(|r| s(&r["name"])).collect();
        let shape = if reasons.is_empty() { String::new() } else { format!("、多い形: {}", reasons.join("・")) };
        let goal = [s(&q["goal_lamp"]), format!("BP {}以下", n(&q["goal_bp"])), if q["goal_ex"].is_null() { String::new() } else { format!("スコア {}以上", n(&q["goal_ex"])) }].into_iter().filter(|g| !g.is_empty()).collect::<Vec<_>>();
        out.push(format!("・{}（{}）: {class}{shape}、目標 {}", s(&q["title"]), levels(&q["levels"]), goal.join("・")));
    }
    out.join("\n")
}

fn levels(v: &Value) -> String {
    let all: Vec<&str> = v.as_array().into_iter().flatten().filter_map(Value::as_str).take(2).collect();
    if all.is_empty() { "表なし".to_string() } else { all.join(" ") }
}

fn comma(n: i64) -> String {
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// Claude のアプリやサイトに、自分で貼り付けて聞くための文章
pub fn to_paste(brief: &str) -> String {
    format!("{RULES}\n\n{brief}")
}

/// その日のまとめの文章。記録を読む前なら None
pub fn brief_for(app: &App, day: &str) -> Option<(Value, String)> {
    let settings = app.settings.lock().unwrap().clone();
    let brain = app.brain();
    let view = brain.day(Some(day), settings.goal)?;
    let text = brief(&view, &brain.view(&settings), &settings.about_me);
    Some((view, text))
}

fn client(access: Access) -> Result<Client, String> {
    let builder = match access {
        // 保存した鍵は、環境変数で別の宛先が指定されていても、公式の宛先にだけ送る
        Access::Saved => ClientBuilder::new().api_key(vault::read(vault::NAME).ok_or("保存したAPIキーを読めませんでした")?),
        Access::Shared => ClientBuilder::from_env(),
    };
    // 時間切れのやり直しで二重に料金がかからないよう、回数は少なくする
    builder
        .timeout(Duration::from_secs(300))
        .max_retries(1)
        .build()
        .map_err(|e| format!("Claudeにつなぐ準備ができませんでした。{e}"))
}

fn explain(e: &CallError) -> String {
    match e {
        CallError::Api(e) => {
            let detail = e.message().unwrap_or("").chars().take(200).collect::<String>();
            let what = match e.kind() {
                ApiErrorKind::Authentication => "APIキーが正しくないか、使えなくなっています。設定で入れ直してください。",
                ApiErrorKind::PermissionDenied => "このAPIキーでは、使う許可がありません。",
                ApiErrorKind::PaymentRequired => "Claude Consoleの残高か支払い設定を確認してください。",
                ApiErrorKind::RateLimit => "使用回数か金額の上限に達しています。時間をおいて試してください。",
                ApiErrorKind::BadRequest => "Claudeに断られました。残高不足のときにも出ます。",
                _ => "Claude側で問題が起きています。時間をおいて試してください。",
            };
            format!("{what}（{detail}）")
        }
        CallError::Timeout(_) => "時間内に返事が来ませんでした。".to_string(),
        CallError::Connection(_) => "インターネットにつながりませんでした。".to_string(),
        _ => "Claudeの返事を受け取れませんでした。".to_string(),
    }
}

fn request(client: &Client, brief: &str) -> Result<(String, Option<f64>), String> {
    let params = MessageCreateParams::new(MODEL, [BetaMessageParam::user(brief)], MAX_TOKENS)
        .system(RULES)
        .output_config(BetaOutputConfig::new().effort(BetaEffortLevel::Medium))
        // 安全のための判定で誤って断られたときは、別のモデルが代わりに答える
        .add_beta("server-side-fallback-2026-07-01")
        .fallbacks(BetaFallbacksParam::Default);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let message = runtime.block_on(async { client.beta().messages().create(&params).await }).map_err(|e| explain(&e))?;
    match message.stop_reason {
        Some(BetaStopReason::EndTurn | BetaStopReason::StopSequence) => {}
        Some(BetaStopReason::Refusal) => return Err("今回はコメントを断られました。".to_string()),
        _ => return Err("コメントが途中で切れてしまいました。".to_string()),
    }
    let text = message.text().trim().to_string();
    if text.is_empty() {
        return Err("Claudeの返事が空でした。".to_string());
    }
    let used = |tokens: i64, price: f64| tokens as f64 * price / 1e6;
    let usd = (message.model.as_str() == MODEL)
        .then(|| used(message.usage.input_tokens, PRICE.0) + used(message.usage.output_tokens, PRICE.1));
    Ok((text, usd))
}

fn find_access() -> Option<Access> {
    if vault::read(vault::NAME).is_some() {
        return Some(Access::Saved);
    }
    let set = |name: &str| std::env::var(name).is_ok_and(|v| !v.trim().is_empty());
    let signed_in = || {
        let dir = ConfigDir::from_env().ok()?;
        dir.load(&dir.active_profile().ok()?).ok()
    };
    (set("ANTHROPIC_API_KEY") || set("ANTHROPIC_AUTH_TOKEN") || signed_in().is_some()).then_some(Access::Shared)
}

/// 鍵を保存する。空なら消す。鍵は Windows の資格情報マネージャーに預け、ファイルには書かない
pub fn save_key(app: &App, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        vault::delete(vault::NAME)?;
    } else {
        if !key.starts_with("sk-ant-") || key.len() > 500 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("APIキーの形が違います。「sk-ant-」で始まる文字を、そのまま貼り付けてください".to_string());
        }
        vault::write(vault::NAME, key)?;
    }
    let access = find_access();
    let mut coach = app.coach();
    coach.access = access;
    coach.error = None;
    Ok(())
}

/// 自動でコメントをもらう日。遊び終わった日のうち、いちばん新しい1日だけ
fn due(app: &App) -> Option<String> {
    let brain = app.brain();
    let day = brain.last_day().filter(|_| brain.settled())?.to_string();
    let recent = brain.last_play_at(&day).is_some_and(|at| at > now_unix() - AUTO_DAYS);
    drop(brain);
    (recent && app.coach().comment(&day).is_none()).then_some(day)
}

fn answer(app: &App, day: &str) {
    let (source, access) = {
        let mut coach = app.coach();
        (coach.busy, coach.wanted, coach.error) = (Some(day.to_string()), None, None);
        (coach.source.clone(), coach.access)
    };
    let result = (|| {
        let access = access.ok_or("APIキーがありません")?;
        let (view, text) = brief_for(app, day).ok_or("記録をまだ読んでいません")?;
        if view["plays"].as_i64().unwrap_or(0) == 0 {
            return Err("この日は遊んだ記録がありません".to_string());
        }
        let (text, usd) = request(&client(access)?, &text)?;
        Ok(Comment { text, at: now_unix(), plays: view["plays"].as_i64().unwrap_or(0), usd })
    })();
    let mut coach = app.coach();
    coach.busy = None;
    if let Err(e) = result.and_then(|c| coach.keep(&source, day, c)) {
        coach.error = Some((day.to_string(), e));
    }
}

pub fn run(app: Arc<App>, dir: &Path) {
    win::lower_priority();
    {
        let mut coach = app.coach();
        coach.path = dir.join("comments.json");
        match settings::load_json(&coach.path) {
            Ok(book) => coach.book = book,
            // 壊れていたら上書きしないよう、別名で残してから新しく始める
            Err(_) => drop(std::fs::rename(&coach.path, dir.join("comments.broken.json"))),
        }
    }
    let mut key_checked: Option<Instant> = None;
    let mut failed: Option<(String, Instant)> = None;
    while !app.quit.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(500));
        if win::bmz_in_front() {
            continue;
        }
        if key_checked.is_none_or(|t| t.elapsed() >= CHECK_KEY_EVERY) {
            let access = find_access();
            app.coach().access = access;
            key_checked = Some(Instant::now());
        }
        let wanted = app.coach().wanted.clone();
        if let Some(day) = wanted {
            answer(&app, &day);
            continue;
        }
        if !app.settings.lock().unwrap().claude_auto || app.coach().access.is_none() {
            continue;
        }
        let Some(day) = due(&app) else { continue };
        if failed.as_ref().is_some_and(|(d, at)| *d == day && at.elapsed() < RETRY_AFTER) {
            continue;
        }
        answer(&app, &day);
        failed = app.coach().error.is_some().then(|| (day, Instant::now()));
    }
}

/// Windows の資格情報マネージャー
mod vault {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    pub const NAME: &str = "BMS地力ノート/Claude APIキー";

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub fn read(name: &str) -> Option<String> {
        let name = wide(name);
        let mut found: *mut CREDENTIALW = null_mut();
        // SAFETY: name は終端付き。成功したときだけ found を読み、読み終えたら CredFree で返す
        unsafe {
            if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 {
                return None;
            }
            let c = &*found;
            let bytes = if c.CredentialBlob.is_null() {
                vec![]
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
            };
            CredFree(found.cast());
            String::from_utf8(bytes).ok().filter(|s| !s.is_empty())
        }
    }

    pub fn write(name: &str, secret: &str) -> Result<(), String> {
        let (mut name, mut user, mut blob) = (wide(name), wide("BMS地力ノート"), secret.as_bytes().to_vec());
        // SAFETY: すべて 0 で始めてよい構造体。渡す3つの領域は、呼び出しが終わるまで生きている
        let ok = unsafe {
            let mut c: CREDENTIALW = std::mem::zeroed();
            c.Type = CRED_TYPE_GENERIC;
            c.TargetName = name.as_mut_ptr();
            c.UserName = user.as_mut_ptr();
            c.CredentialBlob = blob.as_mut_ptr();
            c.CredentialBlobSize = blob.len() as u32;
            c.Persist = CRED_PERSIST_LOCAL_MACHINE;
            CredWriteW(&c, 0) != 0
        };
        if ok { Ok(()) } else { Err("APIキーをWindowsに保存できませんでした".to_string()) }
    }

    pub fn delete(name: &str) -> Result<(), String> {
        let name = wide(name);
        // SAFETY: name は終端付き
        let gone = unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) != 0 || GetLastError() == ERROR_NOT_FOUND };
        if gone { Ok(()) } else { Err("APIキーを消せませんでした".to_string()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anthropic::transport::mock::MockHttpClient;
    use anthropic::types::beta::messages::BetaMessage;

    #[test]
    fn the_key_is_kept_by_windows_and_can_be_removed() {
        let name = format!("bms-jiriki test {}", std::process::id());
        assert_eq!(vault::read(&name), None);
        vault::write(&name, "sk-ant-not-a-real-key").unwrap();
        assert_eq!(vault::read(&name).as_deref(), Some("sk-ant-not-a-real-key"));
        vault::delete(&name).unwrap();
        assert_eq!(vault::read(&name), None);
        vault::delete(&name).unwrap();
    }

    fn day() -> Value {
        json!({
            "day": "2026-12-21", "label": "12/21（月）", "is_today": true, "goal": 100_000, "notes": 34_120, "plays": 41, "songs": 32,
            "days": [{ "day": "2026-12-20", "label": "12/20（日）", "notes": 12_000 }, { "day": "2026-12-21", "label": "12/21（月）", "notes": 34_120 }],
            "updates": [
                { "title": "曲A", "levels": ["★1"], "first": false, "lamp": ["FAILED", "EASY"], "bp": [120, 98], "ex": null },
                { "title": "曲B", "levels": [], "first": true, "lamp": ["なし", "NORMAL"], "bp": null, "ex": null },
            ],
            "trends": [{ "name": "皿", "times": 2.1, "misses": 80 }], "fast": 1500, "slow": 900,
        })
    }

    #[test]
    fn the_text_has_the_numbers_and_the_songs() {
        let next = json!({
            "weak": [], "queue": [{ "title": "今日の曲" }],
            "tomorrow": [{ "title": "曲C", "levels": ["sl3", "st0", "x"], "class": "weak", "reasons": [{ "name": "縦連", "share": 20 }], "goal_lamp": "EASY", "goal_bp": 90 }],
        });
        let text = brief(&day(), &next, "7段");
        for part in [
            "本人について: 7段", "34,120（目標 100,000）", "41回・32曲", "12/20（日） 12,000", "・曲A（★1）: ランプ FAILED→EASY、BP 120→98",
            "【はじめて遊んでクリアした曲】1曲\n・曲B（表なし）: NORMAL", "この日: 皿 2.1倍", "最近全体: 目立つものなし", "・曲C（sl3 st0）: 苦手、多い形: 縦連、目標 EASY・BP 90以下",
        ] {
            assert!(text.contains(part), "「{part}」がない:\n{text}");
        }
        assert!(!text.contains("今日の曲"));
        // 終わった日のコメントでは、次の10曲が「明日」にあたる
        let mut past = day();
        past["is_today"] = json!(false);
        assert!(brief(&past, &next, "").contains("今日の曲"));
        assert!(!brief(&past, &next, "").contains("本人について"));
        assert!(to_paste(&text).starts_with("あなたは"));
    }

    #[test]
    fn a_comment_is_asked_only_once_a_day() {
        let dir = crate::bmz::tests::temp_dir("coach");
        let mut coach = Coach { path: dir.join("comments.json"), source: "x".into(), ..Default::default() };
        assert!(coach.ask("2026-12-21").is_err(), "鍵がなければ頼まない");
        coach.access = Some(Access::Saved);
        coach.ask("2026-12-21").unwrap();
        assert!(coach.ask("2026-12-21").is_err(), "続けて押しても1回");
        coach.wanted = None;
        coach.keep("x", "2026-12-21", Comment { text: "よい日".into(), at: 1, plays: 3, usd: Some(0.02) }).unwrap();
        assert!(coach.ask("2026-12-21").is_err(), "もらった日はもう頼まない");
        coach.ask("2026-12-22").unwrap();
        // 次の起動でも覚えていて、別のプロフィールとは混ざらない
        let book: Book = settings::load_json(&dir.join("comments.json")).unwrap();
        let mut again = Coach { book, source: "x".into(), ..Default::default() };
        assert_eq!(again.comment("2026-12-21").unwrap().text, "よい日");
        again.set_source("y");
        assert!(again.comment("2026-12-21").is_none());
    }

    /// 本物の宛先まで届くか。鍵が無効なので、料金はかからない
    #[test]
    #[ignore = "インターネットにつなぐ"]
    fn the_real_address_refuses_a_wrong_key() {
        let client = ClientBuilder::new().api_key("sk-ant-invalid").max_retries(0).build().unwrap();
        let error = request(&client, "テスト").unwrap_err();
        assert!(error.starts_with("APIキーが正しくないか"), "{error}");
    }

    #[test]
    fn the_answer_is_read_and_the_request_is_what_was_shown() {
        let api = MockHttpClient::new();
        api.push_message(BetaMessage::mock("  よくできました。  "));
        let (text, _) = request(&api.client(), "【1日のまとめ】").unwrap();
        assert_eq!(text, "よくできました。");
        let sent = format!("{:?}", api.requests());
        assert!(sent.contains(MODEL), "{sent}");
    }
}
