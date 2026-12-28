local ui, leagues = island.ui, require "league"
local teams = leagues.teams
local C = ui.color
local blue, green, amber, gray = C.adaptive("#92CBFF"), C.adaptive("#62F2BD"), C.warning, C.text.secondary
local home_seed, away_seed = "#65EAC4", "#C4A6FF"
local mint, lilac = C.adaptive(home_seed), C.adaptive(away_seed)
local home_bar = C.adaptive(home_seed, { usage = "series" })
local away_bar = C.adaptive(away_seed, { usage = "series" })
local week = { "周日", "周一", "周二", "周三", "周四", "周五", "周六" }
local status = { over = "完场", half = "中场", postponed = "延期", cancelled = "取消",
    tbd = "待定", delayed = "推迟", suspended = "中断" }
local M = { accent = blue }

local function date(at)
    return os.date("%m/%d ", at) .. week[os.date("*t", at).wday]
end

local function dateLabel(m)
    -- 待定时间只是该轮的占位值，不跨时区推算为本地次日。
    if m.phase == "tbd" then return "暂定 " .. os.date("!%m/%d", m.at) end
    return date(m.at)
end

local function day(at, now)
    local today, target = os.date("*t", now), os.date("%Y%m%d", at)
    if target == os.date("%Y%m%d", now) then return "今天" end
    today.day, today.hour, today.isdst = today.day + 1, 12, nil
    if target == os.date("%Y%m%d", os.time(today)) then return "明天" end
    return os.date("%m/%d", at)
end

local function text(value, color, style, key)
    return ui.text(value, { style = style or "label", color = color, key = key })
end

local function button(content, label, key, width, fn, accent)
    return ui.button(content, fn, { key = key, accessible_name = label,
        accent = accent, selected = accent ~= nil, frame = { w = width, h = 30, min_h = 30 } })
end

local function icon(name, color, key)
    return ui.symbol(name, { color = color, size = 15, key = key })
end

local function pair(m)
    return teams[m.home][1] .. " vs " .. teams[m.away][1]
end

-- 所有布局和读屏名称共用遮罩后的读数，不把真实比分藏在透明图层里。
local function reading(m, now)
    if m.phase == "pre" then
        local notice
        -- 直接显示调度用的时刻，跨日时补上通知日期，已发或已过期的时间不再展示。
        if m.due and m.due > now then
            local format = date(m.due) == date(m.at) and "%H:%M" or "%m/%d %H:%M"
            notice = os.date(format, m.due) .. " 通知"
        end
        return os.date("%H:%M", m.at), m.waiting and "等待开球" or day(m.at, now), blue, notice
    end
    local progress = status[m.phase] or m.minute or "进行中"
    if not m.hidden and (m.live or m.phase == "over") then
        if m.period == 5 then progress = m.live and "点球大战" or "点球完场"
        elseif m.period == 3 or m.period == 4 then progress = m.live and "加时 " .. progress or "加时完场" end
    end
    local color = m.live and green or gray
    if m.stale then
        progress, color = math.floor((now - m.synced) / 60) .. " 分钟前", amber
    end
    if m.bookable or m.phase == "cancelled" then return progress, progress, amber end
    return m.hidden and "已隐藏" or m.score or "—", progress, color
end

-- 纯白队徽垫固定深色底，浅色背景上也能看清原图。
local white_crests = { ["111"] = true, ["318"] = true, ["364"] = true, ["367"] = true, ["393"] = true }
local crest_bg = C.fixed("#25364A")
local football = ui.image_source("football.store/icon.png")
local function crest(s, id, size)
    local badge = s.crests and s.crests[id]
    local white = badge and white_crests[id]
    size = size or 23
    local image = ui.image(badge or football, { size = white and size - 4 or size, fit = "contain", corner = 0 })
    if not white then return image end
    return ui.zstack { ui.canvas(size, size, function(g)
        g:rect(0, 0, size, size, { color = crest_bg, corner = size / 5 })
    end), image }
end

local function marker(m, color)
    local concealed = m.hidden and not m.bookable and m.phase ~= "cancelled"
    local symbol = concealed and "Lock" or m.stale and "Warning" or m.live and "⚽"
        or m.phase == "over" and "Check" or "Clock"
    -- Windows 系统图标字体没有足球字形，走文本的字体回退。
    local key = m.id .. ":mark"
    return symbol == "⚽" and text(symbol, color, "caption", key) or icon(symbol, color, key), concealed
