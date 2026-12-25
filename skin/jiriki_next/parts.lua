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
	parts.source, parts.image, parts.text, parts.destination, parts.customTimers = {}, {}, {}, {}, {}
	dofile("skin/m_select/" .. HERE .. "board.lua").next(parts, "skin/m_select/" .. HERE .. "data/next.txt", HERE .. "panel.png", 10, 616, "font-default-commonparts-mgenplus-1c-bold", TIMER)
	return parts
end

return {parts = parts, load = load}
