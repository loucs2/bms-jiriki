# make-skin.sh <元の mz-select> <作る場所>
# 元は読むだけ。選曲画面とリザルトに要る分を写し、地力ノートの部品を足す。作る場所がもうあれば、足りない分と部品だけを新しくする
set -e; FROM=$1; TO=$2; HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$TO"
if [ ! -e "$TO/load.lua" ]; then
  cp -r "$FROM"/{customize,system,license,list.csv,readme.txt,music_select.luaskin} "$TO/"
fi
# 選曲
P="$TO/customize/advanced"; F="$FROM/customize/advanced"
mkdir -p "$P/jiriki_radar/data" "$P/jiriki_next/data"
cp "$HERE"/jiriki_radar/*.* "$HERE/board.lua" "$P/jiriki_radar/"; cp "$HERE"/jiriki_next/*.* "$HERE/board.lua" "$P/jiriki_next/"
[ -e "$P/jiriki_next/data/next.txt" ] || echo > "$P/jiriki_next/data/next.txt"
perl -0777 -pe 's{(default_chart/parts\.lua(\r?\n))}{$1jiriki_radar/parts.lua$2jiriki_next/parts.lua$2} or die "enable"' "$F/enable.txt" > "$P/enable.txt"
perl -0777 -pe 's{local skin_name = "m-select"}{local skin_name = "m-select + 地力ノート "} or die "name"; s{(\tif skin_config then sound = require)}{\tfor _, parts in ipairs(loaded_parts) do\n\t\tif parts.jirikiAfter then parts.jirikiAfter(skin) end\n\tend\n$1} or die "hook"' "$FROM/load.lua" > "$TO/load.lua"
# リザルト。コースのリザルトは変えないので写さない
R="$TO/result"
if [ ! -e "$R/result.luaskin" ]; then
  mkdir -p "$R"; cp -r "$FROM"/result/{customize,font,keys1p.png,keys2p.png,pop1p.png,scroll.png,shutter.png,system.png,result.luaskin} "$R/"
fi
mkdir -p "$R/jiriki/data"
cp "$HERE"/result/*.* "$HERE/board.lua" "$HERE"/jiriki_radar/{song,back,web}.png "$R/jiriki/"
cp "$F/default_commonparts/font/mgenplus-1c-bold.ttf" "$R/jiriki/font.ttf"
[ -e "$R/jiriki/data/result.txt" ] || echo > "$R/jiriki/data/result.txt"
# 背景は、いま使っている絵と同じものを最初の選択にする
perl -0777 -pe '
  s{name = "m-select-result\(lua\)"}{name = "m-select-result + 地力ノート (lua)"} or die "name";
  s{(\nlocal property = \{)}{\nlocal jiriki = dofile("skin/m_select/result/jiriki/parts.lua")\nop.JIRIKI_OFF, op.JIRIKI_ON = get_property_op(), get_property_op()\n$1\n\tjiriki.property(op.JIRIKI_OFF, op.JIRIKI_ON),} or die "property";
  s{(\n\t-- シャッター\r?\n)}{\n\tif header.type == 7 and skin_config.option[jiriki.name] == op.JIRIKI_ON then jiriki.add(skin) end\n$1} or die "add";
  my %d = (aaa => "sample1", aa => "sample2", a => "sample3", clear => "sample3", failed => "sample4");
  for my $k (keys %d) { s{(path = "customize/resultbg/$k/\*\.png")\}}{$1, def = "$d{$k}.png"\}} or die "bg $k" }
' "$FROM/result/resultmain.lua" > "$R/resultmain.lua"
diff <(tr -d '\r' < "$FROM/result/resultmain.lua") <(tr -d '\r' < "$R/resultmain.lua") || true
diff <(tr -d '\r' < "$FROM/load.lua") <(tr -d '\r' < "$TO/load.lua") || true
