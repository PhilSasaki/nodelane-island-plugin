local ui, C, model = island.ui, island.ui.color, require "model"
local V = {}

local function source_color(feed, fallback)
    local v = feed.config
    return v.use_color and v.color and C.adaptive(v.color) or fallback
end

local function mark(size, color)
    return ui.canvas(size, size, function(g)
        local u = size / 24
        local pen = { color = color, width = 3.5 * u }
        g:rect(2 * u, 17 * u, 5 * u, 5 * u, { corner = 2.5 * u, color = color })
        g:arc(2 * u, 22 * u, 11 * u, -90, 90, pen)
        g:arc(2 * u, 22 * u, 18 * u, -90, 90, pen)
    end, { key = "rss:" .. size, shrink = false })
end

local function icon(key, symbol, label, click, loading, disabled, size)
    size = size or 34
    return ui.button(ui.symbol(symbol, { size = 16 }), click, {
        key = key, accessible_name = label, loading = loading, disabled = disabled, frame = { w = size, h = size }, shrink = false,
    })
end

local function badge(n)
    if n > 0 then
        return ui.zstack { surface = "destructive", padding = { x = 6, y = 2 }, shrink = false,
            ui.text(n > 99 and "99+" or tostring(n), { style = "caption", transition = "numeric" }) }
    end
end

local function caption(text, color)
    return ui.text(text, { style = "caption", color = color })
end

local function stamp(time)
    if not time then return "" end
    local today = os.date("%Y%m%d", time) == os.date("%Y%m%d")
    return os.date(today and "%H:%M" or "%m-%d %H:%M", time)
end

local function empty(s, color)
    local first = not s.invalid and #s.cfg.feeds == 0
    local title = s.invalid and "请检查订阅配置" or first and "添加第一份订阅" or "订阅已暂停"
    local hint = first and "粘贴订阅地址或网站首页" or "在设置中检查并启用订阅源"
    return { size = "m", leading = mark(34, color),
        center = ui.vstack { align = "start", spacing = 3,
            ui.text(title, { style = "title" }), ui.text(hint, { style = "subtitle" }) },
        bottom = ui.button(ui.text(first and "添加订阅" or "管理订阅"), island.open_settings,
            { key = "add", accent = color, frame = { w = "fill", h = 38 } }) }
end

local function detail(s, a, color)
    local item = s.detail
    color = source_color(item.feed, color)
    local unread, can_open = model.unread(item), item.link ~= nil
    local text = item.title
    if item.summary ~= "" and item.summary ~= text then text = text .. "\n\n" .. item.summary end
    if can_open then text = text .. "\n\n原文 · " .. item.link:match("^https?://([^/]+)")
    else text = text .. "\n\n订阅源未提供可打开的原文链接。" end
    local status = s.open_failed and "未能打开浏览器" or stamp(item.time)
    if status == "" then status = "文章摘要" end
    return { size = { tier = "l", w = 532, h = 260 }, header_height = 52,
        leading = icon("back:" .. item.key, "ChevronLeft", "返回文章列表", a.back),
        center = ui.hstack { spacing = 8, frame = { w = "fill" },
            ui.vstack { align = "start", spacing = 3, frame = { w = "fill" },
                ui.text(model.name(item.feed), { style = "title", color = color }), caption(status, s.open_failed and C.warning or nil) },
            can_open and ui.button(ui.text("打开原文", { padding = { x = 10 } }), function() a.open(item) end, {
                key = "open:" .. item.key, accent = color, frame = { min_w = 84, min_h = 34 }, shrink = false }) or nil },
        trailing = icon((unread and "mark-read:" or "unread:") .. item.key, unread and "Check" or "Mail",
            unread and "标为已读" or "标为未读", function() a.mark(item, not unread) end),
        bottom = ui.scroll_text(text, { key = "article:" .. item.key }) }
end

local function article(item, a, color)
    local unread, name = model.unread(item), model.name(item.feed)
    color = source_color(item.feed, color)
    -- 标题和原文是两个独立按钮，滚轮和拖动仍由分页器处理。
    local read = ui.button(ui.vstack { align = "start", spacing = 4, frame = { w = "fill" },
        ui.hstack { spacing = 7, frame = { w = "fill" },
            ui.text(name, { style = "subtitle", color = unread and color or C.text.secondary }),
            item.time and caption("·  " .. stamp(item.time)) or nil,
            unread and ui.text({ { text = " 未读 ", color = color, highlight = true } }, { style = "caption", shrink = false }) or nil,
            ui.spacer() },
        ui.text(item.title, { style = "title", frame = { w = "fill" }, color = not unread and C.text.secondary or nil }),
    }, function() a.read(item) end, {
        key = "read:" .. item.key, style = "plain", coverage = "bounds", frame = { w = "fill", h = 68 },
        accessible_name = (unread and "未读，" or "") .. name .. "，" .. item.title,
    })
    if not item.link then return read end
    return ui.hstack { spacing = 10, frame = { w = "fill", h = 68 }, read,
        ui.button(ui.text("原文 ↗", { padding = { x = 10 } }), function() a.open(item) end, {
            key = "link:" .. item.key, accessible_name = "打开原文，" .. item.title,
            accent = color, frame = { min_w = 70, min_h = 32 }, shrink = false }) }
