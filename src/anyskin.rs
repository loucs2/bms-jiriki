//! m-select 以外のスキンにも、このツールの部品を組み込む。
//!
//! 元のスキンの隣に `skins/jiriki-<名前>` フォルダを作る。中のフォルダは元のスキンへのリンクなので、場所を取らない。
//! 画面の入口のファイルだけを作り替えて、元の中身に部品 (skin/any/parts.lua) を足す。
//! 元のスキンは読むだけ。リンクの中には絶対に書かない。

use crate::embed;
use serde_json::{json, Map, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// 部品と、値を置くフォルダ
pub const HOME: &str = "jiriki";
const PREFIX: &str = "jiriki-";
const PARTS: &[u8] = include_bytes!("../skin/any/parts.lua");
/// フォルダの深さ、JSON の入れ子の上限。BMZ と同じ
const DEEP: usize = 64;

/// 足す画面。選曲とリザルト
fn wanted(kind: i64) -> bool {
    kind == 5 || kind == 7
}

/// BMZ のスキンが入るフォルダ。使う人が足したものを先に見る
fn libraries(data_dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![data_dir.join("skins")];
    out.extend(data_dir.parent().map(PathBuf::from).into_iter().chain(crate::bmz::program_dirs()).map(|r| r.join("resources").join("skins")));
    out
}

fn find(data_dir: &Path, name: &str) -> Option<PathBuf> {
    libraries(data_dir).into_iter().map(|l| l.join(name)).find(|p| p.is_dir())
}

fn made(data_dir: &Path, name: &str) -> bool {
    data_dir.join("skins").join(format!("{PREFIX}{name}")).join(HOME).join("parts.lua").is_file()
}

/// 選べるスキン。LR2 の形しかないものは、組み込めない印を付ける
pub fn list(data_dir: &Path) -> Vec<Value> {
    let mut names: Vec<String> = libraries(data_dir).iter().filter_map(|l| fs::read_dir(l).ok()).flatten().flatten()
        .filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with(PREFIX) && !n.starts_with(embed::NAME)).collect();
    names.sort_by_key(|n| (n != embed::FROM, n.to_lowercase()));
    names.dedup();
    names.iter().filter_map(|name| {
        let mut has = Has::default();
        look(&find(data_dir, name)?, 0, &mut has);
        let lr2 = !has.select && !has.result && has.lr2;
        let special = name == embed::FROM && embed::installed(data_dir);
        (has.select || has.result || lr2).then(|| json!({
            "name": name, "select": has.select, "result": has.result, "lr2": lr2, "made": special || made(data_dir, name),
        }))
    }).collect()
}

#[derive(Default)]
struct Has {
    select: bool,
    result: bool,
    lr2: bool,
}

/// Lua を動かさずに、選曲かリザルトの画面があるかを調べる。「type = 5」のような書き方か、入口のファイルの名前で見分ける
/// (ModernChic のリザルトは type を変数で渡す)
fn look(dir: &Path, depth: usize, has: &mut Has) {
    for path in children(dir).filter(|_| depth < DEEP) {
        if path.is_dir() {
            look(&path, depth + 1, has);
            continue;
        }
        let mut found = |kind: i64| match kind {
            5 => has.select = true,
            7 => has.result = true,
            _ => {}
        };
        if extension(&path) == "luaskin" {
            name_kind(&path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase()).into_iter().for_each(&mut found);
        }
        match extension(&path).as_str() {
            "json" => found(json_kind(&path).unwrap_or(-1)),
            "lua" | "luaskin" => fs::read(&path).map(|text| lua_kinds(&text).into_iter().for_each(&mut found)).unwrap_or(()),
            "lr2skin" => has.lr2 |= fs::read(&path).is_ok_and(|text| {
                String::from_utf8_lossy(&text).lines().any(|l| l.starts_with("#INFORMATION,5,") || l.starts_with("#INFORMATION,7,"))
            }),
            _ => {}
        }
    }
}

