-- どのスキンの選曲画面・リザルトにも足せる、地力ノートの部品。元のスキンの表に、あとから書き足す
-- 部品は、高さ1080の画面の左上に置く形で作り、選んだ場所と大きさに合わせて動かす
local M = {}
local TAG = " + 地力ノート"
local AUTO = "おまかせ"
local SPOTS = {AUTO, "出さない", "左上", "右上", "左下", "右下", "左の真ん中", "右の真ん中", "上の真ん中", "下の真ん中"}
local AT = {{0, 0}, {2, 0}, {0, 2}, {2, 2}, {0, 1}, {2, 1}, {1, 0}, {1, 2}}	-- 左・真ん中・右、上・真ん中・下
local SIZE = "地力ノート: 大きさ"
local SIZES = {{"大きい", 1.25}, {"ふつう", 1}, {"小さい", 0.8}, {"とても小さい", 0.6}}
local OP = 19001	-- スキンの項目の番号。よく使われる900番台を避ける

local function radar(p, home, tool, new_timer)
	local look, song = tool.song(home .. "data/")
	local function shown() return song() ~= nil end
	table.insert(p.customTimers, {id = new_timer(), timer = look})
	tool.radar(p, new_timer, home .. "result/", 165, 1080 - 128, 72, {}, song, shown)
	tool.names(p, "jiriki_font", 165, 1080 - 128, 86, 15, song, shown)
	tool.kind(p, "jiriki_font", 4, 1080 - 14, 160, 19, {}, song, shown)
end

local PARTS = {
	[5] = {
		{key = "radar", name = "レーダー", w = 330, h = 230, offset = 197, build = radar},
		{key = "next", name = "おすすめ曲", w = 312, h = 141, offset = 198, build = function(p, home, tool, new_timer)
			tool.next(p, home .. "data/next.txt", home .. "next/panel.png", 0, 0, "jiriki_font", new_timer())
		end},
	},
	[7] = {
		{key = "result", name = "リザルトの詳細", w = 420, h = 562, offset = 199, build = function(p, home, tool, new_timer)
			dofile(home .. "result/parts.lua").build(p, home .. "result/", home .. "data/result.txt", 0, 0, new_timer)
		end},
	},
}

local function round(n) return math.floor(n + 0.5) end

-- 作った部品を、選んだ場所と大きさに合わせて、元のスキンに足す
local function join(skin, p, part, spot, size)
	local W, H = skin.w or 1280, skin.h or 720
	local k, gap = H / 1080 * size * (spot.size or 1), H / 108
	local w, h = part.w * k, part.h * k
	local left = spot.x and spot.x * H / 1080 or ({[0] = gap, (W - w) / 2, W - w - gap})[spot[1]]
	local top = spot.x and H - spot.y * H / 1080 or ({[0] = H - gap, (H + h) / 2, h + gap})[spot[2]]
	for _, t in ipairs(p.text) do
		t.size = math.max(round(t.size * k), 1)
		t.outlineWidth = math.max(t.outlineWidth * k, 1)
	end
	for _, d in ipairs(p.destination) do
		d.offset = part.offset
		if skin.type == 5 then	-- オプションの画面を開いている間は、じゃまをしない
			local ops = {-21, -22, -23}
			for _, op in ipairs(d.op or {}) do table.insert(ops, op) end
			d.op = ops
		end
		for _, f in ipairs(d.dst) do
			f.x, f.y = round(left + f.x * k), round(top - (1080 - f.y) * k)
			f.w, f.h = round(f.w * k), round(f.h * k)
		end
	end
	for name, list in pairs(p) do
		skin[name] = skin[name] or {}
		for _, item in ipairs(list) do table.insert(skin[name], item) end
	end
end

-- BMZ は、スキンが開くファイルにだけは、フォルダのリンクの先を認めない。開けなければ、元のスキンの場所で開き直す
-- root は元のスキンのフォルダ、here はその中の、入口のあるフォルダ
function M.links(root, here)
	local open, lines = io.open, io.lines
	local function real(path)
		path = string.gsub(path, "\\", "/")
		if string.find(path, "^%a:") or string.find(path, "^/") then return path end
		local inner = string.match(path, "^skin/[^/]+/(.+)$")
		return inner and root .. inner or root .. here .. path
	end
	function io.open(path, mode)
		local f = open(path, mode)
		if f or string.find(mode or "r", "^[wa]") then return f end
		return open(real(path), mode)
	end
	function io.lines(path)
		local f = open(path, "r")
		if f then f:close() end
		return lines(f and path or real(path))
	end
