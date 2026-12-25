//! BMZ に付いてくる m-select スキンを複製し、選曲画面とリザルトに、このツールの部品を組み込む。
//!
//! 画面のボタンを押したときだけ動く。元のスキンは読むだけで、書くのは `skins/mz-select-jiriki` の中だけ。

use std::fs;
use std::path::{Path, PathBuf};

const FROM: [&str; 3] = ["resources", "skins", "mz-select"];
const NAME: &str = "mz-select-jiriki";
const BOARD: &[u8] = include_bytes!("../skin/board.lua");
const SONG: &[u8] = include_bytes!("../skin/jiriki_radar/song.png");
const BACK: &[u8] = include_bytes!("../skin/jiriki_radar/back.png");
const WEB: &[u8] = include_bytes!("../skin/jiriki_radar/web.png");
/// 置く場所と中身
const PARTS: [(&str, &[u8]); 17] = [
    ("customize/advanced/jiriki_radar/parts.lua", include_bytes!("../skin/jiriki_radar/parts.lua")),
    ("customize/advanced/jiriki_radar/panel.png", include_bytes!("../skin/jiriki_radar/panel.png")),
    ("customize/advanced/jiriki_radar/board.lua", BOARD),
    ("customize/advanced/jiriki_radar/song.png", SONG),
    ("customize/advanced/jiriki_radar/back.png", BACK),
    ("customize/advanced/jiriki_radar/web.png", WEB),
    ("customize/advanced/jiriki_next/parts.lua", include_bytes!("../skin/jiriki_next/parts.lua")),
    ("customize/advanced/jiriki_next/panel.png", include_bytes!("../skin/jiriki_next/panel.png")),
    ("customize/advanced/jiriki_next/board.lua", BOARD),
    ("result/jiriki/parts.lua", include_bytes!("../skin/result/parts.lua")),
    ("result/jiriki/panel.png", include_bytes!("../skin/result/panel.png")),
    ("result/jiriki/gauge.png", include_bytes!("../skin/result/gauge.png")),
    ("result/jiriki/miss.png", include_bytes!("../skin/result/miss.png")),
    ("result/jiriki/board.lua", BOARD),
    ("result/jiriki/song.png", SONG),
    ("result/jiriki/back.png", BACK),
    ("result/jiriki/web.png", WEB),
];
/// 元からそのまま写すもの。コースのリザルトは変えないので写さない
const KEEP: [&str; 15] = [
    "customize", "system", "license", "list.csv", "readme.txt", "music_select.luaskin",
    "result/customize", "result/font", "result/keys1p.png", "result/keys2p.png", "result/pop1p.png", "result/scroll.png", "result/shutter.png", "result/system.png", "result/result.luaskin",
];

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_dir() {
        return fs::copy(from, to).map(|_| ());
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        copy(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

/// 最初の old を new に替える。見つからなければ、知らない形のスキンなので組み込まない
fn swap(text: String, old: &str, new: &str) -> Result<String, String> {
    if !text.contains(old) {
        return Err("m-selectスキンの形が変わっているため、組み込めません。このツールの新しい版を待ってください。".into());
    }
    Ok(text.replacen(old, new, 1))
}

/// 書き換える3つのファイル
fn changed(from: &Path) -> Result<[(&'static str, String); 3], String> {
    let read = |name: &str| fs::read_to_string(from.join(name)).map_err(|e| format!("m-selectスキンの {name} を読めません: {e}"));
    let eol = |text: &str| if text.contains("\r\n") { "\r\n" } else { "\n" };

    let mut enable = read("customize/advanced/enable.txt")?;
    let nl = eol(&enable);
    let line = format!("default_chart/parts.lua{nl}");
    enable = swap(enable, &line, &format!("{line}jiriki_radar/parts.lua{nl}jiriki_next/parts.lua{nl}"))?;

    let mut load = read("load.lua")?;
    load = swap(load, "local skin_name = \"m-select\"", "local skin_name = \"m-select + 地力ノート \"")?;
    let hook = "\tif skin_config then sound = require";
    load = swap(load, hook, &format!("\tfor _, parts in ipairs(loaded_parts) do\n\t\tif parts.jirikiAfter then parts.jirikiAfter(skin) end\n\tend\n{hook}"))?;

    let mut result = read("result/resultmain.lua")?;
    let nl = eol(&result);
    result = swap(result, "name = \"m-select-result(lua)\"", "name = \"m-select-result + 地力ノート (lua)\"")?;
    result = swap(result, "\nlocal property = {", "\nlocal jiriki = dofile(\"skin/m_select/result/jiriki/parts.lua\")\nop.JIRIKI_OFF, op.JIRIKI_ON = get_property_op(), get_property_op()\n\nlocal property = {\n\tjiriki.property(op.JIRIKI_OFF, op.JIRIKI_ON),")?;
    let hook = format!("\n\t-- シャッター{nl}");
    result = swap(result, &hook, &format!("\n\tif header.type == 7 and skin_config.option[jiriki.name] == op.JIRIKI_ON then jiriki.add(skin) end\n{hook}"))?;
    // 背景は、元のスキンの初期設定と同じ絵を最初の選択にする
    for (kind, picture) in [("aaa", "sample1"), ("aa", "sample2"), ("a", "sample3"), ("clear", "sample3"), ("failed", "sample4")] {
        let path = format!("path = \"customize/resultbg/{kind}/*.png\"");
        result = swap(result, &format!("{path}}}"), &format!("{path}, def = \"{picture}.png\"}}"))?;
    }
    Ok([("customize/advanced/enable.txt", enable), ("load.lua", load), ("result/resultmain.lua", result)])
}

/// 組み込んだスキンがあるか
pub fn installed(data_dir: &Path) -> bool {
    data_dir.join("skins").join(NAME).join("load.lua").is_file()
}

fn build(from: &Path, to: &Path) -> Result<(), String> {
    let texts = changed(from)?;
    let write = || -> std::io::Result<()> {
        // もうあれば、使う人が足した絵を残すため、部品だけを新しくする
        let work = if to.join("load.lua").is_file() { to.to_path_buf() } else { to.with_extension("new") };
        if work != to {
            if work.exists() {
                fs::remove_dir_all(&work)?;
            }
            fs::create_dir_all(work.join("result"))?;
            for name in KEEP {
                copy(&from.join(name), &work.join(name))?;
            }
        }
        for dir in ["customize/advanced/jiriki_radar/data", "customize/advanced/jiriki_next/data", "result/jiriki/data"] {
            fs::create_dir_all(work.join(dir))?;
        }
        for (name, bytes) in PARTS {
            fs::write(work.join(name), bytes)?;
        }
        fs::copy(from.join("customize/advanced/default_commonparts/font/mgenplus-1c-bold.ttf"), work.join("result/jiriki/font.ttf"))?;
        for name in ["customize/advanced/jiriki_next/data/next.txt", "result/jiriki/data/result.txt"] {
            if !work.join(name).exists() {
                fs::write(work.join(name), "\n")?;
            }
        }
        for (name, text) in &texts {
            fs::write(work.join(name), text)?;
        }
        if work != to {
            // 途中で止まった、半端なスキンを見せない
            fs::rename(&work, to)?;
        }
        Ok(())
    };
    write().map_err(|e| format!("スキンを作れませんでした: {e}"))
}

pub fn install(data_dir: &Path) -> Result<(), String> {
    let mut roots: Vec<PathBuf> = data_dir.parent().map(PathBuf::from).into_iter().collect();
    roots.extend(crate::bmz::program_dirs());
    let from = roots.iter().map(|r| FROM.iter().fold(r.clone(), |p, name| p.join(name))).find(|p| p.join("load.lua").is_file()).ok_or(
        "BMZ Playerに付いてくるm-selectスキンが見つかりません。このツールのexeを、bmz-player.exeと同じフォルダに置いて、もう一度押してください。",
    )?;
    build(&from, &data_dir.join("skins").join(NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small_skin(root: &Path) -> PathBuf {
        let from = root.join("from");
        let put = |name: &str, text: &str| {
            fs::create_dir_all(from.join(name).parent().unwrap()).unwrap();
            fs::write(from.join(name), text).unwrap();
        };
        for name in KEEP {
            put(&if name.contains('.') { name.to_string() } else { format!("{name}/x.txt") }, "元");
        }
        put("customize/advanced/default_commonparts/font/mgenplus-1c-bold.ttf", "font");
        put("customize/advanced/enable.txt", "a/parts.lua\r\ndefault_chart/parts.lua\r\nz/parts.lua\r\n");
        put("load.lua", "local skin_name = \"m-select\"\r\n\tif skin_config then sound = require(1) end\r\n");
        let backgrounds: String = ["aaa", "aa", "a", "clear", "failed"].map(|k| format!("{{path = \"customize/resultbg/{k}/*.png\"}},\r\n")).concat();
        put("result/resultmain.lua", &format!("name = \"m-select-result(lua)\"\r\nlocal property = {{\r\n}}\r\n{backgrounds}\t-- シャッター\r\n"));
        from
    }

    #[test]
    fn the_copy_gets_the_parts_and_the_original_stays() {
        let root = crate::bmz::tests::temp_dir("embed");
        let (from, to) = (small_skin(&root), root.join("skins/mz-select-jiriki"));
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        let before = fs::read(from.join("load.lua")).unwrap();
        build(&from, &to).unwrap();
        let read = |name: &str| fs::read_to_string(to.join(name)).unwrap();
        assert_eq!(read("customize/advanced/enable.txt"), "a/parts.lua\r\ndefault_chart/parts.lua\r\njiriki_radar/parts.lua\r\njiriki_next/parts.lua\r\nz/parts.lua\r\n");
        assert!(read("load.lua").contains("jirikiAfter") && read("load.lua").contains("m-select + 地力ノート "));
        assert!(read("result/resultmain.lua").contains("resultbg/a/*.png\", def = \"sample3.png\"}"));
        assert!(to.join("result/jiriki/web.png").is_file() && !root.join("skins/mz-select-jiriki.new").exists());
        assert_eq!(fs::read(from.join("load.lua")).unwrap(), before);

        // もう一度押しても、足した絵と、書いてある値は残る
        fs::write(to.join("customize/mine.png"), "絵").unwrap();
        fs::write(to.join("result/jiriki/data/result.txt"), "値").unwrap();
        build(&from, &to).unwrap();
        assert_eq!((read("customize/mine.png"), read("result/jiriki/data/result.txt")), ("絵".into(), "値".into()));
        assert_eq!(read("load.lua").matches("jirikiAfter then").count(), 1);
    }

    #[test]
    fn an_unknown_skin_is_refused_before_anything_is_written() {
        let root = crate::bmz::tests::temp_dir("embed-unknown");
        let from = small_skin(&root);
        fs::write(from.join("load.lua"), "別の形").unwrap();
        assert!(build(&from, &root.join("skins/mz-select-jiriki")).is_err());
        assert!(!root.join("skins").exists());
    }

    /// 本物の m-select で、前に使っていた作り方と同じものになるか。JIRIKI_SKIN に元、JIRIKI_SKIN_OLD に前の作り方のもの
    #[test]
    #[ignore]
    fn the_real_skin_matches_the_old_way() {
        let Some((from, old)) = std::env::var_os("JIRIKI_SKIN").zip(std::env::var_os("JIRIKI_SKIN_OLD")) else { return };
        let to = crate::bmz::tests::temp_dir("embed-real").join("out");
        build(Path::new(&from), &to).unwrap();
        fn list(dir: &Path, root: &Path, out: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                if e.path().is_dir() { list(&e.path(), root, out) } else { out.insert(e.path().strip_prefix(root).unwrap().into(), fs::read(e.path()).unwrap()); }
            }
        }
        let (mut a, mut b) = Default::default();
        list(&to, &to, &mut a);
        list(Path::new(&old), Path::new(&old), &mut b);
        let bad: Vec<_> = a.keys().chain(b.keys()).filter(|k| a.get(*k) != b.get(*k)).collect();
        assert!(bad.is_empty() && a.len() > 100, "{} {bad:?}", a.len());
    }
}