fn children(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// 入口のファイルの名前から分かる画面。skinselect はスキンを選ぶ画面、courseresult は段位のリザルト
fn name_kind(name: &str) -> Option<i64> {
    match name {
        n if n.contains("skin") || n.contains("course") => None,
        n if n.contains("select") => Some(5),
        n if n.contains("result") => Some(7),
        _ => None,
    }
}

fn lua_kinds(text: &[u8]) -> Vec<i64> {
    let text = text.to_ascii_lowercase();
    let mut out = Vec::new();
    for at in (0..text.len()).filter(|&i| text[i..].starts_with(b"type")) {
        let rest: Vec<u8> = text[at + 4..].iter().copied().take(40).filter(|b| !b.is_ascii_whitespace()).take(3).collect();
        if let [b'=', kind @ (b'5' | b'7'), after @ ..] = rest.as_slice() {
            if !after.first().is_some_and(u8::is_ascii_digit) {
                out.push((kind - b'0') as i64);
            }
        }
    }
    out
}

/// JSON の形のスキンなら、どの画面か
fn json_kind(path: &Path) -> Option<i64> {
    let value = read_json(path).ok()?;
    let kind = value.get("type")?.as_f64()?;
    Some(kind as i64)
}

/// BMZ の一覧に出る入口か
fn is_entry(path: &Path) -> bool {
    match extension(path).as_str() {
        "luaskin" | "lr2skin" => true,
        "json" => json_kind(path).is_some(),
        _ => false,
    }
}

fn holds_entry(dir: &Path, depth: usize) -> bool {
    depth < DEEP && children(dir).any(|p| if p.is_dir() { holds_entry(&p, depth + 1) } else { is_entry(&p) })
}

/// ゆるい JSON を読む。BMZ と同じく、注釈・余分なコンマ・足りないコンマを許し、文字は UTF-8 か Shift_JIS
fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| format!("{} を読めません: {e}", path.display()))?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t.to_string(),
        Err(_) => encoding_rs::SHIFT_JIS.decode_without_bom_handling(bytes).0.into_owned(),
    };
    let mut rest = text.as_str();
    json_value(&mut rest, 0).ok_or_else(|| format!("{} の形を読み取れません", path.display()))
}

/// 空白と注釈。コンマも飛ばすので、余分でも足りなくても同じに読める
fn skip(rest: &mut &str) -> Option<()> {
    loop {
        *rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.starts_with("//") {
            *rest = &rest[rest.find(['\r', '\n']).unwrap_or(rest.len())..];
        } else if rest.starts_with("/*") {
            *rest = &rest[rest.find("*/")? + 2..];
        } else {
            return Some(());
        }
    }
}

fn json_value(rest: &mut &str, depth: usize) -> Option<Value> {
    skip(rest)?;
    if depth > DEEP {
        return None;
    }
    match rest.chars().next()? {
        '[' => {
            *rest = &rest[1..];
            let mut out = Vec::new();
            loop {
                skip(rest)?;
                if let Some(after) = rest.strip_prefix(']') {
                    *rest = after;
                    return Some(Value::Array(out));
                }
                out.push(json_value(rest, depth + 1)?);
            }
        }
        '{' => {
            *rest = &rest[1..];
            let mut out = Map::new();
            loop {
                skip(rest)?;
                if let Some(after) = rest.strip_prefix('}') {
                    *rest = after;
                    return Some(Value::Object(out));
                }
                let key = json_value(rest, depth + 1)?.as_str()?.to_string();
                skip(rest)?;
                *rest = rest.strip_prefix(':')?;
                out.insert(key, json_value(rest, depth + 1)?);
            }
        }
        '"' => {
            let mut back = false;
            let end = rest.char_indices().skip(1).find(|&(_, c)| {
                let end = c == '"' && !back;
                back = c == '\\' && !back;
                end
            })?.0 + 1;
            let out = serde_json::from_str(&rest[..end]).ok()?;
            *rest = &rest[end..];
            Some(out)
        }
        _ => {
            let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && !"+-.".contains(c)).unwrap_or(rest.len());
            // FZ-Skin のリザルトに "y":00 がある。BMZ は読めないが、0 と読めば使える
            let mut word = &rest[..end];
            while word.starts_with('0') && word[1..].starts_with(|c: char| c.is_ascii_digit()) {
                word = &word[1..];
            }
            let out = serde_json::from_str(word).ok()?;
            *rest = &rest[end..];
            Some(out)
        }
    }
}

