-- 地力ノートの、リザルトの詳細。右側の空いた所に出す。中身は地力ノートが data フォルダに書く
local HERE = "jiriki/"
local ROOT = "skin/m_select/result/" .. HERE	-- プログラムは、スキン全体のフォルダから探される。文は、リザルトのフォルダから探される
local NAME = "地力ノートの詳細を表示する"
local LEFT, TOP = 1478, 132
local M = {name = NAME}

function M.property(op_off, op_on)
	return {name = NAME, item = {{name = "OFF", op = op_off}, {name = "ON", op = op_on}}, def = "ON"}
end

function M.add(skin)
	local tool = dofile(ROOT .. "board.lua")
	skin.customTimers = skin.customTimers or {}
	local last = 19000
	local function new_timer() last = last + 1 return last end
	table.insert(skin.font, {id = "jiriki_font", path = HERE .. "font.ttf"})
	for _, name in ipairs({"panel", "gauge", "miss"}) do
		table.insert(skin.source, {id = "jiriki_src_" .. name, path = HERE .. name .. ".png"})
	end
	table.insert(skin.image, {id = "jiriki_panel", src = "jiriki_src_panel", x = 0, y = 0, w = -1, h = -1})
	local board = tool.new(HERE .. "data/result.txt", skin, LEFT, TOP, "jiriki_font")
	table.insert(skin.customTimers, {id = new_timer(), timer = board.look})

	-- 書いてあるのが、いま出ている結果のものかを確かめる。曲とスコアが同じなら出す
	function board.shown()
		local l = board.lines["for"]
		return l ~= nil and l.tone == main_state.text(1031) and tonumber(l.text) == main_state.number(71)
	end

	board.place("jiriki_panel", 0, 0, 420, 562, board.shown)
	board.text("goal_head", 16, 18, 200, 15, "m")
	board.text("goal", 16, 50, 250, 26, "wmg")
	board.text("goal_note", 406, 52, 134, 16, "wmgr", 2)

	board.text("spot", 16, 127, 390, 17, "m")
	for i = 1, 3 do
		local y = 98 + i * 29
		board.text("spot" .. i .. "_at", 16, y, 56, 17, "w")
		board.text("spot" .. i .. "_what", 78, y, 154, 17, "w")
		board.bar("spot" .. i .. "_bar", new_timer, "jiriki_src_miss", 238, y - 6, 124, 12)
		board.text("spot" .. i .. "_n", 406, y, 40, 17, "w", 2)
	end
	board.text("advice", 16, 220, 390, 17, "y")

	local of, six = nil, nil
	local function values()
		local l = board.lines.radar_song
		if l ~= of then of, six = l, l and tool.six(l.text) end
		return six
	end
	tool.radar(skin, new_timer, HERE, LEFT + 144, 1080 - TOP - 342, 72, {}, values, function() return board.shown() end)
	tool.kind(skin, "jiriki_font", LEFT + 268, 1080 - TOP - 264, 138, 19, {}, values, function() return board.shown() end)
	board.text("up_head", 268, 298, 138, 15, "m")
	for i = 1, 3 do
		board.text("up" .. i, 268, 298 + i * 27, 86, 16, "wm")
		board.text("up" .. i .. "_by", 406, 298 + i * 27, 50, 16, "g", 2)
	end

	board.text("next_goal", 406, 460, 250, 15, "m", 2)
	board.text("next_title", 16, 489, 390, 22, "w")
	board.bar("gauge", new_timer, "jiriki_src_gauge", 15, 521, 392, 8)
	board.text("today", 16, 543, 200, 14, "w")
	board.text("left", 406, 543, 180, 14, "mg", 2)
end

return M
