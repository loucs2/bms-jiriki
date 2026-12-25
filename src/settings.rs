//! このツール自身の設定と記録。exe の隣の `bms-jiriki-data` フォルダにだけ書く。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_GOAL: i64 = 100_000;
pub const DEFAULT_PORT: u16 = 8765;
/// 重ねて出す表示の場所。ほかに "off"。free は、m-select スキンで何も隠さない場所
pub const PLACES: [&str; 5] = ["free", "left_top", "right_top", "left_bottom", "right_bottom"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 1日の目標ノーツ数
    pub goal: i64,
    /// 日付が変わる時刻 (0-23)
    pub day_start_hour: u8,
    /// スマホなど、同じ家の中の機器に見せるか。初期設定は OFF
    pub lan_enabled: bool,
    pub port: u16,
    /// BMZ のデータフォルダ。空なら自動で探す
    pub bmz_data_dir: String,
    /// プロフィール名。空なら BMZ で使用中のもの
    pub profile: String,
    /// おすすめに、最近この日数の間に遊んだ曲を出さない
    pub recommend_skip_days: i64,
    /// おすすめを、難易度表にある曲だけにする
    pub recommend_tabled_only: bool,
    /// 遊び終わった日のまとめを、自動で Claude に送ってコメントをもらうか。初期設定は OFF
    pub claude_auto: bool,
    /// Claude に伝える、自分の実力や目標 (書かなくてもよい)
    pub about_me: String,
    /// BMZ のリザルトと選曲に重ねて出す場所。PLACES のどれかか "off"
    pub overlay_result: String,
    pub overlay_select: String,
    /// 選曲画面で、選んでいる曲のレーダーを出す場所。free は m-select スキンの「譜面傾向」の上
    pub overlay_radar: String,
    /// 大きさ。s, m, l
    pub overlay_size: String,
    /// 「あと何曲・何時ごろ」を出すか
    pub pace: bool,
    /// BMZ のフォルダが古くなったら知らせるか
    pub f5_note: bool,
    /// 「更新ねらい」のフォルダを出すか
    pub again_folder: bool,
    /// 「今日のメニュー」の長さ (分)。0 なら出さない
    pub menu_minutes: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            goal: DEFAULT_GOAL,
            day_start_hour: 0,
            lan_enabled: false,
            port: DEFAULT_PORT,
            bmz_data_dir: String::new(),
            profile: String::new(),
            recommend_skip_days: 3,
            recommend_tabled_only: true,
            claude_auto: false,
            about_me: String::new(),
            overlay_result: "free".to_string(),
            overlay_select: "free".to_string(),
            overlay_radar: "free".to_string(),
            overlay_size: "m".to_string(),
            pace: true,
            f5_note: true,
            again_folder: true,
            menu_minutes: 60,
        }
    }
}

impl Settings {
    pub fn normalized(mut self) -> Self {
        let standard = Self::default();
        let known = |v: &str| v == "off" || PLACES.contains(&v);
        if !known(&self.overlay_result) {
            self.overlay_result = standard.overlay_result;
        }
        if !known(&self.overlay_select) {
            self.overlay_select = standard.overlay_select;
        }
        if !known(&self.overlay_radar) {
            self.overlay_radar = standard.overlay_radar;
        }
        if !["s", "m", "l"].contains(&self.overlay_size.as_str()) {
            self.overlay_size = standard.overlay_size;
        }
        self.menu_minutes = self.menu_minutes.min(300);
        self.goal = self.goal.clamp(1, 10_000_000);
        self.day_start_hour = self.day_start_hour.min(23);
        if self.port < 1024 {
            self.port = DEFAULT_PORT;
        }
        self.bmz_data_dir = self.bmz_data_dir.trim().trim_matches('"').to_string();
        self.recommend_skip_days = self.recommend_skip_days.clamp(0, 30);
        self.profile = self.profile.trim().to_string();
        self.about_me = self.about_me.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect();
        self
    }
}

/// スコアが残らないプレイ (アシスト使用など) のノーツを数えるための控え
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tally {
    /// 控えがどの score.db のものか
    pub source: String,
    /// 最後に見た「累計 − 履歴の合計」
    pub last_gap: Option<i64>,
    /// 最後に見た時点で、いちばん新しい「残らないプレイ」の時刻 (Unix 秒)
    pub last_play: i64,
    /// 日の始まり (Unix 秒) → 履歴に残らなかったノーツ数
    pub by_day: BTreeMap<i64, i64>,
}

pub fn load_json<T: for<'a> Deserialize<'a> + Default>(path: &Path) -> Result<T, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| format!("{} を読めません: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("{} を開けません: {e}", path.display())),
    }
}

/// 途中で電源が切れても壊れないよう、別名で書いてから置き換える
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let tmp: PathBuf = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text)
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| format!("{} に保存できません: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_is_off_and_goal_is_100k_by_default() {
        let s = Settings::default();
        assert!(!s.lan_enabled);
        assert_eq!(s.goal, 100_000);
        // 項目が欠けた古い設定ファイルでも、スマホ表示は OFF のまま
        let s: Settings = serde_json::from_str("{\"goal\":5000}").unwrap();
        assert!(!s.lan_enabled && !s.claude_auto);
        assert_eq!(s.goal, 5000);
    }

    #[test]
    fn out_of_range_values_are_corrected() {
        let s = Settings { goal: -5, day_start_hour: 99, port: 80, overlay_result: "middle".into(), overlay_select: "off".into(), overlay_radar: "x".into(), ..Default::default() }.normalized();
        assert_eq!((s.overlay_result.as_str(), s.overlay_select.as_str(), s.overlay_radar.as_str()), ("free", "off", "free"));
        assert_eq!((s.goal, s.day_start_hour, s.port), (1, 23, DEFAULT_PORT));
    }
}