/// 別のファイルを読み込む指定 (include) を、その中身に置き換える
fn include(value: Value, dir: &Path, root: &Path, depth: usize) -> Result<Value, String> {
    if depth > DEEP {
        return Err("スキンの読み込みの指定が深すぎます".into());
    }
    match value {
        Value::Object(map) => {
            if let Some(name) = map.get("include").and_then(Value::as_str) {
                // skin/<名前>/… は、スキンのフォルダから数える
                let inner = name.strip_prefix("skin/").and_then(|n| n.split_once('/')).map(|(_, n)| root.join(n));
                let path = inner.filter(|p| p.is_file()).unwrap_or_else(|| dir.join(name));
                return include(read_json(&path)?, path.parent().unwrap_or(dir), root, depth + 1);
            }
            map.into_iter().map(|(k, v)| Ok((k, include(v, dir, root, depth + 1)?))).collect::<Result<Map<_, _>, String>>().map(Value::Object)
        }
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                let spread = item.get("include").is_some();
                match include(item, dir, root, depth + 1)? {
                    Value::Array(more) if spread => out.extend(more),
                    one => out.push(one),
                }
            }
            Ok(Value::Array(out))
        }
        other => Ok(other),
    }
}

fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_ascii_control() => out += &format!("\\{:03}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

fn lua(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            out.push('{');
            for (key, v) in map.iter().filter(|(_, v)| !v.is_null()) {
                *out += &format!("[{}]=", quote(key));
                lua(v, out);
                out.push(',');
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('{');
            for v in items.iter().filter(|v| !v.is_null()) {
                lua(v, out);
                out.push(',');
            }
            out.push_str("}\n");
        }
        Value::String(text) => *out += &quote(text),
        Value::Null => out.push_str("nil"),
        other => *out += &other.to_string(),
    }
}

/// 「おまかせ」の場所。画面を見て、空いている所を選んである
fn spots(name: &str) -> &'static str {
    let name = name.to_lowercase();
    // フォルダの名前は、入れた人が少し変えていることがある (my_beatoraja_skin-master など) ので、一部が合えばよい
    [
        ("luxez-flat", "{radar = {x = 634, y = 100, size = 0.62}, next = {x = 836, y = 102}, result = {x = 940, y = 160}}"),
        ("default", "{radar = {x = 465, y = 240}, next = {x = 470, y = 910}, result = {x = 1350, y = 150, size = 0.9}}"),
        ("modernchic", "{radar = {x = 90, y = 635, size = 0.95}, next = {x = 460, y = 690}}"),
        ("ecfn", "{radar = {x = 690, y = 790}, next = {x = 40, y = 678}}"),
        ("shoko", "{radar = {x = 800, y = 562, size = 0.96}, next = {x = 230, y = 605}, result = {x = 1345, y = 60, size = 0.7}}"),
        ("brook", "{radar = {x = 1580, y = 665}, next = {x = 1590, y = 230}, result = {x = 1640, y = 326, size = 0.62}}"),
        ("flatz", "{next = {x = 1550, y = 20}}"),
        ("fezike", "{radar = {x = 740, y = 305}, next = {x = 30, y = 360}}"),
        ("hij_simple", "{radar = {x = 600, y = 792, size = 0.83}, next = {x = 60, y = 820}, result = {x = 1640, y = 70, size = 0.6}}"),
        ("social", SOCIAL),
        ("my_beatoraja_skin", SOCIAL),
        ("dozer", "{result = {x = 1480, y = 150}}"),
        ("milliondollar", "{result = {x = 1450, y = 625, size = 0.72}}"),
        ("wmii", "{result = {x = 990, y = 190}}"),
    ]
    .iter()
    .find(|(key, _)| name.contains(key))
    .map_or("{}", |(_, spots)| spots)
}

const SOCIAL: &str = "{radar = {x = 790, y = 150}, next = {x = 780, y = 420}, result = {x = 815, y = 250, size = 0.72}}";