end

local function compact(s)
    local m = s.broadcast
    if not m then
        local mark = icon("Calendar", mint)
        return { leading = mark, trailing = text("足球赛程") }, mark
    end
    -- 横排、竖排和精简态共用展开卡的 Key，浏览其他场次时仍保留播报对象。
    local key, home, away = m.id .. ":", teams[m.home], teams[m.away]
    local value, progress, color = reading(m, s.now)
    local mark, concealed = marker(m, color)
    if m.penalties and not m.hidden then progress = "点球 " .. m.penalties end
    if m.live and s.liveCount > 1 then progress = progress .. " +" .. (s.liveCount - 1) end
    local vs = concealed or m.bookable or m.phase == "cancelled"
    local center = vs and "vs" or value
    local centerKey = key .. (vs and "separator" or "value")
    local right
    if m.phase == "pre" and not m.waiting then
        right = ui.hstack { spacing = 4, text(progress, color, nil, key .. "detail"),
            text(value, color, nil, key .. "value") }
    elseif vs and not m.waiting then
        right = text(concealed and "比分已隐藏" or value, color, nil, key .. "value")
    else
        right = text(progress, color, nil, key .. "detail")
    end
    local function team(name, side, style)
        return ui.text(name, { key = key .. side, style = style or "label", scroll = { mode = "bounce", speed = 16 } })
    end
    return {
        leading = ui.hstack { spacing = 4, mark, team(home[1], "home"),
            ui.text(center, { key = centerKey, shrink = false }), team(away[1], "away") },
        trailing = right,
        vertical = ui.vstack { spacing = 3, mark, team(home[1], "home", "caption"),
            text(center:gsub(" ", ""), color, "caption", centerKey), team(away[1], "away", "caption") },
    }, mark
end

local function row(s, m, actions)
    local league = leagues[m.code]
    local home, away = teams[m.home], teams[m.away]
    local value, progress, color, notice = reading(m, s.now)
    local selected = m == s.current
    local tint = selected and mint or nil
    local content = ui.hstack { spacing = 7, padding = { 8, 0 },
        ui.hstack { frame = { w = "fill" }, ui.spacer(), ui.text(home[2], { color = tint, scroll = { speed = 18 } }) },
        crest(s, m.home), ui.zstack { frame = { w = 62 }, text(value, color, "metric") }, crest(s, m.away),
        ui.hstack { frame = { w = "fill" }, ui.text(away[2], { color = tint, scroll = { speed = 18 } }), ui.spacer() } }
    local name = home[2] .. "对" .. away[2]
    local action
    if m.bookable then
        local label = m.booked and "取消预约" or "提醒"
        action = button(m.booked and text("已约", nil, "caption") or icon("Bell"),
            label .. name, label .. m.id, 46, function() actions.book(m, not m.booked) end, m.booked and mint or nil)
    elseif m.hidden and m.phase ~= "cancelled" then
        action = button(text("揭晓", nil, "caption"), "揭晓" .. name, "reveal:" .. m.id, 46, function() actions.hide(m, false) end)
    elseif m.phase ~= "cancelled" then
        action = button(icon("Lock"), "隐藏" .. name .. "比分", "mask:" .. m.id, 46,
            function() actions.hide(m, true) end)
    else action = ui.zstack { frame = { w = 46 }, text("—", gray) } end
    local state = m.phase == "pre" and not m.waiting and "未赛" or m.stale and "过期" or progress
    if notice then progress = progress .. " " .. notice end
    local label = league.name .. " " .. dateLabel(m) .. " " .. name .. " " .. value .. " " .. progress
    local match = ui.button(content, function() actions.pick(m) end, {
        key = "match:" .. m.id, accessible_name = label, frame = { w = "fill", h = 36, min_h = 30 },
        style = "plain", selected = selected })
    local left = text(state, m.live and color or gray, "caption")
    if not s.filter or s.filter == "mine" then left = ui.vstack { text(league.name, gray, "caption"), left } end
    local star
    if m.bookable or m.live or m.star then
        local label = (m.star and "取消加星" or "加星") .. name .. (m.followed and "（已跟队）" or "")
        star = text(m.star and "★" or "☆", (m.star or m.followed) and amber or gray, m.followed and "label" or "title")
        if m.followed then star = ui.vstack { star, text("跟队", mint, "caption") } end
        star = ui.button(star, function() actions.star(m) end, { plain = true, accessible_name = label,
            key = "star:" .. m.id, frame = { w = 36, h = 36 } })
    else
        star = ui.zstack { frame = { w = 36 }, text(m.followed and "跟队" or "", mint, "caption") }
    end
    return ui.hstack { spacing = 5, star, ui.zstack { frame = { w = 58 }, left }, match, action }
