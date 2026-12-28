--[[
==IslandPlugin==
@id          football
@name        足球比分
@description 中超、五大联赛及次级联赛、国内杯赛与洲际赛事。跨赛事跟队、单场加星，实时播报进球和赛果，可隐藏比分防剧透
@version     0.3.2
@author      NodeLane
@api         1
@min_host    0.4.15
@icon        football.store/icon.png
@tags        资讯 生活 足球 中超 英超 西甲 德甲 意甲 法甲 欧冠 亚冠 杯赛 赛程 比分 开球提醒 防剧透
==/IslandPlugin==

==Settings==
teams = { type = "tags", item_type = "string", unique = true, label = "关注球队", default = [] }
competitions = { type = "tags", item_type = "string", unique = true, label = "关注赛事", default = [] }
goal = { type = "toggle", label = "进球通知", default = true }
half = { type = "toggle", label = "半场通知", default = false }
final = { type = "toggle", label = "完场通知", default = true }

[league]
type = "select"
label = "默认赛事"
description = "未关注赛事时显示该赛事的全部比赛。"
default = "esp.1"
options = [
    { value = "chn.1", label = "中超" }, { value = "afc.champions", label = "亚冠精英联赛" }, { value = "afc.cup", label = "亚冠二级联赛" },
    { value = "uefa.champions", label = "欧冠" }, { value = "uefa.europa", label = "欧联" }, { value = "uefa.europa.conf", label = "欧协联" }, { value = "uefa.super_cup", label = "欧洲超级杯" },
    { value = "eng.1", label = "英超" }, { value = "eng.2", label = "英冠" }, { value = "eng.fa", label = "英格兰足总杯" }, { value = "eng.league_cup", label = "英格兰联赛杯" }, { value = "eng.charity", label = "社区盾" },
    { value = "esp.1", label = "西甲" }, { value = "esp.2", label = "西乙" }, { value = "esp.copa_del_rey", label = "西班牙国王杯" }, { value = "esp.super_cup", label = "西班牙超级杯" },
    { value = "ger.1", label = "德甲" }, { value = "ger.2", label = "德乙" }, { value = "ger.dfb_pokal", label = "德国杯" }, { value = "ger.super_cup", label = "德国超级杯" },
    { value = "ita.1", label = "意甲" }, { value = "ita.2", label = "意乙" }, { value = "ita.coppa_italia", label = "意大利杯" }, { value = "ita.super_cup", label = "意大利超级杯" },
    { value = "fra.1", label = "法甲" }, { value = "fra.2", label = "法乙" }, { value = "fra.coupe_de_france", label = "法国杯" }, { value = "fra.super_cup", label = "法国超级杯" },
    { value = "conmebol.libertadores", label = "南美解放者杯" }
]

[auto]
type = "select"
label = "自动预约开球"
description = "只影响开球提醒，可在赛程中单独取消。"
default = "off"
options = [{ value = "off", label = "关闭" }, { value = "teams", label = "关注球队" }, { value = "all", label = "默认赛事全部比赛" }]

[lead]
type = "number"
label = "开球前提醒"
description = "输入 0–1440 分钟，0 表示开球时提醒。"
default = 15
min = 0
max = 1440
step = 1
unit = "分钟"

[evening]
type = "toggle"
label = "凌晨场改在前一天提醒"
description = "合并次日 00:00–05:59 开球的预约，凌晨不再提醒。"
default = false

[evening_time]
type = "text"
label = "前一天提醒时间"
default = "21:00"
pattern = "^([01][0-9]|2[0-3]):[0-5][0-9]$"

[alert_duration]
type = "slider"
label = "通知停留时间"
description = "适用于横幅、强提醒。轻提示固定显示 1.5 秒。"
default = 8
min = 1
max = 30
step = 1
unit = "秒"

[hide]
type = "toggle"
label = "默认隐藏比分"
description = "每场比赛可单独隐藏或揭晓，完场后仍生效。"
default = false
==/Settings==

==Channels==
scores = { kind = "activity", label = "赛况", resident = "on_demand" }
kickoff = { kind = "alert", label = "开球提醒", level = "banner" }
change = { kind = "alert", label = "赛程变更", level = "banner" }
goal = { kind = "alert", label = "进球", level = "banner" }
half = { kind = "alert", label = "半场", level = "banner" }
final = { kind = "alert", label = "完场", level = "banner" }
==/Channels==
]]
local http, source = require "island.http", require "espn"
local leagues, model, view, store = require "league", require "model", require "view", require "store"
local records = store.load()
local s = {
    games = {}, rows = {}, settings = island.settings, feeds = {}, crests = {},
    records = records or {}, unreadable = not records, saveFailed = not records,
}
local actions = {}
local act, timer
for _, league in ipairs(leagues) do
    s.feeds[league.code] = { requests = {}, nextFull = 0, retry = 0, failures = 0 }