/// 元の入口の中身を包んで、部品を足す入口にする
fn entry(path: &Path, root: &Path, name: &str) -> Result<Option<(String, String)>, String> {
    let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let home = quote(&format!("skin/{PREFIX}{name}/{HOME}/"));
    let slash = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_string() + "/";
    let here = path.parent().and_then(|p| p.strip_prefix(root).ok()).filter(|p| !p.as_os_str().is_empty()).map(slash).unwrap_or_default();
    let (file, body) = match extension(path).as_str() {
        "luaskin" => {
            // BMZ が読めない文字のスキンは、元から動かない
            let Ok(text) = fs::read_to_string(path) else { return Ok(None) };
            (file, text.trim_start_matches('\u{feff}').to_string())
        }
        "json" if json_kind(path).is_some_and(wanted) => {
            let mut data = String::new();
            lua(&include(read_json(path)?, path.parent().unwrap_or(root), root, 0)?, &mut data);
            (format!("{file}.luaskin"), format!("return jiriki.json({data})"))
        }
        _ => return Ok(None),
    };
    let open = format!("local jiriki = dofile({home} .. \"parts.lua\") jiriki.links({}, {})", quote(&slash(root)), quote(&here));
    Ok(Some((file, format!("{open} local function jiriki_original(...) {body}\nend\nreturn jiriki.add((jiriki_original(...)), {home}, {})\n", spots(name)))))
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// フォルダのリンク。作れない場所では、中身を写す
fn link(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        let same = || fs::canonicalize(to).ok().zip(fs::canonicalize(from).ok()).is_some_and(|(a, b)| a == b);
        let _ = std::process::Command::new("cmd").raw_arg(format!("/d /c mklink /J \"{}\" \"{}\"", to.display(), from.display())).creation_flags(NO_WINDOW).output();
        if same() {
            return Ok(());
        }
        if is_link(to) {
            fs::remove_dir(to)?;
        }
    }
    embed::copy(from, to)
}

/// from と同じ形のフォルダを作る。入口のあるフォルダだけを本物にし、ほかはリンクにする
fn mirror(from: &Path, to: &Path, root: &Path, name: &str) -> Result<(), String> {
    let bad = |e: io::Error| format!("スキンを作れませんでした: {e}");
    // 前に作ったリンクの先は、元のスキン。書く前に必ず外す
    if is_link(to) {
        fs::remove_dir(to).map_err(bad)?;
    }
    fs::create_dir_all(to).map_err(bad)?;
    for path in children(from) {
        let target = to.join(path.file_name().unwrap_or_default());
        if path.is_dir() {
            if holds_entry(&path, 0) {
                mirror(&path, &target, root, name)?;
            } else {
                link(&path, &target).map_err(bad)?;
            }
        } else if let Some((file, text)) = entry(&path, root, name)? {
            fs::write(to.join(file), text).map_err(bad)?;
        } else if !is_entry(&path) {
            fs::copy(&path, &target).map_err(bad)?;
        }
    }
    Ok(())
}

fn build(from: &Path, to: &Path, name: &str, font: Option<PathBuf>) -> Result<(), String> {
    let mut has = Has::default();
    look(from, 0, &mut has);
    if !has.select && !has.result {
        return Err("このスキンには、組み込める選曲画面やリザルトがありません。「ゲーム画面に重ねる表示」を使ってください。".into());
    }
    // もうあれば上から新しくする。初めてなら、途中で止まった半端なスキンを見せない
    let work = if to.join(HOME).join("parts.lua").is_file() { to.to_path_buf() } else { to.with_file_name(format!("{PREFIX}{name}.new")) };
    mirror(from, &work, from, name)?;
    let write = || -> io::Result<()> {
        let home = work.join(HOME);
        for dir in ["data", "result", "next"] {
            fs::create_dir_all(home.join(dir))?;
        }
        fs::write(home.join("parts.lua"), PARTS)?;
        for (file, bytes) in embed::PARTS {
            if let Some(file) = file.strip_prefix("result/jiriki/") {
                fs::write(home.join("result").join(file), bytes)?;
                if file == "board.lua" {
                    fs::write(home.join(file), bytes)?;
                }
            } else if file.ends_with("jiriki_next/panel.png") {
                fs::write(home.join("next/panel.png"), bytes)?;
            }
        }
        if let Some(font) = &font {
            fs::copy(font, home.join("font.ttf"))?;
        }
        if work != to {
            fs::rename(&work, to)?;
        }
        Ok(())
    };
    write().map_err(|e| format!("スキンを作れませんでした: {e}"))
}

