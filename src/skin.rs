//! 選曲画面のスキンに組み込んだレーダーの部品へ、曲ごとの値を渡す。
//!
//! 書くのは、レーダーの部品が入っているスキンの data フォルダの中だけ。ほかのスキンや BMZ のファイルには触らない。

use crate::radar::Radar;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const RADAR: [&str; 3] = ["customize", "advanced", "jiriki_radar"];
/// スキンが足されたり、書けなかったりしたときに、見直すまでの間
pub const AGAIN: Duration = Duration::from_secs(20);

/// 部品 (part) が入っているスキンの、値を置くフォルダ。m-select でないスキンでは、部品は全部 jiriki フォルダに入っている
pub fn places(data_dir: &Path, part: &[&str]) -> Vec<PathBuf> {
    let Ok(skins) = std::fs::read_dir(data_dir.join("skins")) else { return Vec::new() };
    let parts = skins.flatten().flat_map(|s| [part.iter().fold(s.path(), |p, name| p.join(name)), s.path().join(crate::anyskin::HOME)]);
    let mut out: Vec<PathBuf> = parts.filter(|p| p.join("parts.lua").is_file()).map(|p| p.join("data")).collect();
    out.sort();
    out
}

fn line(values: &Radar) -> String {
    values.map(|v| (v.round() as i64).to_string()).join(" ")
}

/// ファイルの名前と中身。曲は、番号の先頭2文字で256個に分ける
fn pages<'a>(songs: impl Iterator<Item = (&'a str, Radar)>) -> HashMap<String, String> {
    let mut lines: HashMap<&str, Vec<(&str, Radar)>> = HashMap::new();
    for (sha, values) in songs.filter(|(sha, _)| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())) {
        lines.entry(&sha[..2]).or_default().push((sha, values));
    }
    let page = |mut songs: Vec<(&str, Radar)>| {
        songs.sort_by_key(|s| s.0);
        songs.iter().map(|(sha, values)| format!("{sha} {}\n", line(values))).collect::<String>()
    };
    lines.into_iter().map(|(head, songs)| (format!("{head}.txt"), page(songs))).collect()
}

/// BMZ が読んでいる途中でも、半分だけの中身を見せないように、別の名前で書いてから置き換える
pub fn put(dir: &Path, name: &str, text: &str) -> std::io::Result<()> {
    let to = dir.join(name);
    if std::fs::read(&to).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    let new = dir.join(format!("{name}.new"));
    std::fs::write(&new, text)?;
    std::fs::rename(&new, &to)
}

/// ファイルに書く前の、渡す分
pub struct Parcel {
    files: HashMap<String, String>,
    songs: usize,
    plays: usize,
}

#[derive(Default)]
pub struct Link {
    places: Vec<PathBuf>,
    looked: Option<Instant>,
    /// 書き終えた時の、測った曲の数と記録の数
    songs: Option<usize>,
    plays: Option<usize>,
}

impl Link {
    /// 組み込んだスキンに渡していない分があるか。songs は測った曲の数、plays は記録の数
    pub fn wants(&mut self, data_dir: &Path, songs: usize, plays: usize) -> bool {
        if self.looked.is_none_or(|at| at.elapsed() > AGAIN) {
            self.looked = Some(Instant::now());
            let now = places(data_dir, &RADAR);
            if now != self.places {
                *self = Self { places: now, looked: self.looked, ..Default::default() };
            }
        }
        !self.places.is_empty() && (self.songs != Some(songs) || self.plays != Some(plays))
    }

    /// 渡す分を文にする。曲の値は、測った曲が増えたときだけ
    pub fn pack<'a>(&self, count: usize, songs: impl Iterator<Item = (&'a str, Radar)>, plays: usize, mine: &Radar) -> Parcel {
        let mut files = if self.songs == Some(count) { HashMap::new() } else { pages(songs) };
        files.insert("me.txt".into(), line(mine) + "\n");
        Parcel { files, songs: count, plays }
    }

    /// 書けなければ、少し後でやり直す
    pub fn give(&mut self, parcel: &Parcel) {
        let write = |dir: &PathBuf| {
            std::fs::create_dir_all(dir)?;
            parcel.files.iter().try_for_each(|(name, text)| put(dir, name, text))
        };
        match self.places.iter().try_for_each(write) {
            Ok(()) => (self.songs, self.plays) = (Some(parcel.songs), Some(parcel.plays)),
            // 次に見直すまで待つ
            Err(_) => self.places.clear(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_skin_with_the_radar_part_gets_the_values() {
        let data = crate::bmz::tests::temp_dir("skin-link");
        let _ = std::fs::remove_dir_all(data.join("skins"));
        let part = data.join("skins/with/customize/advanced/jiriki_radar");
        let other = data.join("skins/without/customize/advanced/default_chart");
        for dir in [&part, &other] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("parts.lua"), "return {}").unwrap();
        }
        let (a, b, bad) = ("ab".to_string() + &"0".repeat(62), "ab".to_string() + &"1".repeat(62), "../../x");
        let songs = [(b.as_str(), [1.4, 2.6, 3.0, 4.0, 5.0, 200.0]), (a.as_str(), [0.0; 6]), (bad, [9.0; 6])];
        let mut link = Link::default();
        assert!(link.wants(&data, 2, 1));
        let parcel = link.pack(2, songs.into_iter(), 1, &[48.9, 39.1, 56.3, 69.9, 42.8, 78.9]);
        link.give(&parcel);
        let read = |name: &str| std::fs::read_to_string(part.join("data").join(name)).unwrap();
        assert_eq!(read("ab.txt"), format!("{a} 0 0 0 0 0 0\n{b} 1 3 3 4 5 200\n"));
        assert_eq!(read("me.txt"), "49 39 56 70 43 79\n");
        assert_eq!(std::fs::read_dir(part.join("data")).unwrap().count(), 2);
        assert!(!other.join("data").exists() && !data.join("skins/without/customize/advanced/jiriki_radar").exists());

        // 変わらなければ何もしない。遊んだ後は、あなたの値だけを書き直す
        assert!(!link.wants(&data, 2, 1));
        assert!(link.wants(&data, 2, 2));
        let parcel = link.pack(2, songs.into_iter(), 2, &[50.0; 6]);
        assert_eq!(parcel.files.len(), 1);
        link.give(&parcel);
        assert_eq!(read("me.txt"), "50 50 50 50 50 50\n");
        assert!(read("ab.txt").contains(&a) && !link.wants(&data, 2, 2));

        // 書けなければ、書けたことにしない
        let parcel = link.pack(3, songs.into_iter(), 3, &[1.0; 6]);
        std::fs::remove_file(part.join("data/me.txt")).unwrap();
        std::fs::create_dir(part.join("data/me.txt")).unwrap();
        link.give(&parcel);
        assert!(link.songs == Some(2) && link.plays == Some(2));
    }

    #[test]
    fn without_such_a_skin_nothing_is_written() {
        let data = crate::bmz::tests::temp_dir("skin-none");
        assert!(!Link::default().wants(&data, 9, 9));
        assert!(!data.join("skins").exists());
    }
}