end

-- 标题和行分别占 22、40 DIP。按本地日期整组排入，避免跨周的稀疏赛程撑高窗口。
function M.paginate(s)
    local pages, i = { height = 0 }, 1
    while i <= #s.rows do
        local first, height = i, 0
        while i <= #s.rows and i < first + 10 do
            local day = dateLabel(s.rows[i])
            local last = i
            while last < i + 9 and s.rows[last + 1] and dateLabel(s.rows[last + 1]) == day do last = last + 1 end
            local h = 22 + (last - i + 1) * 40
            if last >= first + 10 or height + h > 466 then break end
            height, i = height + h, last + 1
        end
        pages[#pages + 1] = { first, i - 1 }
        pages.height = math.max(pages.height, height)
        if s.index >= first and s.index < i then pages.selected = #pages end
    end
    return pages
end

local metrics = { { "possessionPct", "控球率" }, { "totalShots", "射门" },
    { "shotsOnTarget", "射正" }, { "wonCorners", "角球" } }
local records = { { "points", "联赛积分" }, { "wins", "胜场" }, { "draws", "平局" }, { "losses", "负场" } }

local function duel(label, a, b)
    -- 按双方合计量分配长度，零比零只画底轨。
    local x, y = tonumber(a:match("[%d.]+")), tonumber(b:match("[%d.]+"))
    local bar = ui.canvas(270, 4, function(g)
        g:rect(0, 0, 270, 4, { color = C.divider, corner = 2 })
        if x + y == 0 then return end
        local width = x * y == 0 and 270 or 266
        if x > 0 then g:rect(0, 0, width * x / (x + y), 4, { color = home_bar, corner = 2 }) end
        if y > 0 then
            local away = width * y / (x + y)
            g:rect(270 - away, 0, away, 4, { color = away_bar, corner = 2 })
        end
    end, { frame = { w = "fill", h = 4 } })
    return ui.vstack { spacing = 5, frame = { w = "fill" },
        ui.hstack { text(a, mint, "caption"), ui.spacer(), text(label, gray, "caption"),
            ui.spacer(), text(b, lilac, "caption") }, bar }
end

local results = { W = { "胜", mint }, D = { "平", gray }, L = { "负", C.adaptive("#FF9099") } }
local function form(value)
    local items = { spacing = 4 }
    for code in value:gmatch(".") do
        local label, color = unpack(results[code])
        items[#items + 1] = ui.text({ { text = label, color = color, highlight = true } }, { style = "caption" })
    end
    return ui.hstack(items)
end

local function result(m)
    local parts = {}
    if m.aggregate then parts[#parts + 1] = "总比分 " .. m.aggregate end
    if m.penalties then parts[#parts + 1] = "点球 " .. m.penalties end
    if m.advance then
        parts[#parts + 1] = teams[m.advance][1] .. (m.round == "决赛" and "夺冠" or "晋级")
    end
    return table.concat(parts, " · ")
end

local function detail(m)
    local panel = { spacing = 7 }
    local a, b = m.homeStats or m.homeRecord, m.awayStats or m.awayRecord
    -- 隐藏时完全省去战绩、进球和图表，避免通过颜色和条长推断赛果。
    if not m.hidden and a and b then
        local bars = { spacing = 12, frame = { h = 24 } }
        for _, item in ipairs(m.homeStats and metrics or records) do
            local x, y = a[item[1]], b[item[1]]
            if x and y then bars[#bars + 1] = duel(item[2], x, y) end
        end
        if #bars > 0 then panel[1] = ui.hstack(bars) end
    end
    local function line(...)
        panel[#panel + 1] = ui.hstack { frame = { h = 16 }, spacing = 6, ... }
    end
    if m.hidden then
        line(icon("Lock", gray), text("防剧透已开启", gray, "caption"))
    elseif m.aggregate or m.penalties or m.advance then
        line(text(result(m), mint, "caption"))
    elseif a and b and a.form and b.form then
        line(form(a.form), text("近五场", gray, "caption"), form(b.form))
    elseif (m.homeGoals or "") ~= "" or (m.awayGoals or "") ~= "" then
        local function goals(names, color)
            return ui.zstack { frame = { w = "fill" }, ui.text(names or "", {
                color = color, style = "caption", scroll = { mode = "bounce", speed = 18 } }) }
        end
        line(goals(m.homeGoals, mint), text("进球", gray, "caption"), goals(m.awayGoals, lilac))
    end
    if #panel == 0 then line(text("暂无比赛数据", gray, "caption")) end
    return ui.vstack(panel)
end

local function fixtures(s, actions, first, last, page)
    local rows = { key = page, frame = { w = "fill" }, spacing = 4 }
    local prev
    for i = first, last do
        local m = s.rows[i]
        local label = dateLabel(m)
        if label ~= prev then
            rows[#rows + 1] = ui.hstack { spacing = 8, frame = { h = 18 },
                text(label, gray, "caption"), ui.canvas(1, 1, function(g)
                    g:rect(0, 0, 1, 1, { color = C.divider })
                end, { frame = { w = "fill", h = 1 } }) }
            prev = label
        end
        rows[#rows + 1] = row(s, m, actions)
    end
    rows[#rows + 1] = ui.spacer()
    return ui.vstack(rows)
end

local width = 640
local function menu(s, actions)
    local rows = { spacing = 6, frame = { w = "fill" },
        ui.hstack { spacing = 10, frame = { h = 34 },
            button(icon("ChevronLeft"), "返回赛程", "back", 36, function() actions.search(nil) end),
            text("选择赛事", nil, "title"), ui.spacer(),
            text("高亮为已关注赛事", gray, "caption"),
            button(text("管理关注"), "管理关注赛事", "manage", 90, island.open_settings) } }
    local following = {}
    for _, code in ipairs(s.settings.competitions) do following[code] = true end
    for _, group in ipairs(leagues.groups) do
        local items = { spacing = 6, frame = { h = 32 },
            ui.zstack { frame = { w = 64 }, text(group.name, gray, "caption") } }
        for _, league in ipairs(group) do
            local name = group.name .. league.name .. (league.title or "")
            if name:find(s.query, 1, true) then
                items[#items + 1] = button(text(league.name), league.name, "show:" .. league.code, 72,
                    function() actions.filter(league.code) end, following[league.code] and mint or nil)
            end
        end
        if #items > 1 then
            items[#items + 1] = ui.spacer()
            rows[#rows + 1] = ui.hstack(items)
        end
    end
    if #rows == 1 then rows[2] = text("未找到匹配赛事", gray) end
    rows[#rows + 1] = ui.spacer()
    -- 宿主要求编辑框独占 bottom，分类和搜索结果放在上方固定区域。
    return { size = { tier = "xl", w = width, h = 486 }, header_height = 390,
        center = ui.vstack(rows), bottom = ui.text_editor(s.query, { key = "search", multiline = false,
            placeholder = "搜索赛事或地区", on_change = actions.search, on_cancel = function() actions.search(nil) end }) }
end

local function schedule(s, actions)
    local filter = s.filter or "all"
    local height = s.minListHeight
    local tabs = { spacing = 5 }
    local function tab(key, label)
        tabs[#tabs + 1] = button(text(label), label, "filter:" .. (key or "all"),
            "fill", function() actions.filter(key, height) end, s.filter == key and mint or nil)
    end
    tab(nil, "全部比赛")
    tab("mine", "我的关注")
    local shown = {}
    local function shortcut(code)
        if #tabs < 4 and not shown[code] then
            tab(code, leagues[code].name)
            shown[code] = true
        end
    end
    for _, code in ipairs(s.settings.competitions) do
        if leagues[code] and leagues[code].name then shortcut(code) end
    end
    shortcut(s.settings.league)
    shortcut("eng.1")
    shortcut("chn.1")
    local other = s.filter and s.filter ~= "mine" and not shown[s.filter]
    tabs[#tabs + 1] = button(text(other and leagues[s.filter].name or "更多赛事"), "更多赛事", "more", "fill",
        function() actions.search("") end, other and mint or nil)
    if not s.current then return ui.hstack(tabs), nil, height end

    -- 宿主最多预排八页。接近边缘时补页，绝对页码作 Key，滚动中保持原位和速度。
    local ranges = s.ranges or M.paginate(s)
    height = math.max(height or 0, ranges.height)
    local page = s.page or ranges.selected
    local start = math.max(1, math.min(page - 3, #ranges - 7))
    local pages = { key = filter, initial_page = page - start + 1,
        on_change = function(i, key)
            actions.page(tonumber(key), (i <= 2 and start > 1) or (i >= 7 and start + 7 < #ranges))
        end }
    for i = start, math.min(start + 7, #ranges) do
        local first, last = unpack(ranges[i])
        pages[#pages + 1] = fixtures(s, actions, first, last, tostring(i))
    end
    return ui.hstack(tabs), ui.pager(pages), height
end

local function background(h, pitch)
    return ui.canvas(width, h, function(g)
        g:rect(0, 0, width, h, { color = g:linear_gradient(0, 0, 0, 230,
            { {0, "#123C35"}, {0.65, "#0E2024"}, {1, "#090E15"} }) })
        if not pitch then return end
        local line = { color = "#94EBD51B", width = 1 }
        g:line(320, 0, 320, 76, line)
        g:arc(320, 34, 41, 0, 360, line)
        g:path({ {0,8}, {78,8}, {78,76}, {0,76} }, line)
        g:path({ {640,8}, {562,8}, {562,76}, {640,76} }, line)
    end)
end

function M.activity(s, actions)
    local strip, mark = compact(s)
    local card = { active = s.active, compact = strip, minimal = mark }
    if s.query then
        card.expanded = menu(s, actions)
        card.expanded.background = background(card.expanded.size.h)
        return card
    end
    local m, feed = s.current, s.feed
    local tabs, matches, height = schedule(s, actions)
    local stamp = feed.failed and "重试" or feed.last and os.date("%H:%M", feed.last) or "同步中"
    local refresh = button(s.saveFailed and text("记录异常", amber) or ui.hstack {
        spacing = 4, icon("Refresh"), text(stamp, feed.failed and amber or nil, "caption") },
        "刷新赛程", "refresh", 64, actions.refresh)
    local settings = button(ui.hstack { spacing = 4, icon("Settings"), text("设置") },
        "关注球队与提醒设置", "settings", 64, island.open_settings)
    -- 各列锁定相同行高，选场、翻页时赛程不随统计项目增减而跳动。
    local function header(first, second, third)
        return ui.vstack { spacing = 10, padding = { bottom = 4 },
            ui.zstack { frame = { h = 50 }, first },
            ui.zstack { frame = { h = 48 }, second }, third }
    end
    local headerHeight = height and 152 or 72
    local h = height and height + 208 or 112
    local expanded = { size = { tier = "xl", w = width, h = h },
        header_height = headerHeight, background = background(h, m), bottom = matches }
    card.expanded = expanded
    local league = leagues[s.code]
    if not m then
        local msg = feed.failed and "赛程获取失败" or not feed.last and "正在同步赛程"
            or s.filter == "mine" and "暂无关注比赛，选择球队或给比赛加星" or "等待赛程公布"
        local mark = icon(feed.failed and "Warning" or "Calendar", feed.failed and amber or mint, "empty:mark")
        -- 与有赛程时共用按钮基线；首次启动没有旧列表，仍用短卡。
        local function empty(info, controls)
            return ui.vstack { spacing = 8, padding = { bottom = 4 },
                ui.zstack { frame = { h = headerHeight - 42 }, info }, controls }
        end
        local title = s.filter == "mine" and "我的比赛" or league.name
        local message = text(msg, gray, "label", "empty:msg")
        if height then expanded.bottom = ui.zstack { frame = { w = "fill", h = height }, message } end
        expanded.leading = empty(mark, refresh)
        expanded.center = empty(height and text(title, nil, "title") or message, tabs)
        expanded.trailing = empty(button(text("选队", mint), "选择关注球队", "choose", 64, island.open_settings), settings)
        return card
    end
    local home, away = teams[m.home], teams[m.away]
    local value, progress, color, notice = reading(m, s.now)
    local key = m.id .. ":"
    local function team(name, side)
        return ui.zstack { frame = { w = "fill" }, ui.text(name, { style = "title", key = key .. side, scroll = { speed = 18 } }) }
    end
    local when = dateLabel(m)
    if m.phase == "live" and not m.stale then
        when = (m.period == 1 and "上半场 " or m.period == 2 and "下半场 " or "") .. progress
    elseif not m.bookable or m.waiting then
        when = when .. " · " .. progress
    end
    local competition = league.name .. (m.round and " · " .. m.round or "") .. (m.leg and " · " .. m.leg or "")
    local meta = { spacing = 5, marker(m, color), text(competition, gray, "caption"),
        text("·", gray, "caption", key .. "separator"), text(when, color, "caption", key .. "detail") }
    -- 长场馆名可以滚动，预约通知时间始终完整显示。
    if m.venue then
        meta[#meta + 1] = ui.text("· " .. m.venue, { style = "caption", color = gray, scroll = { speed = 18 } })
    end
    if notice then
        meta[#meta + 1] = ui.text("· " .. notice, { style = "caption", color = blue, shrink = false })
    end
    local focus = ui.vstack { spacing = 5,
        ui.hstack { spacing = 8, team(home[2], "home"),
            ui.text(value, { key = key .. "value", style = value:match("^%d") and "kpi" or "title",
                color = color, transition = "numeric", shrink = false }), team(away[2], "away") },
        ui.hstack(meta) }
    local hide = text("已取消", gray, "caption")
    if m.phase ~= "cancelled" then
        local label = m.hidden and "揭晓本场" or "隐藏本场比分"
        hide = button(text(m.hidden and label or "隐藏比分", nil, "caption"), label, label .. m.id, 64,
            function() actions.hide(m, not m.hidden) end)
    end
    expanded.leading = header(crest(s, m.home, 46), hide, refresh)
    expanded.center = header(focus, detail(m), tabs)
    expanded.trailing = header(crest(s, m.away, 46), text(#s.rows .. " 场", gray, "caption"), settings)
    return card
end

function M.alert(league, a, now, actions)
    local m, change = a.game, a.channel == "change"
    local color, name = change and amber or blue, pair(m)
    local title, line = "即将开球", date(m.at) .. os.date(" %H:%M", m.at)
    local action
    local event = ({ goal = "进球", half = "中场休息", final = "完场" })[a.channel]
    if event then
        title, color = event, mint
        line = league.name .. " · " .. (m.score or "—")
        if a.channel == "goal" and m.minute then line = line .. " · " .. m.minute end
        local extra = result(m)
        if a.channel == "final" and extra ~= "" then line = line .. " · " .. extra end
    elseif change then
        local old = tonumber(a.old)
        if m.phase ~= "pre" then
            title, line = "赛程变更", m.phase == "cancelled" and "比赛已取消" or "开球" .. status[m.phase]
        elseif old then
            title = "开球改期"
            line = date(old) == date(m.at) and date(m.at) .. os.date(" %H:%M", old) .. " → " .. os.date("%H:%M", m.at)
                or os.date("%m/%d %H:%M", old) .. " → " .. os.date("%m/%d %H:%M", m.at)
        else title = "时间确认" end
        if m.booked and m.phase ~= "cancelled" then
            action = button(text("取消预约"), "取消预约", "cancel", 78, function() actions.book(m, false) end)
        end
    else
        local mins = math.ceil((m.at - now) / 60)
        local last = a.games[#a.games].at
        if #a.games > 1 then
            name = name .. "等 " .. #a.games .. " 场"
            if last ~= m.at then
                line = line .. os.date(date(last) == date(m.at) and "–%H:%M" or "–%m/%d %H:%M", last)
            end
        end
        -- 提前超过一小时也可能仍是当天的比赛。
        if mins > 60 then
            title = day(m.at, now) == "明天" and os.date("*t", last).hour < 6 and "明晨比赛" or "赛前提醒"
        elseif mins > 0 then line = line .. " · 还剩 " .. mins .. " 分钟"
        else title = "开球时间到" end
        if not m.hidden or #a.games > 1 then
            local label = #a.games > 1 and "全部隐藏" or "隐藏比分"
            action = button(text(label), label, "hide", 78, function() actions.conceal(a.games) end)
        end
    end
    local symbol = change and "Calendar" or "Bell"
    return { compact = { leading = text(name), trailing = text(line, color, "caption") },
        expanded = { size = "s", leading = ui.symbol(symbol, { size = 26, color = color }),
            center = ui.vstack { align = "start", spacing = 5,
                ui.text(name .. " · " .. title, { style = "title", scroll = { speed = 38 } }),
                text(line, color, "caption") }, trailing = action } }
end

return M