pub fn install(data_dir: &Path, name: &str) -> Result<(), String> {
    // 一覧にない名前は受け付けない。フォルダの外を指す名前も、ここで落ちる
    if !list(data_dir).iter().any(|s| s["name"] == name) {
        return Err("スキンが見つかりません。画面を開き直してください。".into());
    }
    let from = find(data_dir, name).ok_or("スキンが見つかりません")?;
    if name == embed::FROM && embed::build(&from, &data_dir.join("skins").join(embed::NAME)).is_ok() {
        return Ok(());
    }
    let font = find(data_dir, embed::FROM).map(|p| p.join(embed::FONT)).filter(|p| p.is_file());
    build(&from, &data_dir.join("skins").join(format!("{PREFIX}{name}")), name, font)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, name: &str, text: &str) {
        fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
        fs::write(root.join(name), text).unwrap();
    }

    fn all(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out: Vec<_> = children(dir).flat_map(|p| if p.is_dir() { all(&p) } else { vec![(p.clone(), fs::read(&p).unwrap())] }).collect();
        out.sort();
        out
    }

    #[test]
    fn any_skin_gets_the_parts_and_the_original_stays() {
        let root = crate::bmz::tests::temp_dir("anyskin");
        let data = root.join("data");
        let skin = data.join("skins/My Skin & 日本");
        put(&skin, "select.luaskin", "\u{feff}return require(\"main\").load() -- 終わり");
        put(&skin, "main.lua", "return {type = 5}");
        put(&skin, "parts/deep/a.png", "絵");
        put(&skin, "result/result.json", "{ // 注釈\n\"type\": 7, \"text\": [{\"include\": \"t.json\"} {\"id\": \"b\\\"\"},], }");
        put(&skin, "result/t.json", "[{\"if\": [920], \"value\": {\"id\": 1.5, \"y\": 00, \"x\": 007, \"w\": 0.5}},]");
        put(&skin, "result/font/f.ttf", "字");
        put(&skin, "play/play.json", "{\"type\": 0}");
        put(&data.join("skins"), "Only Play/play.luaskin", "return {type = 0, w = 57}");
        put(&data.join("skins"), "Old/select.lr2skin", "#INFORMATION,5,x,y");
        put(&data.join("skins"), "Name/result.luaskin", "return header(kind)");
        put(&data.join("skins"), "Name/skinselect.luaskin", "return header(kind)");
        assert!(list(&data).iter().any(|s| s["name"] == "Name" && s["select"] == false && s["result"] == true));
        put(&data.join("skins"), "mz-select-jiriki/load.lua", "x");
        let before = all(&skin);
        let names = |l: Vec<Value>| l.iter().map(|s| format!("{}{}{}{}", s["name"], s["select"], s["lr2"], s["made"])).collect::<Vec<_>>();
        let here = |l: Vec<Value>| names(l).into_iter().filter(|n| n.contains("Only") || n.contains("Old") || n.contains("My") || n.contains("jiriki")).collect::<Vec<_>>();
        assert_eq!(here(list(&data)), ["\"My Skin & 日本\"truefalsefalse", "\"Old\"falsetruefalse"]);

        // 2回目は、書いてある値を残して、上から新しくする
        let made = data.join("skins/jiriki-My Skin & 日本");
        for round in 0..2 {
            install(&data, "My Skin & 日本").unwrap();
            assert!(is_link(&made.join("parts")) && !is_link(&made.join("result")) && is_link(&made.join("result/font")));
            assert_eq!(fs::read_to_string(made.join("parts/deep/a.png")).unwrap(), "絵");
            let select = fs::read_to_string(made.join("select.luaskin")).unwrap();
            assert!(select.contains("data/skins/My Skin & 日本/\", \"\") local function jiriki_original(...) return require(\"main\").load() -- 終わり\nend\nreturn jiriki.add("), "{select}");
            let result = fs::read_to_string(made.join("result/result.json.luaskin")).unwrap();
            assert!(result.contains("日本/\", \"result/\")") && result.contains("[\"value\"]={[\"id\"]=1.5,[\"y\"]=0,[\"x\"]=7,[\"w\"]=0.5,}") && result.contains("[\"id\"]=\"b\\\"\""), "{result}");
            assert!(!made.join("play/play.json").exists() && !made.join("result/result.json").exists());
            put(&made, "jiriki/data/next.txt", "値");
            assert_eq!(all(&skin), before, "{round}");
        }
        assert_eq!(fs::read_to_string(made.join("jiriki/data/next.txt")).unwrap(), "値");
        assert_eq!(crate::skin::places(&data, &["x"]), [made.join("jiriki/data")]);

        // リンクだった所に入口が増えても、リンクの先には書かない
        put(&skin, "parts/new.luaskin", "return {type = 7}");
        let before = all(&skin);
        install(&data, "My Skin & 日本").unwrap();
        assert!(!is_link(&made.join("parts")) && made.join("parts/new.luaskin").is_file());
        assert_eq!(all(&skin), before);

        // 作った版を消しても、元のスキンは残る
        fs::remove_dir_all(&made).unwrap();
        assert_eq!(all(&skin), before);
        assert!(install(&data, "../data").is_err() && install(&data, "Old").is_err());
    }
}
