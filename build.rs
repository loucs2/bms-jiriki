//! exe にアイコンと版の情報を入れる
fn main() {
    println!("cargo:rerun-if-changed=src/app.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("src/app.ico").set("ProductName", "BMS地力ノート").set("FileDescription", "BMS地力ノート");
        res.compile().expect("アイコンを入れられませんでした");
    }
}
