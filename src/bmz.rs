//! BMZ のフォルダを探し、記録ファイルを「読むだけ」で複製する。
//!
//! BMZ の DB を SQLite で直接開くと、読み取り専用でも補助ファイル (-shm / -wal) が
//! BMZ 側のフォルダに作られることがある。そこで、普通のファイルとして読み、
//! ツール側のフォルダに置いた複製だけを SQLite で開く。
//! network.db とログイン情報 (ir フォルダ、profile.toml) は一切開かない。

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, PartialEq)]
pub struct BmzPaths {
    pub library_db: PathBuf,
    pub score_db: PathBuf,
    pub profile: String,
}

/// BMZ 本体のフォルダの候補。移転に備えて毎回すべて調べる
pub fn program_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    // このツールを BMZ と同じフォルダに置いたとき
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)) {
        out.push(dir);
    }
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let root = winreg::RegKey::predef(hive);
            let key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\D519C28F-4D6B-4E80-B38A-83DFBD0E7C15_is1";
            if let Ok(dir) = root.open_subkey(key).and_then(|k| k.get_value::<String, _>("InstallLocation")) {
                out.push(PathBuf::from(dir));
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        out.push(PathBuf::from(local).join("Programs").join("BMZ Player"));
    }
    out
}

/// BMZ のデータフォルダの候補
fn candidate_dirs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = program_dirs().iter().map(|d| d.join("data")).collect();
    if let Some(roaming) = std::env::var_os("APPDATA") {
        out.push(PathBuf::from(roaming).join("BMZ Player"));
    }
    out
}

fn is_data_dir(dir: &Path) -> bool {
    dir.join("library.db").is_file() && dir.join("profiles").is_dir()
}

/// config.toml の先頭 (最初の [ ] より前) にある、1つの項目の値。ほかの行は使わない
fn config_value(data_dir: &Path, name: &str) -> Option<String> {
    let file = File::open(data_dir.join("config.toml")).ok()?;
    for line in BufReader::new(file).lines() {
        let line = line.ok()?;
        let line = line.trim();
        if line.starts_with('[') {
            return None;
        }
        if let Some(value) = line.strip_prefix(name).and_then(|v| v.trim_start().strip_prefix('=')) {
            return Some(value.trim().to_string());
        }
    }
    None
}

/// 使用中のプロフィール名
fn active_profile(data_dir: &Path) -> Option<String> {
    config_value(data_dir, "active_profile")?.split('"').nth(1).map(str::to_string)
}

/// BMZ が、選んでいる曲を外に知らせる設定になっているか。書いていなければ、BMZ の初期設定と同じ OFF とみなす
pub fn helper_enabled(paths: &BmzPaths) -> Option<bool> {
    let dir = paths.library_db.parent().filter(|d| d.join("config.toml").is_file())?;
    Some(config_value(dir, "oraja_helper_enabled").is_some_and(|v| v.split('#').next().unwrap_or("").trim() == "true"))
}