end
local lastTick = os.time()
s.now, s.code = lastTick, s.settings.league
s.feed = s.feeds[s.code]

-- 同一赛事只同步一次。浏览的赛事和预约也需要数据，但不自动开启赛况播报。
local function watched(now)
    local cfg, codes, cups = s.settings, {}, {}
    if #cfg.competitions == 0 or cfg.auto == "all" then codes[cfg.league] = true end
    for _, code in ipairs(cfg.competitions) do
        if s.feeds[code] then codes[code] = true end
    end
    if s.filter and s.filter ~= "mine" then codes[s.filter] = true end
    for _, id in ipairs(cfg.teams) do
        local team = leagues.teams[id]
        if team then
            local league = team.league
            codes[league.code], cups[league.group], cups[league.zone] = true, true, true
        end
    end
    for _, league in ipairs(leagues) do
        if league.cup and cups[league.group] then codes[league.code] = true end
    end
    for id, r in pairs(s.records) do
        if (r.book or r.star) and r.date >= now - 86400 then
            local code = id:match("^([^:]+):")
            if s.feeds[code] then codes[code] = true end
        end
    end
    return codes
end

local downloads = {}
local function decodeCrest(bytes)
    if not bytes or bytes:sub(1, 8) ~= "\137PNG\r\n\26\n" then return end
    local ok, image = pcall(island.ui.image_source, { bytes = bytes })
    if ok then return image end
end

-- 分页器会预排八页，只为正在看的这一页和顶部详情取图，同队跨赛事共用一份。
local function loadCrests()
    if not s.expanded or s.query or not s.current then
        s.crests = {}
        return
    end
    -- 其他赛事晚到时，宿主按页码保留当前页，不再跟随默认选中的比赛。
    s.page = s.page or s.ranges.selected
    local visible, changed = {}, false
    local function load(id)
        if visible[id] ~= nil then return end
        local image = s.crests[id]
        if image == nil then
            image = decodeCrest(store.crest(id))
            if image then changed = true end
        end
        visible[id] = image or false
        local url = leagues.teams[id].logo
        if image or not url or downloads[id] then return end
        downloads[id] = http.request_async({ url = url }, function(reply)
            downloads[id] = nil
            local badge = reply and reply.status == 200 and decodeCrest(reply.body)
            if not badge then return end
            store.saveCrest(id, reply.body)
            -- 翻页后晚到的队徽只写缓存，不打断当前赛程。
            if s.crests[id] ~= nil then
                s.crests[id] = badge
                act:set {}
            end
        end)
    end
    local function pair(m)
        load(m.home)
        load(m.away)
    end
    pair(s.current)
    local first, last = unpack(s.ranges[s.page])
    for i = first, last do pair(s.rows[i]) end
    s.crests = visible
    return changed
end

