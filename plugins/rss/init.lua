--[[
==IslandPlugin==
@id          rss
@name        RSS 订阅
@description 订阅 RSS 和 Atom，按来源和关键词接收提醒，在岛上读摘要或直达原文
@version     0.1.1
@author      NodeLane
@api         1
@min_host    0.4.16
@icon        rss.store/icon.png
@tags        资讯 消息 RSS Atom 阅读
==/IslandPlugin==

==Settings==
feeds = { type = "custom", label = "订阅源", default = [] }
interval = { type = "number", label = "默认刷新间隔", default = 60, min = 1, step = 1, unit = "秒", description = "岛隐藏时也会检查更新。请遵守订阅网站的刷新频率限制。" }
notify = { type = "toggle", label = "新文章提醒", default = true, description = "关闭后继续刷新并保留未读。" }
alert_content = { type = "select", style = "dropdown", label = "提醒内容", default = "title", options = [{ value = "private", label = "仅数量" }, { value = "title", label = "标题" }, { value = "summary", label = "标题与摘要" }] }
alert_click = { type = "select", style = "dropdown", label = "点击提醒", default = "summary", options = [{ value = "summary", label = "在岛上读摘要" }, { value = "original", label = "浏览器打开原文" }], description = "合并提醒打开最新一篇。没有原文链接时显示摘要。" }
duration = { type = "slider", label = "横幅停留时间", default = 6, min = 1, max = 30, step = 1, unit = "秒" }
quiet = { type = "toggle", label = "定时静默", default = false }
quiet_start = { type = "text", label = "开始静默", default = "23:00", pattern = "^([01][0-9]|2[0-3]):[0-5][0-9]$" }
quiet_end = { type = "text", label = "结束静默", default = "08:00", pattern = "^([01][0-9]|2[0-3]):[0-5][0-9]$" }
compact = { type = "select", style = "dropdown", label = "收起时显示", default = "count", options = [{ value = "count", label = "未读数" }, { value = "headline", label = "未读数和标题" }] }
start_tab = { type = "select", style = "dropdown", label = "展开时显示", default = "latest", options = [{ value = "latest", label = "最新" }, { value = "unread", label = "未读" }, { value = "sources", label = "来源" }] }
accent = { type = "color", label = "订阅强调色", default = "#FF9645", presets = ["#FF9645", "#44C7AC", "#599CFF", "#B196FF", "#F27396"] }
==/Settings==

==Channels==
inbox = { kind = "activity", label = "订阅与未读", resident = "always", description = "设为按需时，有未读文章就会自动显示。" }
updates = { kind = "alert", label = "普通提醒", level = "banner", description = "同批更新合并显示，点击可读摘要或打开原文。" }
priority = { kind = "alert", label = "特别关注", level = "prominent", description = "仅接收设置为特别关注的订阅源，可单独调整等级和声音。" }
==/Channels==
]]
local rss, fetch = require "island.rss", require "fetch"
local model, view, prefs = require "model", require "view", require "prefs"
local s = { cfg = island.settings, by_key = {}, tab = island.settings.start_tab, page = 1, group = 0 }
local actions, alerts, pending = {}, {}, {}
local act, accent, timer, batch
local history = model.load()