fn valid_profile(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn newest_write(paths: &BmzPaths) -> SystemTime {
    [with_suffix(&paths.score_db, "-wal"), paths.score_db.clone()]
        .iter()
        .filter_map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .max()
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

fn resolve_in(data_dir: &Path, profile: &str) -> Result<BmzPaths, String> {
    let name = if profile.is_empty() {
        active_profile(data_dir).ok_or_else(|| {
            "BMZで使用中のプロフィール名が分かりません。設定でプロフィール名を入力してください。".to_string()
        })?
    } else {
        profile.to_string()
    };
    if !valid_profile(&name) {
        return Err(format!("プロフィール名「{name}」は使えません。"));
    }
    let score_db = data_dir.join("profiles").join(&name).join("score.db");
    if !score_db.is_file() {
        return Err(format!(
            "プロフィール「{name}」の記録ファイルがありません: {}",
            score_db.display()
        ));
    }
    Ok(BmzPaths { library_db: data_dir.join("library.db"), score_db, profile: name })
}

pub fn locate(data_dir: &str, profile: &str) -> Result<BmzPaths, String> {
    if !data_dir.is_empty() {
        let dir = PathBuf::from(data_dir);
        if !is_data_dir(&dir) {
            return Err(format!("{} にBMZのデータ (library.db と profiles) がありません。", dir.display()));
        }
        return resolve_in(&dir, profile);
    }
    let mut last_error = None;
    let mut found: Vec<BmzPaths> = Vec::new();
    for dir in candidate_dirs().into_iter().filter(|d| is_data_dir(d)) {
        match resolve_in(&dir, profile) {
            Ok(paths) => found.push(paths),
            Err(e) => last_error = Some(e),
        }
    }
    // 複数あれば、最後に遊んだ方を使う
    found.into_iter().max_by_key(newest_write).ok_or_else(|| {
        last_error.unwrap_or_else(|| {
            "BMZ Playerのデータが見つかりません。BMZをまだ使っていないときは、BMZを開いて曲を読み込み、1曲遊んでください。使っているときは、このツールのexeをbmz-player.exeと同じフォルダに置くか、設定でデータフォルダの場所を入力してください。".to_string()
        })
    })
}

pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// 変化に気付くための軽い目印。数百バイトしか読まないので、プレイ中でも負担にならない
pub fn signature(db: &Path) -> Vec<u8> {
    let mut out = Vec::with_capacity(320);
    // -shm の先頭 48 バイトには、書き込みのたびに増える番号が入っている
    for (suffix, head) in [("", 100usize), ("-wal", 32), ("-shm", 48)] {
        let Ok(file) = File::open(with_suffix(db, suffix)) else {
            out.push(0);
            continue;
        };
        out.push(1);
        if suffix != "-shm" {
            if let Ok(meta) = file.metadata() {
                out.extend(meta.len().to_le_bytes());
                if let Ok(d) = meta.modified().map(|t| t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default()) {
                    out.extend(d.as_nanos().to_le_bytes());
                }
            }
        }
        let _ = file.take(head as u64).read_to_end(&mut out);
    }
    out
}

fn read_or_empty(path: &Path) -> std::io::Result<Vec<u8>> {
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        other => other,
    }
}

fn same_as(path: &Path, expected: &[u8]) -> std::io::Result<bool> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut pos = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(pos == expected.len());
        }
        if expected.get(pos..pos + n) != Some(&buf[..n]) {
            return Ok(false);
        }
        pos += n;
    }
}

