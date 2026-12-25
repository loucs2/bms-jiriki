-- 地力ノートのおすすめ曲。左下の、キャラの上の空いた所に3曲出す。中身は地力ノートが data フォルダに書く
local parts = {}
local OP_OFF = get_property_op()
local OP_ON = get_property_op()
local TIMER = get_customTimer_id()
local NAME = "おすすめ曲を表示する(地力ノート)"
local HERE = "customize/advanced/jiriki_next/"

parts.property = {
	{name = NAME, item = {{name = "OFF", op = OP_OFF}, {name = "ON", op = OP_ON}}, def = "ON"}
}

local function load()
	if skin_config.option[NAME] ~= OP_ON then return parts end
	parts.source = {{id = "jiriki_next_src", path = HERE .. "panel.png"}}
	parts.image = {{id = "jiriki_next_panel", src = "jiriki_next_src", x = 0, y = 0, w = -1, h = -1}}
	parts.text, parts.destination = {}, {}
	local board = dofile("skin/m_select/" .. HERE .. "board.lua").new("skin/m_select/" .. HERE .. "data/next.txt", parts, 10, 616, "font-default-commonparts-mgenplus-1c-bold")
	parts.customTimers = {{id = TIMER, timer = board.look}}

	board.place("jiriki_next_panel", 0, 0, 312, 141, board.shown)
	board.text("head", 22, 13, 150, 13, "m")
	board.text("left", 306, 13, 134, 13, "mg", 2)
	for i = 1, 3 do
		local y = 45 + (i - 1) * 35
		board.text("song" .. i .. "_title", 22, y, 210, 18, "w")
		board.text("song" .. i .. "_level", 306, y, 68, 18, "y", 2)
	end
	board.text("note", 22, 115, 284, 16, "g")
	return parts
end

return {parts = parts, load = load}
