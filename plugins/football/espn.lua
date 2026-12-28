-- ESPN 网页比分板。月历和比赛日返回相同结构，按赛事代码和日期查询。
local json, ffi = require "island.json", require "ffi"
local teams = require("league").teams
local M = {}
local limit = 500

ffi.cdef [[
    int __stdcall SystemTimeToFileTime(const uint16_t *, uint64_t *);
]]

local function utc(date)
    -- 源时间为 UTC。交给系统校验日期，避免用当前本地偏移换算跨夏令时的比赛。
    local y, mo, d, h, m = date:match("^(%d%d%d%d)%-(%d%d)%-(%d%d)T(%d%d):(%d%d)Z$")
    if not y or tonumber(y) < 2000 or tonumber(y) > 2099 then return end
    local st = ffi.new("uint16_t[8]", tonumber(y), tonumber(mo), 0, tonumber(d), tonumber(h), tonumber(m), 0, 0)
    local ft = ffi.new("uint64_t[1]")
    if ffi.C.SystemTimeToFileTime(st, ft) ~= 0 then
        return tonumber(ft[0] / 10000000ULL) - 11644473600
    end
end

local special = {
    STATUS_POSTPONED = "postponed", STATUS_CANCELED = "cancelled", STATUS_CANCELLED = "cancelled",
    STATUS_ABANDONED = "cancelled", STATUS_SUSPENDED = "suspended", STATUS_DELAYED = "delayed",
    STATUS_HALFTIME = "half", STATUS_HALF_TIME = "half",
}

local function phase(status, timed)
    local t = status.type
    if special[t.name] then return special[t.name] end
    if t.state == "in" then return "live" end
    if t.state == "post" and t.completed == true then return "over" end
    -- 待定场次同样带一个占位时间，不能据此提醒。
    if t.name == "STATUS_SCHEDULED" and timed == true and t.detail ~= "TBD" then return "pre" end
    return "tbd"
end

local function minute(clock)
    if type(clock) ~= "string" then return end
    local normal, added = clock:match("^(%d%d?%d?)'%+(%d%d?)'$")
    if normal then return normal .. "+" .. added .. "′" end
    normal = clock:match("^(%d%d?%d?)'$")
    if normal then return normal .. "′" end
end

