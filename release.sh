# release.sh: 配布用の zip を作る (Git Bash)。使い方: sh release.sh [作業フォルダ]
# exe に、作った人のフォルダ名を残さない。Visual C++ の部品も中に入れ、ほかの PC でもそのまま動くようにする
set -e
cd "$(dirname "$0")"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
WORK=$(cygpath -m "${1:-target/release-zip}"); OUT="$WORK/bms-jiriki"
HERE=$(cygpath -aw .); CARGO=$(cygpath -aw "${CARGO_HOME:-$HOME/.cargo}"); BUILD=$(cygpath -aw "$WORK/build")
SEP=$(printf '\037')
export CARGO_ENCODED_RUSTFLAGS="-Ctarget-feature=+crt-static${SEP}--remap-path-prefix=$CARGO=cargo${SEP}--remap-path-prefix=$HERE=bms-jiriki${SEP}--remap-path-prefix=$BUILD=build${SEP}-Clink-arg=/PDBALTPATH:%_PDB%"
CARGO_TARGET_DIR="$WORK/build" cargo build --release --locked
EXE="$WORK/build/release/bms-jiriki.exe"
for NAME in "$(basename "$HOME")" "$(basename "$(cygpath -u "$USERPROFILE")")"; do
  if grep -aqiF "$NAME" "$EXE" || tr -d '\000' < "$EXE" | grep -aqiF "$NAME"; then echo "exe に $NAME が残っています" >&2; exit 1; fi
done
rm -rf "$OUT"; mkdir -p "$OUT"
cp "$EXE" LICENSE README.md "$OUT/"
# 中に入っている部品のライセンス
cargo tree --locked --prefix none -e normal --target x86_64-pc-windows-msvc -f '{p}|{l}|{r}' | sed 's/ (\*)$//' | sort -u | grep -v 'GPL-3.0-only' | while IFS='|' read -r NAME KIND URL; do
  DIR=$(ls -d "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$(echo "$NAME" | sed -E 's/^([^ ]+) v([^ ]+).*/\1-\2/')" | head -1)
  printf '\n==== %s (%s) %s\n' "$NAME" "$KIND" "$URL"
  find "$DIR" -maxdepth 1 -type f \( -iname 'licen*' -o -iname 'copying*' -o -iname 'notice*' -o -iname 'unlicense*' \) -exec cat {} +
done > "$OUT/THIRD-PARTY-LICENSES.txt"
ZIP="$WORK/bms-jiriki-$VERSION.zip"; rm -f "$ZIP"
/c/Windows/System32/tar.exe -a -c -f "$(cygpath -w "$ZIP")" -C "$(cygpath -w "$WORK")" bms-jiriki
sha256sum "$ZIP"
