-- 地力ノートのレーダー。「譜面傾向」の場所に、選んでいる曲のレーダーを出す。
-- 曲ごとの値は、BMS地力ノートが data フォルダに書く。値のない曲では、元の「譜面傾向」を出す。
local parts = {}

local OP_OFF = get_property_op()
local OP_ON = get_property_op()
local TIMER = get_customTimer_id()
local NAME = "レーダーを表示する(地力ノート)"

parts.property = {
	{name = NAME, item = {{name = "OFF", op = OP_OFF}, {name = "ON", op = OP_ON}}, def = "ON"}
}

local HERE = "customize/advanced/jiriki_radar/"
local DATA = "skin/m_select/" .. HERE .. "data/"
local X, Y = 663, 241
local tool = dofile("skin/m_select/" .. HERE .. "board.lua")

local song = nil			-- 6項目の値。上から時計回り
local seen = nil

local function read(name)
	local f = io.open(DATA .. name, "r")
	if not f then return "" end
	local all = f:read("*a")
	f:close()
	return all or ""
end

-- 曲が替わったときだけファイルを読む
local function look()
	local sha = main_state.text(1031) or ""
	if sha == seen then return end
	seen = sha
	song = nil
	if #sha ~= 64 or string.find(sha, "[^0-9a-f]") then return end
	local all = read(string.sub(sha, 1, 2) .. ".txt")
	local _, at = string.find(all, sha .. " ", 1, true)
	if at then
		song = tool.six(string.sub(all, at + 1, (string.find(all, "\n", at, true) or 0) - 1))
	end
end

local hide_chart

local function load()
	if skin_config.option[NAME] ~= OP_ON then return parts end

	parts.source = {
		{id = "jiriki_src_panel", path = HERE .. "panel.png"},
		{id = "jiriki_src_chart", path = "customize/advanced/default_chart/bg.png"},
		{id = "jiriki_src_num", path = "customize/advanced/default_chart/num.png"},
	}
	parts.image = {
		{id = "jiriki_panel", src = "jiriki_src_panel", x = 0, y = 0, w = -1, h = -1},
		{id = "jiriki_bar", src = "jiriki_src_chart", x = 0, y = 0, w = 8, h = 172},
		{id = "jiriki_counts", src = "jiriki_src_chart", x = 0, y = 172, w = 417, h = 52},
	}
	parts.customTimers = {{id = TIMER, timer = look}}
	parts.destination = {}

	local function shown() return song ~= nil end
	local function put(id, x, y, w, h, draw, more)
		local d = {id = id, op = {2}, draw = draw or shown, dst = {{x = X + x, y = Y + y, w = w, h = h}}}
		for k, v in pairs(more or {}) do d.dst[1][k] = v end
		d.filter = 1
		table.insert(parts.destination, d)
	end

	put("jiriki_bar", 0, 52, 8, 172)
	put("jiriki_counts", 0, 0, 417, 52)
	put("jiriki_panel", 0, 52, 417, 172)

	tool.radar(parts, get_customTimer_id, HERE, X + 138, Y + 136, 60, {2}, function() return song end, shown)

	-- 項目の値: 位置は、左寄せ0・右寄せ2
	parts.text = {}
	local places = {{147, 202, 0}, {197, 149, 0}, {197, 91, 0}, {147, 55, 0}, {80, 91, 2}, {80, 149, 2}}
	for i, p in ipairs(places) do
		table.insert(parts.text, {id = "jiriki_value" .. i, font = "font-default-commonparts-m_select1", size = 16, align = p[3], value = function()
			return song and tostring(song[i]) or ""
		end})
		put("jiriki_value" .. i, p[1], p[2], 60, 16)
	end
	tool.kind(parts, "font-default-commonparts-mgenplus-1c-bold", X + 276, Y + 202, 130, 15, {2}, function() return song end, shown)

	local function small(ref)
		return function() return tostring(math.max(main_state.number(ref), 0)) end
	end
	local rows = {
		function()
			local notes = math.max(main_state.number(74), 0)
			local more = math.max(main_state.number(368), 0) - 7.605 * notes / (0.01 * notes + 6.5)
			return (more < 0 and "-" or "+") .. math.floor(math.abs(more) + 0.5)
		end,
		small(364), small(360), small(362)
	}
	for i, value in ipairs(rows) do
		table.insert(parts.text, {id = "jiriki_row" .. i, font = "font-default-commonparts-m_select1", size = 16, align = 0, value = value})
		put("jiriki_row" .. i, 350, 52 + 172 - 56 - (i - 1) * 28 - 8, 66, 16)
	end

	parts.value = {}
	for i, x in ipairs({21, 105, 185, 265, 345}) do
		table.insert(parts.value, {id = "jiriki_count" .. i, src = "jiriki_src_num", x = 0, y = 0, w = 120, h = 16, divx = 10, align = 2, digit = 5, ref = 349 + i})
		put("jiriki_count" .. i, x, 8, 12, 16)
	end
	parts.jirikiAfter = hide_chart
	return parts
end

-- レーダーを出している間は、同じ場所の「譜面傾向」を隠す。全部の部品がそろってから load.lua が呼ぶ
hide_chart = function(skin)
	for _, d in ipairs(skin.destination) do
		if string.find(tostring(d.id), "^default_chart_") then
			d.draw = function() return song == nil end
		end
	end
end

return {parts = parts, load = load}