local function team(side)
    local id = side.team.id
    assert(type(id) == "string" and id:match("^%d+$") and #id <= 12)
    return id
end

-- 战绩和技术统计是可选字段，缺失或异常时仍保留赛程和比分。
local function record(side)
    local records = side.records
    if type(records) ~= "table" then return end
    for _, r in ipairs(records) do
        if type(r) == "table" and r.type == "total" and type(r.summary) == "string" then
            local w, d, l = r.summary:match("^(%d%d?)%-(%d%d?)%-(%d%d?)$")
            if w then
                local form = type(side.form) == "string" and side.form:match("^[WDL][WDL][WDL][WDL][WDL]$")
                return { wins = w, draws = d, losses = l, points = tostring(w * 3 + d), form = form }
            end
        end
    end
end

local function stats(side)
    local result = {}
    if type(side.statistics) ~= "table" then return result end
    for _, item in ipairs(side.statistics) do
        if type(item) == "table" and type(item.name) == "string" then
            local n = tonumber(item.displayValue)
            if n and n >= 0 and n <= 100 then
                if item.name == "possessionPct" then result[item.name] = ("%.1f%%"):format(n)
                elseif n % 1 == 0 then result[item.name] = tostring(n) end
            end
        end
    end
    return result
end

local function scorers(m, details)
    if type(details) ~= "table" then return end
    local goals = { [m.home] = {}, [m.away] = {} }
    for _, play in ipairs(details) do
        if type(play) == "table" and play.scoringPlay == true and type(play.team) == "table" then
            -- 乌龙球记在受益方，不能用进球队员的所属球队归类。
            local side = goals[play.team.id]
            local at = type(play.clock) == "table" and minute(play.clock.displayValue)
            local player = type(play.athletesInvolved) == "table" and play.athletesInvolved[1]
            local name = type(player) == "table" and player.shortName
            if side and at and type(name) == "string" and #name <= 80 and not name:find("%c") then
                local note = play.ownGoal and " (乌龙)" or play.penaltyKick and " (点)" or ""
                side[#side + 1] = name .. " " .. at .. note
            end
        end
    end
    m.homeGoals, m.awayGoals = table.concat(goals[m.home], " · "), table.concat(goals[m.away], " · ")
end

local rounds = {
    ["league-phase"] = "联赛阶段", ["league-stage"] = "联赛阶段", ["group-stage"] = "小组赛",
    ["qualifying-round"] = "资格赛", ["knockout-round-playoffs"] = "淘汰赛附加赛",
    ["knockout-phase-playoffs"] = "淘汰赛附加赛", ["playoffs"] = "附加赛",
    ["round-of-64"] = "64 强", ["round-of-32"] = "32 强", ["round-of-16"] = "1/8 决赛",
    quarterfinals = "1/4 决赛", semifinals = "半决赛", final = "决赛",
}
for i, n in ipairs({ "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth" }) do
    rounds[n .. "-round"] = "第 " .. i .. " 轮"
end

local function score(a, b)
    a, b = tostring(a), tostring(b)
    if a:match("^%d%d?$") and b:match("^%d%d?$") then return a .. " – " .. b end
end

local function event(league, e, now)
    local c = e.competitions[1]
    local home, away = c.competitors[1], c.competitors[2]
    if home.homeAway == "away" then home, away = away, home end
    assert(home.homeAway == "home" and away.homeAway == "away")
    assert(type(e.id) == "string" and e.id:match("^%d+$") and #e.id <= 16)
    local m = {
        id = league.code .. ":" .. e.id, code = league.code, at = assert(utc(e.date)), synced = now,
        home = team(home), away = team(away), phase = phase(e.status, c.timeValid),
        minute = minute(e.status.displayClock), period = e.status.period,
    }
    assert(m.home ~= m.away)
    if league.cup then
        m.round = rounds[e.season.slug]
        -- 单场超级杯的赛季标识是赛事名，四队制超级杯另有半决赛和决赛标识。
        if not m.round and (league.code:match("%.super_cup$") or league.code == "eng.charity") then m.round = "决赛" end
        if c.leg then m.leg = c.leg.value == 1 and "首回合" or "次回合" end
    end
    local venue = type(c.venue) == "table" and c.venue.fullName
    if type(venue) == "string" and #venue <= 120 and not venue:find("%c") then m.venue = venue end
    if m.phase == "live" or m.phase == "half" or m.phase == "over" or m.phase == "suspended" then
        m.score = score(home.score, away.score)
        if m.score then m.goals = tonumber(home.score) + tonumber(away.score) end
        if league.cup then
            -- 总比分、点球独立于本场进球，次回合胜者未必晋级。
            m.aggregate = score(home.aggregateScore, away.aggregateScore)
            m.penalties = score(home.shootoutScore, away.shootoutScore)
            if m.phase == "over" and m.round ~= "小组赛" and m.round ~= "联赛阶段" then
                m.advance = home.advance and m.home or away.advance and m.away or nil
                if not c.leg and not m.advance then
                    m.advance = home.winner and m.home or away.winner and m.away or nil
                end
            end
        end
        m.homeStats, m.awayStats = stats(home), stats(away)
        scorers(m, c.details)
    elseif not league.cup then
        m.homeRecord, m.awayRecord = record(home), record(away)
    end
    -- 升班马在更新译名表前也能正常显示、关注。
    for _, side in ipairs({ home, away }) do
        local id, abbr = side.team.id, side.team.abbreviation
        if not teams[id] and type(abbr) == "string" and abbr:match("^%w%w?%w?%w?$") then
            teams[id] = { abbr, abbr, league = league }
        end
        assert(teams[id])
        -- 部分杯赛队徽使用 GUID 路径，直接用比分板给出的 ESPN 图片地址。
        local logo = side.team.logo
        if type(logo) == "string" and logo:match("^https://a%.espncdn%.com/[%w/_%-]+%.png$") then
            teams[id].logo = logo
        end
    end
    return m
end

function M.url(league, period)
    return "https://site.api.espn.com/apis/site/v2/sports/soccer/" .. league.code
        .. "/scoreboard?dates=" .. period .. "&limit=" .. limit
end

function M.decode(league, reply, now)
    if not reply or reply.status ~= 200 then return end
    -- 一批数据必须整体有效。接口变动或响应截断时保留上次结果。
    local ok, games = pcall(function()
        local data = json.decode(reply.body)
        assert(data.leagues[1].slug == league.code and type(data.events) == "table")
        local result = {}
        for k, e in pairs(data.events) do
            assert(type(k) == "number" and k <= limit)
            local m = event(league, e, now)
            assert(not result[m.id])
            result[m.id] = m
        end
        return result
    end)
    if ok then return games end
end

return M