local function publish(notify)
    local alerts = model.update(s, os.time(), notify)
    s.ranges = view.paginate(s)
    if s.page then s.page = s.current and math.min(s.page, #s.ranges) end
    loadCrests()
    -- 汇总页显示最早的同步时刻；点击重试可同步所有相关赛事。
    s.feed = s.feeds[s.code]
    if not s.filter or s.filter == "mine" then
        for code in pairs(watched(s.now)) do
            local feed = s.feeds[code]
            if feed.failed or (not s.feed.failed and feed.last and (not s.feed.last or feed.last < s.feed.last)) then
                s.feed = feed
            end
        end
    end
    if s.dirty and not s.unreadable then
        s.saveFailed = not store.save(s.records, s.now)
        s.dirty = s.saveFailed
    end
    act:set {}
    for _, a in ipairs(alerts) do
        island.alert {
            channel = a.channel, accent = view.accent, duration = s.settings.alert_duration,
            view = view.alert(leagues[a.game.code], a, s.now, actions),
            on_click = function()
                s.filter, s.query = a.game.code, nil
                actions.pick(a.game)
                island.expand(act)
            end,
        }
    end
end

local function cancel()
    for _, feed in pairs(s.feeds) do
        for _, stop in pairs(feed.requests) do stop() end
        feed.requests, feed.retry, feed.nextFull = {}, 0, 0
    end
end

local function sync(code, periods, full)
    local feed, league = s.feeds[code], leagues[code]
    local requests = feed.requests
    if next(requests) then return end
    local batches, remaining, failed = {}, #periods, false
    local function done(period, reply)
        requests[period] = nil
        batches[period] = source.decode(league, reply, os.time())
        if not batches[period] then failed = true end
        remaining = remaining - 1
        if remaining > 0 then return end
        local now = os.time()
        if next(batches) then
            feed.last = now
            model.merge(s, code, batches)
        end
        feed.failed = failed
        if failed then
            feed.failures = math.min(feed.failures + 1, 5)
            local later = now + math.min(300, 15 * 2 ^ feed.failures)
            -- 邻月失败不能阻塞本月实况与提醒；整批失败才暂停所有自动请求。
            if full then feed.nextFull = later end
            feed.retry = next(batches) and 0 or later
        else
            feed.failures, feed.retry = 0, 0
            if full then feed.nextFull = now + 1800 end
        end
        publish(true)
    end
    for _, period in ipairs(periods) do
        local stop = http.request_async({
            url = source.url(league, period), accept_encoding = "", timeout_ms = 10000,
        }, function(reply) done(period, reply) end)
        requests[period] = stop
        if not stop then done(period, nil) end
    end
end

local function refresh(code)
    local now = os.time()
    -- 月初保留上月赛果。下月用本月之后的第一个月初定位，不能直接加 30 天。
    local d = tonumber(os.date("!%d", now))
    local months = { os.date("!%Y%m", now), os.date("!%Y%m", now + (33 - d) * 86400) }
    if d <= 7 then months[3] = os.date("!%Y%m", now - 7 * 86400) end
    sync(code, months, true)
end

function actions.refresh()
    if not s.filter or s.filter == "mine" then
        for code in pairs(watched(os.time())) do refresh(code) end
    else refresh(s.code) end
end

local function tick()
    local now = os.time()
    -- 睡眠或系统校时后先重新核对赛程，避免拿休眠前的预约直接补报。
    local resumed = now < lastTick or now - lastTick > 75
    if resumed then cancel() end
    lastTick = now
    local days = {}
    local redraw = os.date("%Y%m%d", s.now) ~= os.date("%Y%m%d", now)
    for _, m in ipairs(s.games) do
        local delta, age = m.at - now, now - m.synced
        local imminent = m.due and m.due <= now + 60 and (delta > 0 or (m.due == m.at and delta > -60))
        local playing = m.live or (m.phase == "pre" and delta <= 120 and delta > -10800)
        -- 收起时仅跟踪加星与跟队的实况，展开后补上当前列表的其他比赛。
        if (playing and (m.mine or (s.expanded and m.visible)) and age >= 25) or (imminent and age >= 60) then
            local date = os.date("!%Y%m%d", m.at)
            local dates = days[m.code] or {}
            if dates[#dates] ~= date then dates[#dates + 1] = date end
            days[m.code] = dates
        end
        if (imminent and m.due <= now) or (m.live and age >= 120 and math.floor(age / 60) ~= math.floor((s.now - m.synced) / 60))
            or (m.phase == "pre" and ((delta <= 900 and m.at - s.now > 900) or (delta <= 0 and not m.waiting))) then
            redraw = true
        end
        if m.ended and now >= m.ended + 600 then
            if s.pick == m.id then s.pick = nil end
            if s.pin == m.id then s.pin = nil end
            m.ended, redraw = nil, true
        end
    end
    if redraw then publish(not resumed) end
    for code in pairs(watched(now)) do
        local feed = s.feeds[code]
        if now >= feed.retry then
            if now >= feed.nextFull then refresh(code)
            elseif days[code] then sync(code, days[code], false) end
        end
    end
    -- 对齐半分钟边界，整分提醒不会继承网络请求耗时。
    timer = island.after((30 - now % 30) * 1000, tick)
end

function actions.pick(m)
    s.pick, s.page = m.id, nil
    if m.mine then s.pin = m.id end
    publish()
end

function actions.filter(key, listHeight)
    -- 切换时保留原列表占位，避免加载、失败或较短赛程让卡片缩到鼠标之外。
    s.minListHeight = listHeight
    s.filter, s.page, s.pick, s.query = key, nil, nil, nil
    publish()
    if s.now - (s.feed.last or 0) > 300 or s.feed.failed then actions.refresh() end
end

function actions.search(query)
    s.query = query
    publish()
end

function actions.page(page, refill)
    s.page = page
    if loadCrests() or refill then act:set {} end
end

function actions.book(m, value)
    model.edit(s, m, "book", value)
    publish(true)
    if value and s.now - m.synced > 90 then refresh(m.code) end
end

function actions.star(m)
    model.edit(s, m, "star", not m.star)
    if m.star and s.pin == m.id and not m.followed then s.pin = nil end
    publish(true)
    if m.star and s.now - m.synced > 90 then refresh(m.code) end
end

function actions.hide(m, value)
    model.edit(s, m, "hide", value)
    publish()
end

function actions.conceal(games)
    for _, m in ipairs(games) do model.edit(s, m, "hide", true) end
    publish()
end

act = island.activity {
    id = "main", channel = "scores", accent = view.accent, priority = 45,
    view = function() return view.activity(s, actions) end,
}

island.on("settings", function(settings)
    if settings.league ~= s.settings.league or table.concat(settings.teams, ",") ~= table.concat(s.settings.teams, ",")
        or table.concat(settings.competitions, ",") ~= table.concat(s.settings.competitions, ",") then
        s.filter, s.pick, s.minListHeight, s.query, s.page = nil, nil, nil, nil, nil
    end
    s.settings = settings
    publish(true)
    for code in pairs(watched(s.now)) do
        if s.feeds[code].nextFull <= s.now then refresh(code) end
    end
end)
island.on("presentation", function(id, mode)
    if id ~= "main" then return end
    s.expanded = mode == "expanded"
    if not s.expanded and (s.filter or s.page or s.pick or s.query) then
        s.filter, s.page, s.minListHeight, s.pick, s.query = nil, nil, nil, nil, nil
        publish()
    elseif s.expanded then
        if loadCrests() then act:set {} end
        local now = os.time()
        for code in pairs(watched(now)) do
            local feed = s.feeds[code]
            if now >= feed.retry and now - (feed.last or 0) > 300 then refresh(code) end
        end
    end
end)
island.on("unload", function()
    if timer then timer:cancel() end
    for _, stop in pairs(downloads) do stop() end
    cancel()
end)

island.preferences {
    mount = function(ctx)
        local p = island.prefs
        return { view = function()
            local options, selected, competitions, following = {}, {}, {}, {}
            for _, league in ipairs(leagues) do
                competitions[#competitions + 1] = { value = league.code, label = league.group .. " · " .. (league.title or league.name) }
            end
            for _, code in ipairs(ctx.settings.competitions) do
                if s.feeds[code] then following[#following + 1] = code end
            end
            for id, team in pairs(leagues.teams) do
                local name = team[2] == team[1] and team[1] or team[2] .. "（" .. team[1] .. "）"
                options[#options + 1] = { value = id, label = team.league.name .. " · " .. name }
            end
            table.sort(options, function(a, b) return a.label < b.label end)
            for _, id in ipairs(ctx.settings.teams) do
                if leagues.teams[id] then selected[#selected + 1] = id end
            end
            return p.page { tabs = { { id = "football", title = "赛程与提醒", children = {
                p.section { title = "关注管理", children = {
                    p.multiselect { id = "competitions", label = "关注赛事", options = competitions,
                        value = following, on_change = function(value) ctx.config.set("competitions", value) end },
                    p.multiselect { id = "teams", label = "关注球队", options = options,
                        value = selected, on_change = function(value) ctx.config.set("teams", value) end },
                    p.setting { key = "league" },
                } },
                p.section { title = "实时播报", children = {
                    p.callout { title = "只播报关注球队和加星比赛", message = "关注赛事只影响比赛列表。点比赛左侧的星标可单独追踪，隐藏比分时暂停赛况通知。" },
                    p.setting { key = "goal" }, p.setting { key = "half" }, p.setting { key = "final" },
                } },
                p.section { title = "提醒与比分", children = {
                    p.setting { key = "auto" },
                    p.setting { key = "lead" },
                    p.setting { key = "evening" },
                    p.time_picker { id = "evening_time", label = "前一天提醒时间",
                        value = ctx.settings.evening_time, disabled = not ctx.settings.evening,
                        on_change = function(value)
                            if value == "" then ctx.config.reset("evening_time")
                            else ctx.config.set("evening_time", value) end
                        end },
                    p.setting { key = "alert_duration" },
                    p.setting { key = "hide" },
                } },
                p.callout { title = "赛程和比分来自 ESPN", message = "时间按电脑时区显示，数据可能延迟。提醒需要电脑唤醒并运行 Island。" },
            } } } }
        end }
    end,
    preview = function(request)
        local now = os.time()
        local league = leagues[s.settings.league]
        local function sample(i, at)
            return { id = "demo:" .. i, code = league.code, home = league.demo[2*i-1], away = league.demo[2*i],
                at = at, phase = "pre", synced = now }
        end
        local m = sample(1, now + s.settings.lead * 60)
        if request.kind == "activity" then
            -- 预览固定展示一场加星比赛，不读取用户的单场记录。
            m.at, m.phase, m.score, m.minute, m.period = now - 4800, "live", "2 – 1", "67′", 2
            if league.code == "eng.1" then
                m.homeGoals, m.awayGoals = "B. Saka 18′ · M. Ødegaard 61′", "D. Solanke 34′"
                m.venue = "Emirates Stadium"
            end
            m.homeStats = { possessionPct = "58.4%", totalShots = "13", shotsOnTarget = "6", wonCorners = "5" }
            m.awayStats = { possessionPct = "41.6%", totalShots = "7", shotsOnTarget = "3", wonCorners = "2" }
            local demo = { games = { m }, pick = m.id, filter = league.code, feed = { last = now }, crests = s.crests,
                settings = s.settings, records = { [m.id] = { star = true } } }
            if #league.demo == 10 then
                local nextHour = now - now % 3600 + 3600
                local booked, final = sample(2, nextHour), sample(3, now - 10800)
                final.phase, final.score = "over", "1 – 1"
                demo.games = { final, m, booked, sample(4, nextHour + 3600), sample(5, nextHour + 9000) }
                demo.records[booked.id] = { book = true }
            end
            model.update(demo, now)
            return { view = view.activity(demo, actions), accent = view.accent }
        end
        m.score, m.minute, m.booked = "2 – 1", "67′", true
        local a = { channel = request.channel, game = m, old = tostring(m.at - 3600), games = { m } }
        return { view = view.alert(league, a, now, actions), accent = view.accent }
    end,
}

tick()