local function index()
    local latest, unread = {}, {}
    s.busy, s.errors, s.checked = false, 0, nil
    for _, feed in ipairs(s.active) do
        if feed.cancel then s.busy = true end
        if feed.error then s.errors = s.errors + 1 end
        if feed.checked then s.checked = math.max(s.checked or 0, feed.checked) end
        feed.unread = 0
        for _, item in ipairs(feed.items) do
            item.order = #latest + 1
            latest[item.order] = item
        end
    end
    table.sort(latest, function(a, b)
        if a.sort_time == b.sort_time then return a.order < b.order end
        return a.sort_time > b.sort_time
    end)
    for _, item in ipairs(latest) do
        if model.unread(item) then
            item.feed.unread = item.feed.unread + 1
            unread[#unread + 1] = item
        end
    end
    s.latest, s.unread = latest, unread
end

local function publish(sync)
    if sync then index() end
    -- 强调色属于发布参数，切换颜色时用同一 ID 更新宿主控件的配色。
    if act and accent == s.cfg.accent then act:set { inbox = s }
    else
        accent = s.cfg.accent
        act = island.activity { id = "inbox", channel = "inbox", state = { inbox = s },
            accent = island.ui.color.adaptive(accent),
            view = function(state) return view.activity(state.inbox, actions) end }
    end
    if sync and s.session and s.session:is_open() then s.session:set {} end
end

local function save()
    if not s.invalid then model.save(s.by_key) end
end

local function dismiss(channel)
    local alert = alerts[channel]
    if alert then alert.handle:dismiss(); alerts[channel] = nil end
end

local function notify(channel, group)
    dismiss(channel)
    local item = group.item
    local current = { item = item }
    alerts[channel] = current
    local banner, color = view.alert(s.cfg, channel, item, group.count, group.mixed)
    current.handle = island.alert {
        id = channel, channel = channel, duration = s.cfg.duration, ttl = 30,
        accent = color, view = banner,
        on_click = function()
            if alerts[channel] ~= current then return end
            alerts[channel] = nil
            if s.cfg.alert_click == "original" and item.link then
                if actions.open(item) then return end
            else
                actions.read(item)
            end
            island.expand(act)
        end,
        on_end = function() if alerts[channel] == current then alerts[channel] = nil end end,
    }
end

-- 同时到达的源按渠道合并，不让慢源拖住快源；静默期间只更新未读，不排队补发。
local function flush()
    batch = nil
    local groups = {}
    if model.should_notify(s.cfg) then
        for _, item in ipairs(s.unread) do
            local channel = pending[item.key] and model.channel(item)
            if channel then
                local group = groups[channel] or { item = item, count = 0 }
                if group.item.feed ~= item.feed then group.mixed = true end
                groups[channel], group.count = group, group.count + 1
            end
        end
    end
    pending = {}
    for channel, group in pairs(groups) do notify(channel, group) end
end

local function result(feed, data, problem, retry)
    local now = os.time()
    feed.cancel, feed.retry = nil, retry
    if not data or data.links then
        feed.error = problem or "请用快速添加选择订阅源"
        -- 失败后逐次延长等待时间，始终遵守站点的 Retry-After。
        feed.backoff = math.min((feed.backoff or 30) * 2, 900)
        feed.due = math.max(now + math.max(feed.interval, feed.backoff), retry or 0)
        return
    end
    feed.checked, feed.error, feed.backoff, feed.due = now, nil, nil, now + feed.interval
    if data.unchanged then return end
    local changed = model.receive(feed, data, model.should_notify(s.cfg) and pending)
    if not batch and next(pending) then batch = island.after(500, flush) end
    return changed
end

-- 并发与取消由宿主 HTTP 处理。只为最早到期的空闲源安排一次唤醒。
local function pump()
    if timer then timer:cancel(); timer = nil end
    local now, due = os.time()
    for _, feed in ipairs(s.active) do
        if not feed.cancel and feed.due <= now then
            feed.cancel = fetch(feed.url, feed, function(data, err, retry)
                if result(feed, data, err, retry) then save() end
                pump()
            end)
            if not feed.cancel then result(feed, nil, "请求启动失败") end
        end
        if not feed.cancel and (not due or feed.due < due) then due = feed.due end
    end
    if due then
        -- 超长等待按天重新核对时钟，避免计时器溢出，不提前请求。
        timer = island.after(math.min(due - now, 86400) * 1000, pump)
    end
    publish(true)
end

function actions.refresh(only)
    for _, feed in ipairs(s.active) do
        if not only or feed == only then feed.due = feed.retry or 0 end
    end
    pump()
end

local function read_changed()
    for channel, alert in pairs(alerts) do
        if not model.unread(alert.item) then dismiss(channel) end
    end
    save()
    publish(true)
end

function actions.mark_all(only)
    for _, feed in ipairs(s.active) do
        if not only or feed == only then
            -- 有些网站只返回近期文章，旧条目重新出现时也应保持已读。
            for id in pairs(feed.seen or {}) do feed.seen[id] = false end
        end
    end
    read_changed()
end

function actions.mark(item, unread)
    item.feed.seen[item.id] = unread
    read_changed()
end

function actions.read(item)
    s.detail, s.open_failed = item, false
    actions.mark(item, false)
end

function actions.open(item)
    s.open_failed = not rss.open(item.link)
    -- 仅在用户点击后离开岛。系统拒绝打开时保留摘要、来源和重试入口。
    if s.open_failed then
        s.detail = item
        publish()
        return false
    end
    actions.mark(item, false)
    return true
end

function actions.page(page) s.page = page end
function actions.group(group)
    s.group, s.page = group, 1
    publish()
end
function actions.select(feed)
    s.selected, s.source_group = feed, s.group
    actions.group(0)
end
function actions.tab(tab)
    s.tab, s.selected = tab, nil
    actions.group(0)
end
function actions.back()
    if s.detail then s.detail = nil; publish()
    else s.selected = nil; actions.group(s.source_group) end
end

local function cancel(feed)
    if feed.cancel then feed.cancel(); feed.cancel = nil end
end

local function configure(cfg)
    local old = s.by_key
    if s.cfg.start_tab ~= cfg.start_tab then s.tab, s.group, s.page, s.selected = cfg.start_tab, 0, 1, nil end
    s.cfg, s.active, s.by_key = cfg, {}, {}
    s.invalid = not model.valid(cfg.feeds) and "list" or nil
    for channel in pairs(alerts) do dismiss(channel) end
    for _, v in ipairs(not s.invalid and cfg.feeds or {}) do
        local url, host, key = rss.source(v.url)
        if url and not s.by_key[key] then
            local feed = old[key] or { key = key, url = url, host = host, seen = history[key], items = {} }
            local interval = v.interval and v.interval > 0 and v.interval or cfg.interval
            if not feed.due or feed.config.enabled == false then feed.due = feed.retry or 0
            elseif feed.interval ~= interval and not feed.backoff then feed.due = (feed.checked or 0) + interval end
            feed.config, feed.interval = v, interval
            s.by_key[key] = feed
            if v.enabled ~= false then
                s.active[#s.active + 1] = feed
                if s.verified and v.id == s.verified.id and url == s.verified.url then
                    result(feed, s.verified.data)
                    s.verified = nil
                end
            end
        else
            -- 地址可在偏好页修正；修正前继续刷新其他源，保留原有的阅读记录。
            s.invalid = "url"
        end
    end
    for key, feed in pairs(old) do
        if not s.by_key[key] or feed.config.enabled == false then
            if s.invalid then history[key] = feed.seen end
            cancel(feed)
            if s.selected == feed then s.selected = nil end
            if s.detail and s.detail.feed == feed then s.detail = nil end
        end
    end
    if not s.invalid then history = {} end
    save()
    pump()
end

island.preferences { mount = function(ctx) return prefs(ctx, s, actions) end }
island.preview(function(request) return view.preview(request, s.cfg, actions) end)
island.on("settings", configure)
island.on("presentation", function(id, mode)
    if id == "inbox" and mode ~= "expanded" and (s.detail or s.selected or s.tab ~= s.cfg.start_tab or s.group ~= 0 or s.page ~= 1) then
        s.detail = nil
        actions.tab(s.cfg.start_tab)
    end
end)
island.on("unload", function()
    if timer then timer:cancel() end
    if batch then batch:cancel() end
    for _, feed in ipairs(s.active) do cancel(feed) end
    for channel in pairs(alerts) do dismiss(channel) end
    if act then act:finish() end
end)
configure(island.settings)
