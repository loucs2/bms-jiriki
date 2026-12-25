// ---- ノーツレーダーの絵 (ツールの画面と、BMZ に重ねる表示の両方で使う) ----
const AXES = ["NOTES", "PEAK", "SCRATCH", "SOF-LAN", "CHARGE", "CHORD"];
// 上の順に並べるための、もらった値の番号。並びは beatmania IIDX と同じで、radar.rs の SEAT と合わせる
const SEAT = [0, 2, 4, 5, 3, 1];
// いちばん外側の値。これを超えた分は外側で止め、数字で見せる
const RADAR_EDGE = 100;
// 項目の字の色。弐寺の字の色に近いもの。skin/board.lua と同じ
const TINTS = ["#ff96dc", "#ffb25c", "#ff7870", "#78d6ff", "#be9eff", "#bef060"];
// いちばん高い項目の名前。「NOTES譜面」のように出す。値がなければ空
const chartKind = values => { const v = SEAT.map(i => values[i]), top = Math.max(...v); return top > 0 ? AXES[v.indexOf(top)] + "譜面" : ""; };
// main: 色で塗る方 { name, values, mine }、line: 点線で重ねる方 (なくてもよい)、o: { w, h, r, digits }
function radarChart(main, line, o) {
  const seated = s => s && { ...s, values: SEAT.map(i => s.values[i]) };
  main = seated(main); line = seated(line);
  const make = (tag, props, text) => {
    const e = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [k, v] of Object.entries(props)) e.setAttribute(k, v);
    if (text !== undefined) e.textContent = text;
    return e;
  };
  const cx = o.w / 2, cy = o.h / 2, show = v => v.toFixed(o.digits);
  const at = (i, share) => { const a = Math.PI / 3 * i - Math.PI / 2; return [cx + Math.cos(a) * o.r * share, cy + Math.sin(a) * o.r * share]; };
  const shape = shares => shares.map((s, i) => at(i, s).map(n => n.toFixed(1)).join(",")).join(" ");
  const share = v => Math.max(0.015, Math.min(1, v / RADAR_EDGE));
  const talk = s => `${s.name}: ${AXES.map((n, i) => `${n} ${show(s.values[i])}`).join("、")}`;
  const svg = make("svg", { class: "radar", viewBox: `0 0 ${o.w} ${o.h}`, role: "img", "aria-label": [main, line].filter(Boolean).map(talk).join("。") });
  svg.append(make("polygon", { class: "back", points: shape(AXES.map(() => 1)) }));
  svg.append(make("polygon", { class: main.mine ? "fill mine" : "fill", points: shape(main.values.map(share)) }));
  for (let i = 0; i < 6; i++) { const [x, y] = at(i, 1); svg.append(make("line", { class: "web", x1: cx, y1: cy, x2: x, y2: y })); }
  if (line) svg.append(make("polygon", { class: "over", points: shape(line.values.map(share)) }));
  svg.append(make("polygon", { class: "edge", points: shape(AXES.map(() => 1)) }));
  AXES.forEach((name, i) => {
    const [x, y] = at(i, 1), side = i % 3 === 0 ? "middle" : i < 3 ? "start" : "end";
    const g = make("g", { "text-anchor": side });
    const value = make("tspan", { class: "v" }, show(main.values[i])), label = make("tspan", { class: "n", style: `--c:${TINTS[i]}` }, name);
    if (side === "middle") {
      const t = make("text", { x, y: i ? y + 15 : y - 6 });
      value.setAttribute("dx", 5);
      t.append(label, value); g.append(t);
    } else {
      const tx = x + (side === "start" ? 6 : -6);
      for (const [s, dy] of [[label, -3], [value, 12]]) { const t = make("text", { x: tx, y: y + dy }); t.append(s); g.append(t); }
    }
    g.append(make("title", {}, [main, line].filter(Boolean).map(s => `${s.name} ${name} ${s.values[i].toFixed(1)}`).join(" / ")));
    svg.append(g);
  });
  return svg;
}