/// DB を複製する。書き込みの途中に当たったら、少し待って読み直す
pub fn snapshot(db: &Path, dest: &Path) -> Result<(), String> {
    let wal_path = with_suffix(db, "-wal");
    let fail = |e: std::io::Error| format!("{} を読めません: {e}", db.display());
    for attempt in 0..6 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(200));
        }
        let main = std::fs::read(db).map_err(fail)?;
        let wal = read_or_empty(&wal_path).map_err(fail)?;
        // 本体が2回とも同じで、追記ファイルも作り直されていなければ、ひとまとまりの正しい状態
        let mut wal_head = Vec::new();
        if let Ok(f) = File::open(&wal_path) {
            f.take(32).read_to_end(&mut wal_head).map_err(fail)?;
        }
        if !same_as(db, &main).map_err(fail)? || wal.get(..wal.len().min(32)) != Some(&wal_head[..]) {
            continue;
        }
        let write = || -> std::io::Result<()> {
            for suffix in ["-wal", "-shm"] {
                match std::fs::remove_file(with_suffix(dest, suffix)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
            std::fs::write(dest, &main)?;
            if !wal.is_empty() {
                std::fs::write(with_suffix(dest, "-wal"), &wal)?;
            }
            Ok(())
        };
        return write().map_err(|e| format!("作業用の複製を保存できません ({}): {e}", dest.display()));
    }
    Err("BMZが記録を書き込み中のため、読み取りを待っています。".to_string())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use rusqlite::Connection;

    pub fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bms-jiriki-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn listing(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut v: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap())
            .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap_or_default()))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn snapshot_sees_unflushed_rows_and_leaves_source_untouched() {
        let src = temp_dir("snap-src");
        let dst = temp_dir("snap-dst");
        let db = src.join("score.db");
        let game = Connection::open(&db).unwrap();
        game.pragma_update(None, "journal_mode", "WAL").unwrap();
        game.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1);").unwrap();
        // BMZ が開いたまま (まだ本体に書き戻していない) の状態を再現
        let count = |to: &Path| -> i64 {
            snapshot(&db, to).unwrap();
            Connection::open(to).unwrap().query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap()
        };
        let copy = dst.join("copy.db");
        assert_eq!(count(&copy), 1);
        let before = signature(&db);
        assert_eq!(before, signature(&db));
        game.execute("INSERT INTO t VALUES (2)", []).unwrap();
        assert_ne!(before, signature(&db), "書き込みに気付けない");
        assert_eq!(count(&copy), 2);
        // 書き戻しで追記ファイルが先頭から再利用されても気付ける
        game.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
        for i in 0..20 {
            let before = signature(&db);
            game.execute("INSERT INTO t VALUES (?1)", [i]).unwrap();
            assert_ne!(before, signature(&db), "{i}回目の書き込みに気付けない");
            if i % 5 == 0 {
                game.query_row("PRAGMA wal_checkpoint(RESTART)", [], |_| Ok(())).unwrap();
            }
        }
        assert_eq!(count(&copy), 22);
        drop(game);
        // 終了後 (補助ファイルなし) に読んでも、BMZ側のフォルダは1バイトも変わらない
        let before = listing(&src);
        assert_eq!(before.len(), 1);
        assert_eq!(count(&copy), 22);
        signature(&db);
        assert_eq!(before, listing(&src));
    }

    #[test]
    fn snapshot_is_consistent_while_the_game_keeps_writing() {
        let src = temp_dir("busy-src");
        let dst = temp_dir("busy-dst");
        let db = src.join("score.db");
        let game = Connection::open(&db).unwrap();
        game.pragma_update(None, "journal_mode", "WAL").unwrap();
        game.execute_batch("CREATE TABLE t(a INTEGER, b INTEGER, pad BLOB); PRAGMA wal_autocheckpoint=20;").unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let writer = std::thread::spawn(move || {
            let mut i = 0i64;
            while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                game.execute("INSERT INTO t VALUES (?1, ?1, randomblob(3000))", [i]).unwrap();
                i += 1;
                std::thread::sleep(Duration::from_millis(3));
            }
        });
        let copy = dst.join("copy.db");
        let mut ok = 0;
        for _ in 0..40 {
            if snapshot(&db, &copy).is_ok() {
                let c = Connection::open(&copy).unwrap();
                let check: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
                assert_eq!(check, "ok");
                let (n, max): (i64, Option<i64>) =
                    c.query_row("SELECT count(*), max(a) FROM t WHERE a = b", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
                assert_eq!(n, max.map_or(0, |m| m + 1), "途中が抜けた複製になっている");
                ok += 1;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        writer.join().unwrap();
        assert!(ok > 0);
    }

    #[test]
    fn profile_is_read_from_the_top_of_config_only() {
        let dir = temp_dir("config");
        std::fs::write(dir.join("config.toml"), "version = 1\nactive_profile = \"loucs\"\n[x]\n").unwrap();
        assert_eq!(active_profile(&dir).as_deref(), Some("loucs"));
        std::fs::write(dir.join("config.toml"), "version = 1\n[x]\nactive_profile = \"bad\"\n").unwrap();
        assert_eq!(active_profile(&dir), None);
        assert!(!valid_profile("../default"));
    }

    #[test]
    fn missing_folder_is_an_error_message_not_a_crash() {
        assert!(locate("Z:/no/such/folder", "").is_err());
    }
}
