-- 地力ノートが書いた文を読み、決まった場所に色を付けて並べる。選曲とリザルトで共通
-- 文のファイルは、1行に「場所の名前・色・文」がタブで区切って入っている
-- 色: ふつう・控えめ・良い・悪い・目立たせる
local COLORS = {w = {255, 255, 255}, m = {205, 210, 218}, g = {140, 205, 255}, r = {255, 128, 128}, y = {255, 226, 120}}
-- レーダーの項目。上から時計回り。色は弐寺の字の色に近いもの
local NAMES = {"NOTES", "PEAK", "SCRATCH", "SOF-LAN", "CHARGE", "CHORD"}
local TINTS = {{255, 150, 220}, {255, 178, 92}, {255, 120, 112}, {120, 214, 255}, {190, 158, 255}, {190, 240, 96}}
-- 塗りの色。弐寺と同じく難易度で変える: 決まっていない・BEGINNER・NORMAL・HYPER・ANOTHER・INSANE
local FILLS = {[150] = {236, 220, 48}, [151] = {92, 224, 130}, [152] = {84, 160, 255}, [153] = {236, 220, 48}, [154] = {255, 84, 84}, [155] = {196, 104, 255}}
local STEPS, EDGE = 26, 100	-- 絵の段の数と、いちばん外側の値
local EVERY = 250000		-- 読み直す間 (マイクロ秒)

local M = {}

-- 絵のコマを、時計で選ぶ。value はコマの番号 (0から) を返す
function M.frames(parts, new_timer, id, src, w, h, dx, dy, value)
	local timer = new_timer()
	table.insert(parts.customTimers, {id = timer, timer = function()
		return main_state.time() - ((value() or 0) * 1000 + 500) * 1000
	end})
	table.insert(parts.image, {id = id, src = src, x = 0, y = 0, w = w * dx, h = h * dy, divx = dx, divy = dy, timer = timer, cycle = dx * dy * 1000})
end