end

-- home は部品のフォルダ、auto は「おまかせ」の場所 (高さ1080の画面の左上から測る)。知らないスキンでは四隅から選ぶ
local CORNERS = {radar = AT[4], next = AT[3], result = AT[6]}
function M.add(skin, home, auto)
	if type(skin) ~= "table" then return skin end
	skin.type = tonumber(skin.type)
	local parts = PARTS[skin.type]
	-- ほかの画面は元のスキンのまま使う。エラーにすると、BMZ の一覧に2つ並ばない
	if not parts then error("地力ノートの部品を足す画面ではありません") end
	skin.name = tostring(skin.name or "") .. TAG

	skin.property, skin.offset = skin.property or {}, skin.offset or {}
	local op = OP
	local function property(name, names)
		local item, first = {}, op
		for _, n in ipairs(names) do
			table.insert(item, {name = n, op = op})
			op = op + 1
		end
		table.insert(skin.property, {name = name, item = item, def = names.def})
		return skin_config and (tonumber(skin_config.option[name]) or first) - first + 1
	end
	local chosen = {}
	for i, part in ipairs(parts) do
		chosen[i] = property("地力ノート: " .. part.name, SPOTS)
		table.insert(skin.offset, {name = "地力ノート: " .. part.name .. "の位置の微調整", id = part.offset, x = true, y = true})
	end
	local names = {def = "ふつう"}
	for i, s in ipairs(SIZES) do names[i] = s[1] end
	local size = property(SIZE, names)
	if not skin_config then return skin end

	-- 部品でつまずいても、元のスキンは出す
	local ok, why = pcall(function()
		main_state = main_state or require("main_state")
		local tool = dofile(home .. "board.lua")
		local timer, ready = 19000, {}
		local function new_timer() timer = timer + 1 return timer end
		for i, part in ipairs(parts) do
			local spot = chosen[i] == 1 and (auto[part.key] or CORNERS[part.key]) or AT[chosen[i] - 2]
			if spot then
				local p = {source = {}, font = {}, image = {}, text = {}, destination = {}, customTimers = {}}
				part.build(p, home, tool, new_timer)
				table.insert(ready, {p, part, spot})
			end
		end
		if #ready > 0 then skin.font = skin.font or {} table.insert(skin.font, {id = "jiriki_font", path = home .. "font.ttf"}) end
		for _, r in ipairs(ready) do join(skin, r[1], r[2], r[3], SIZES[size][2]) end
	end)
	if not ok then print("地力ノート: " .. tostring(why)) end
	return skin
end

-- JSON の形のスキン。選んだ項目に合わない部分 (if) を外す
function M.json(data)
	local on = {}
	for _, p in ipairs(data.property or {}) do
		local op = skin_config and skin_config.option[p.name]
		for i, item in ipairs(op and {} or p.item or {}) do
			if i == 1 or item.name == p.def then op = item.op end
		end
		if op then on[tonumber(op)] = true end
	end
	local function one(op) return type(op) == "number" and (op >= 0 and on[op] or op < 0 and not on[-op]) or false end
	local function test(cond)
		if type(cond) ~= "table" then return one(cond) end
		for _, c in ipairs(cond) do
			local hit = type(c) ~= "table" and one(c)
			for _, o in ipairs(type(c) == "table" and c or {}) do hit = hit or one(o) end
			if not hit then return false end
		end
		return true
	end
	local function expand(v)
		if type(v) ~= "table" then return v end
		if v["if"] ~= nil and v.value ~= nil then
			if test(v["if"]) then return expand(v.value) end
			return nil
		end
		local out = {}
		for key, item in pairs(v[1] == nil and v or {}) do out[key] = expand(item) end
		for _, item in ipairs(v) do
			if type(item) == "table" and item["if"] ~= nil and (item.value ~= nil or item.values ~= nil) then
				if test(item["if"]) then
					if item.value ~= nil then table.insert(out, expand(item.value)) end
					for _, more in ipairs(expand(item.values) or {}) do table.insert(out, more) end
				end
			else
				table.insert(out, expand(item))
			end
		end
		return out
	end
	return expand(data)
end

return M