end

local function source(feed, a)
    local name = model.name(feed)
    local status = feed.error or (feed.checked and stamp(feed.checked) .. " 更新") or "正在刷新…"
    return ui.button(ui.vstack { align = "start", spacing = 5, frame = { w = "fill" },
        ui.hstack { spacing = 6, ui.text(name, { style = "title", color = source_color(feed) }), badge(feed.unread) },
        caption(status, feed.error and C.warning or nil),
    }, function() a.select(feed) end, { key = "feed:" .. feed.key, accessible_name = "查看 " .. name,
        style = "plain", coverage = "bounds", frame = { w = "fill", h = 60 } })
end

local function listing(s, a, color, list, sources, loading)
    local feed = s.selected
    if #list == 0 then
        local problem = feed and feed.error or (not feed and s.errors > 0 and "部分订阅源刷新失败，请在「来源」查看")
        local status = problem or (loading and "正在刷新…") or (s.tab == "unread" and "没有未读文章" or "还没有文章")
        return ui.vstack { spacing = 10,
            ui.symbol(problem and "Warning" or loading and "Sync" or "Check", { size = 26, color = problem and C.warning or color }),
            ui.text(status, { style = "subtitle" }) }
    end
    -- 宿主允许 32 个网格项或 8 个手排页，给切组按钮预留一格或一页。
    local size = sources and 31 or 7 * 3
    local group = math.min(s.group, math.floor((#list - 1) / size))
    local start, last = group * size + 1, math.min(#list, (group + 1) * size)
    local key = (feed and feed.key or s.tab) .. ":" .. group
    local pages = { key = key }
    if sources then
        pages.grid = { min_w = #list == 1 and 300 or 200, min_h = 60, spacing = 8 }
        for i = start, last do pages[#pages + 1] = source(list[i], a) end
    else
        for i = start, last, 3 do
            local rows = { key = "page:" .. key .. ":" .. i, spacing = 5, frame = { w = "fill" } }
            for j = i, math.min(i + 2, last) do rows[#rows + 1] = article(list[j], a, color) end
            if #rows < 3 then rows[#rows + 1] = ui.spacer() end
            pages[#pages + 1] = ui.vstack(rows)
        end
    end
    if #list > size then
        pages[#pages + 1] = ui.vstack { key = "more:" .. key, spacing = 4,
            caption(("%d–%d / %d"):format(start, last, #list)),
            ui.hstack { spacing = 8,
                ui.button(ui.text("上一组"), function() a.group(group - 1) end, { key = "prev:" .. key, disabled = group == 0 }),
                ui.button(ui.text("下一组"), function() a.group(group + 1) end, { key = "next:" .. key, disabled = last == #list }),
            } }
    end
    -- 网格由宿主按宽度重排，仅手排文章页可从摘要回到原页。
    if not sources then pages.on_change, pages.initial_page = a.page, math.min(#pages, s.page) end
    return ui.pager(pages)
end

local function inbox(s, a, color)
    local feed = s.selected
    local sources = not feed and s.tab == "sources"
    local list = sources and s.active or feed and feed.items or s.tab == "unread" and s.unread or s.latest
    local rows = sources and math.ceil(#list / 2) or #list
    local busy = (feed and feed.cancel ~= nil) or (not feed and s.busy)
    local key = feed and feed.key or "all"
    local count = feed and feed.unread or #s.unread
    local problem = feed and feed.error or (not feed and s.errors > 0 and s.errors .. " 个源失败")
    local checked = feed and feed.checked or (not feed and s.checked)
    local info = problem or (checked and stamp(checked) .. " 更新") or "正在刷新…"
    local heading = ui.vstack { align = "start", spacing = 3,
        ui.hstack { spacing = 7, ui.text(feed and model.name(feed) or "RSS 订阅", {
            style = "title", color = feed and source_color(feed) or nil }), feed and badge(count) or nil },
        caption(info, problem and C.warning or nil) }
    -- 窄屏时左栏仍有 56 DIP，两个动作共用左栏，给分段的中文标签留足空间。
    local refresh = icon("refresh:" .. key, "Refresh", feed and "刷新当前订阅" or "刷新全部订阅",
        function() a.refresh(feed) end, busy,
        feed and feed.retry and feed.retry > os.time(), feed and 34 or 26)
    return { size = { tier = "l", w = 532, h = 97 + 73 * math.max(1, math.min(rows, 3)) }, header_height = 52,
        leading = ui.hstack { spacing = 4,
            feed and icon("sources:" .. key, "ChevronLeft", "返回来源", a.back, false, false, 26) or refresh,
            icon("mark:" .. key, "Check", feed and "本源全部已读" or "全部已读", function() a.mark_all(feed) end, false, count == 0, 26) },
        center = ui.hstack { frame = { w = "fill" }, heading, ui.spacer(6),
            feed and refresh or ui.segmented(s.tab, a.tab, { key = "filter", frame = { w = 228, h = 36 }, layout_priority = 1,
                { key = "latest", label = "最新" }, { key = "unread", label = "未读" }, { key = "sources", label = "来源" } }) },
        trailing = icon("manage", "Settings", "管理订阅", island.open_settings),
        bottom = listing(s, a, color, list, sources, busy) }
end

function V.activity(s, a)
    local color = C.adaptive(s.cfg.accent)
    local logo, count = mark(19, color), #s.unread
    local latest = s.unread[1] or s.latest[1]
    local headline = s.cfg.compact == "headline" and latest
    local label = #s.active == 0 and "RSS 订阅" or "RSS"
    local expanded
    if #s.active == 0 then expanded = empty(s, color)
    elseif s.detail then expanded = detail(s, a, color)
    else expanded = inbox(s, a, color) end
    return { active = count > 0, minimal = logo, expanded = expanded, compact = {
        leading = ui.hstack { spacing = 6, frame = { w = "fit" }, tint = color, logo,
            badge(count) or (not headline and ui.text(label) or nil),
            s.errors > 0 and ui.symbol("Warning", { size = 14, color = C.warning }) or nil },
        trailing = headline and ui.text(headline.title, { key = "headline:" .. headline.key,
            scroll = { mode = "once", delay_ms = 850 } }) or nil,
        vertical = ui.vstack { spacing = 4, logo, count > 0 and caption(count > 99 and "99+" or tostring(count)) or nil },
    } }
end

function V.alert(cfg, channel, item, count, mixed)
    local color, mode = C.adaptive(cfg.accent), cfg.alert_content
    local private = mode == "private"
    -- 数量模式和跨源提醒不用单个来源的识别色。
    if not private and not mixed then color = source_color(item.feed, color) end
    local name = (private or mixed) and "RSS 订阅" or model.name(item.feed)
    local action = cfg.alert_click == "original" and item.link and "点击打开原文" or "点击查看新文章"
    local status = (channel == "priority" and "特别关注 · " or "") .. count .. " 篇更新"
    local summary = mode == "summary" and item.summary ~= "" and item.summary ~= item.title
    return { compact = { leading = ui.hstack { spacing = 6, mark(18, color), ui.text(name) }, trailing = ui.text(status) },
        expanded = { size = summary and "l" or "m", leading = mark(32, color),
            center = ui.vstack { align = "start", spacing = 3, ui.text(name, { style = "title" }), caption(status) },
            -- 宿主在普通按钮激活时结束提醒，忽略不改变文章已读状态。
            trailing = icon("dismiss", "Dismiss", "忽略本次提醒", function() end),
            bottom = ui.vstack { align = "start", spacing = 6, frame = { w = "fill" },
                ui.text(private and action or item.title, { lines = 2, style = "title" }),
                summary and ui.text(item.summary, { style = "subtitle", lines = 2 }) or nil } } }, color
end

function V.preview(request, cfg, actions)
    local now, feed = os.time(), { title = "山野周刊", config = {}, items = {}, seen = {}, unread = 1 }
    local city = { title = "城市手记", config = { use_color = true, color = "#44C7AC" }, seen = {}, unread = 1 }
    local rows = feed.items
    for i, title in ipairs({ "从冬日海岸出发，沿着灯塔去看候鸟", "城市里的第一场雪", "一张地图里的老街与新桥" }) do
        rows[i] = { title = title, summary = "潮水退去，沙洲上出现一串细小的足迹。沿着木栈道往北走，就能看见成群的白鹭。",
            id = i, key = "sample" .. i, time = now - i * 600, feed = i == 2 and city or feed,
            link = "https://example.org/article/" .. i }
        rows[i].feed.seen[i] = i < 3
    end
    local view, accent
    if request.kind == "activity" and request.channel == "inbox" then
        view = V.activity({ cfg = cfg, tab = "latest", latest = rows, unread = { rows[1], rows[2] },
            active = { feed, city }, group = 0, page = 1, errors = 0, checked = now, busy = false }, actions)
    elseif request.kind == "alert" and (request.channel == "updates" or request.channel == "priority") then
        view, accent = V.alert(cfg, request.channel, rows[1], 2)
    end
    if view then return { view = view, accent = accent or C.adaptive(cfg.accent) } end
end

return V