-- 文の中の6つの数を、弐寺と同じ、上から時計回りの並びにして返す
-- 書いてあるのは NOTES・CHORD・PEAK・CHARGE・SCRATCH・SOF-LAN の順
function M.six(text)
	local t = {}
	for n in string.gmatch(text or "", "%d+") do t[#t + 1] = tonumber(n) end
	return #t == 6 and {t[1], t[3], t[5], t[6], t[4], t[2]} or nil
end

-- レーダー。黒い六角形、値の形、線の順に重ねる。見た目は弐寺に合わせてある。(cx, cy) は画面の左下から測った中心、r は半径
function M.radar(parts, new_timer, here, cx, cy, r, op, values, shown)
	local k = r / 60
	for _, name in ipairs({"back", "song", "web"}) do
		table.insert(parts.source, {id = "jiriki_radar_" .. name, path = here .. name .. ".png"})
	end
	local function hexagon(name)
		table.insert(parts.image, {id = "jiriki_hex_" .. name, src = "jiriki_radar_" .. name, x = 0, y = 0, w = -1, h = -1})
		table.insert(parts.destination, {id = "jiriki_hex_" .. name, op = op, draw = shown, filter = 1, dst = {{x = cx - 63 * k, y = cy - 63 * k, w = 126 * k, h = 126 * k}}})
	end
	local function step(value)
		return math.floor(math.min(value, EDGE) * (STEPS - 1) / EDGE + 0.5)
	end
	hexagon("back")
	-- 形を6つに分け、隣り合う2項目の値に合う絵を、60度ずつ回して並べる
	for i = 1, 6 do
		local id = "jiriki_wedge" .. i
		M.frames(parts, new_timer, id, "jiriki_radar_song", 81, 93, STEPS, STEPS, function()
			local v = values()
			return v and step(v[i % 6 + 1]) * STEPS + step(v[i])
		end)
		for level, c in pairs(FILLS) do
			local ops = {level}
			for _, o in ipairs(op) do ops[#ops + 1] = o end
			table.insert(parts.destination, {id = id, op = ops, draw = function() return shown() and values() ~= nil end, filter = 1, center = 1,
				dst = {{x = cx, y = cy, w = 54 * k, h = 62 * k, angle = (7 - i) % 6 * 60, r = c[1], g = c[2], b = c[3], a = 200}}})
		end
	end
	hexagon("web")
end

-- どの項目がいちばん高い譜面か。「NOTES譜面」のように出す。(x, middle) は画面の左下から測った、左端と文字の高さの真ん中
function M.kind(parts, font, x, middle, w, size, op, values, shown)
	local big = math.floor(size * 1.2 + 0.5)
	for i, name in ipairs(NAMES) do
		local id = "jiriki_kind" .. i
		table.insert(parts.text, {id = id, font = font, size = big, align = 0, overflow = 1, outlineColor = "1C1E22EB", outlineWidth = 1.7, value = function() return name .. "譜面" end})
		local c = TINTS[i]
		table.insert(parts.destination, {id = id, op = op, filter = 1, draw = function()
			local v = values()
			if not v or not shown() or v[i] <= 0 then return false end
			for j = 1, 6 do
				if v[j] > v[i] or (v[j] == v[i] and j < i) then return false end
			end
			return true
		end, dst = {{x = x, y = middle - big / 2, w = w, h = big, r = c[1], g = c[2], b = c[3]}}})
	end
end

-- 6つの項目の名前と値。六角形の角の外側に置く。(cx, cy) は画面の左下から測った中心、r は字までの長さ
function M.names(parts, font, cx, cy, r, size, values, shown)
	local big = math.floor(size * 1.2 + 0.5)
	for i, name in ipairs(NAMES) do
		local id, c, turn = "jiriki_name" .. i, TINTS[i], (i - 1) * math.pi / 3
		local align = (i == 1 or i == 4) and 1 or i < 4 and 0 or 2
		table.insert(parts.text, {id = id, font = font, size = big, align = align, overflow = 1, outlineColor = "1C1E22EB", outlineWidth = 1.7, value = function()
			local v = values()
			return v and name .. " " .. v[i] or ""
		end})
		table.insert(parts.destination, {id = id, filter = 1, draw = shown, dst = {{x = cx + r * math.sin(turn), y = cy + r * math.cos(turn) - big / 2, w = 110, h = big, r = c[1], g = c[2], b = c[3]}}})
	end
end

-- 選んでいる曲のレーダーの値。曲が替わったときだけファイルを読む。毎フレーム呼ぶ物と、値を返す物を返す
function M.song(dir)
	local six, seen = nil, nil
	return function()
		local sha = main_state.text(1031) or ""
		if sha == seen then return end
		seen, six = sha, nil
		if #sha ~= 64 or string.find(sha, "[^0-9a-f]") then return end
		local f = io.open(dir .. string.sub(sha, 1, 2) .. ".txt", "r")
		if not f then return end
		local all = f:read("*a") or ""
		f:close()
		local _, at = string.find(all, sha .. " ", 1, true)
		if at then six = M.six(string.sub(all, at + 1, (string.find(all, "\n", at, true) or 0) - 1)) end
	end, function() return six end
end

-- おすすめの3曲
function M.next(parts, file, panel, left, top, font, timer)
	table.insert(parts.source, {id = "jiriki_next_src", path = panel})
	table.insert(parts.image, {id = "jiriki_next_panel", src = "jiriki_next_src", x = 0, y = 0, w = -1, h = -1})
	local board = M.new(file, parts, left, top, font)
	table.insert(parts.customTimers, {id = timer, timer = board.look})
	board.place("jiriki_next_panel", 0, 0, 312, 141, board.shown)
	board.text("head", 22, 13, 150, 13, "m")
	board.text("left", 306, 13, 134, 13, "mg", 2)
	for i = 1, 3 do
		local y = 45 + (i - 1) * 35
		board.text("song" .. i .. "_title", 22, y, 210, 18, "w")
		board.text("song" .. i .. "_level", 306, y, 68, 18, "y", 2)
	end
	board.text("note", 22, 115, 284, 16, "g")
end

function M.new(file, parts, left, top, font)
	local board = {lines = {}}
	local raw, at = nil, nil

	-- 毎フレーム呼ばれるが、読むのは1秒に4回まで。中身が同じなら何もしない
	function board.look()
		local now = main_state.time()
		if at and now >= at and now - at < EVERY then return end
		at = now
		-- 日付が変わったら、きのうの分は出さない
		local ends = board.lines["until"]
		if ends and os.time() >= tonumber(ends.text) then
			board.lines["until"], board.lines.today, board.lines.left, board.lines.gauge = nil, nil, nil, nil
		end
		local f = io.open(file, "r")
		if not f then return end
		local all = f:read("*a") or ""
		f:close()
		if all == raw then return end
		raw = all
		local lines = {}
		for key, tone, text in string.gmatch(all, "([%w_]+)\t(%w+)\t([^\n]*)\n") do
			lines[key] = {tone = tone, text = text}
		end
		board.lines = lines
	end

	function board.shown() return next(board.lines) ~= nil end

	-- 位置は、枠の左上から右と下へ測る
	function board.place(id, x, y, w, h, draw, color)
		local c = color or COLORS.w
		table.insert(parts.destination, {id = id, draw = draw, filter = 1, dst = {{x = left + x, y = 1080 - top - y - h, w = w, h = h, r = c[1], g = c[2], b = c[3]}}})
	end

	-- 文。middle は文字の高さの真ん中。色ごとに1つずつ置き、いまの色の分だけを出す。幅 w を少し超えた分は縮める
	function board.text(key, x, middle, w, size, tones, align)
		local id = "jiriki_text_" .. key
		-- この字は、同じ大きさの指定でも絵の中の字より小さく出るので、その分を大きくする
		local big = math.floor(size * 1.2 + 0.5)
		table.insert(parts.text, {id = id, font = font, size = big, align = align or 0, overflow = 1, outlineColor = "1C1E22EB", outlineWidth = size >= 17 and 2 or 1.7, value = function()
			local l = board.lines[key]
			return l and l.text or ""
		end})
		for tone in string.gmatch(tones, ".") do
			board.place(id, x, middle - big / 2, w, big, function()
				local l = board.lines[key]
				return l ~= nil and l.tone == tone and board.shown()
			end, COLORS[tone])
		end
	end

	-- 0から50の長さで表す棒
	function board.bar(key, new_timer, src, x, y, w, h)
		M.frames(parts, new_timer, "jiriki_bar_" .. key, src, w * 2, h * 2, 1, 51, function()
			local l = board.lines[key]
			return l and tonumber(l.text)
		end)
		board.place("jiriki_bar_" .. key, x, y, w, h, function() return board.lines[key] ~= nil and board.shown() end)
	end
	return board
end

return M
