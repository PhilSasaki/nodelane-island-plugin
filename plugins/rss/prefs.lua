local p, f = island.prefs, require "island.forms"
local rss, model, fetch = require "island.rss", require "model", require "fetch"

local function reminders(v) return v.mode ~= "mute" end

local function editor(ctx)
    return f.form { title = "订阅与提醒", fields = {
        f.text("url", "订阅地址", { required = true, placeholder = "https://example.org/feed.xml" }),
        f.text("name", "自定义名称", { placeholder = "留空使用订阅源名称" }),
        f.toggle("use_color", "单独设置来源颜色"),
        f.color("color", "来源颜色", { default = ctx.settings.accent, visible_when = { use_color = true } }),
        f.number("interval", "刷新间隔（0 跟随默认）", { min = 0, step = 1, unit = "秒" }),
        -- 动态表单的普通单选在四项以内会渲染成分段按钮。
        f.search_select("mode", "新文章", { searchable = false, options = {
            { value = "updates", label = model.modes.updates }, { value = "priority", label = model.modes.priority },
            { value = "mute", label = model.modes.mute },
        } }),
        f.tags("include", "仅提醒含任一关键词的文章", { visible_when = reminders }),
        f.tags("exclude", "不提醒含这些词的文章", { visible_when = reminders }),
        f.toggle("in_summary", "除标题外也匹配摘要", { visible_when = reminders }),
    }, validate = function(v)
        local _, problem = model.check_url(ctx.settings.feeds, v.url, v.id)
        if problem then return { url = problem } end
        return model.check_fields(v)
    end, test = function(v, _, done)
        return fetch(rss.source(v.url), nil, function(data) done(data ~= nil and data.items ~= nil) end) or false
    end }
end

local function source_row(v, s, actions)
    local url, host, key = rss.source(v.url)
    if not url then return { title = "请检查订阅地址", status_tone = "warning" } end
    local feed = s.by_key[key]
    if not feed or feed.config.id ~= v.id then return { title = host, subtitle = "请检查重复的订阅地址" } end
    local enabled, waiting = v.enabled ~= false, feed.retry and feed.retry > os.time()
    local status = not enabled and "已暂停" or feed.error or (feed.checked and os.date("%H:%M", feed.checked) .. " 更新") or "等待刷新"
    if enabled and feed.error then status = status .. " · 稍后重试" end
    local interval = feed.interval
    local rate = interval % 60 == 0 and interval / 60 .. " 分钟" or interval .. " 秒"
    local name = model.name(feed)
    if name ~= host then status = host .. " · " .. status end
    return { title = name, subtitle = status, icon = "Globe",
        badges = { p.badge { text = model.modes[v.mode or "updates"], tone = v.mode == "priority" and "accent" or "neutral" },
            p.badge { text = rate } },
        status_tone = enabled and feed.error and "warning" or nil,
        quick_actions = enabled and { p.action { label = "刷新", icon = "Refresh",
            loading = feed.cancel ~= nil, disabled = waiting, on_click = function() actions.refresh(feed) end } } or nil }
end

return function(ctx, s, actions)
    -- 每次挂载独立保留输入。只有点添加时才联网，修改地址或关闭页面会取消请求。
    local value, cancel, choices, problem, added, page = ""
    local function edit(text)
        if cancel then cancel(); cancel = nil end
        value, choices, problem, added = text, nil, nil, nil
        ctx.session:set {}
    end
    local function add(address)
        if cancel then return end
        local url, err = model.check_url(ctx.settings.feeds, address)
        choices, problem, added = nil, err, nil
        if not url then return ctx.session:set {} end
        cancel = fetch(url, nil, function(data, why)
            cancel = nil
            -- 会话先失效，关闭回调才会排队取消请求。
            if not ctx.session:is_open() then return end
            local list = ctx.settings.feeds
            if not data then problem = why
            elseif data.links then choices = data.links
            else
                -- 回执期间设置可能被外部修改。再次查重，只向最新数组追加，复用本次验证结果。
                local valid, msg = model.check_url(list, url)
                if not valid then problem = msg
                else
                    local items, id = {}, ctx.new_id()
                    for i, v in ipairs(list) do items[i] = v end
                    items[#items + 1] = { id = id, url = url, enabled = true }
                    s.verified = { id = id, url = url, data = data }
                    if pcall(ctx.config.commit, { settings = { feeds = items } }) then
                        value, added = "", { id = id, count = #data.items, title = data.title }
                    else
                        s.verified, problem = nil, "无法保存订阅，请重试"
                    end
                end
            end
            ctx.session:set {}
        end)
        if not cancel then problem = "请求启动失败" end
        ctx.session:set {}
    end
    local function quick()
        if s.invalid == "list" then
            return p.error { title = "订阅列表格式错误，请检查配置", message = "已暂停同步，原有记录不会被覆盖。" }
        end
        -- 输入框失焦会先刷新页面，使用命名动作接收紧跟着的添加点击。
        local routes = page.actions
        routes.address, routes.subscribe = edit, function() add(value) end
        routes.cancel = function() edit(value) end
        local nodes = {
            p.filter_bar { id = "quick", gap = "sm", children = {
                p.text { id = "address", label = "订阅地址或网站首页", value = value,
                    placeholder = "粘贴 RSS、Atom 地址或网站域名", on_change = "address" },
                p.action { label = "添加订阅", icon = "Add", style = "primary", loading = cancel ~= nil, on_click = "subscribe" },
                p.action { label = "取消", visible = cancel ~= nil, on_click = "cancel" },
            } },
        }
        if problem then
            nodes[#nodes + 1] = p.callout { title = problem, tone = "warning" }
        elseif choices then
            nodes[#nodes + 1] = p.text { value = "网站提供以下订阅源，选择一个添加：" }
            for _, link in ipairs(choices) do
                nodes[#nodes + 1] = p.row { title = link.title ~= "" and link.title or "订阅源",
                    description = link.url, trailing = p.action { label = "添加", icon = "Add",
                        on_click = function() add(link.url) end } }
            end
        elseif added then
            for _, v in ipairs(ctx.settings.feeds) do
                if v.id == added.id then
                    local name = added.title ~= "" and added.title or "订阅源"
                    nodes[#nodes + 1] = p.callout { title = "已添加 " .. name .. " · 载入 " .. added.count .. " 篇", tone = "positive" }
                end
            end
        end
        nodes[#nodes + 1] = p.text { value = "首次同步不提醒。地址保存在本机设置中，请勿粘贴含密钥的链接。" }
        return p.card { title = "快速添加", gap = "sm", children = nodes }
    end
    local list = f.entities { key = "feeds", title = "我的订阅", add_label = "手动配置", add_style = "secondary",
        searchable = true, toggleable = true, reorderable = true, editor = editor(ctx),
        item = function(v) return source_row(v, s, actions) end }
    local times = f.bind { id = "quiet", fields = {
        f.time_picker("quiet_start", "开始静默"), f.time_picker("quiet_end", "结束静默"),
    }, values = function() return { quiet_start = ctx.settings.quiet_start, quiet_end = ctx.settings.quiet_end } end,
        on_change = function(key, time)
            if time == "" then ctx.config.reset(key) else ctx.config.set(key, time) end
        end }
    s.session = ctx.session
    page = f.page { close = function()
        if cancel then cancel() end
        if s.session == ctx.session then s.session = nil end
    end, tabs = {
        { id = "feeds", title = "订阅源", children = {
            quick,
            function()
                local issue = model.warning
                if s.invalid == "url" then
                    issue = "有订阅地址无效或重复，请编辑修正。修正前已读状态仅在本次运行中保留。"
                end
                if issue then return p.callout { title = issue, tone = "warning" } end
            end,
            function(c, ui)
                if s.invalid == "list" then return end
                local sources = list(c, ui)
                if cancel then return p.stack { disabled = true, children = { sources } } end
                return sources
            end,
            p.row { title = "按源调整提醒", description = "编辑订阅可改名称、刷新间隔与关键词。排除词优先，留空匹配全部。仅收录的文章仍计入未读。" },
        } },
        { id = "options", title = "刷新与提醒", children = {
            p.settings_section { title = "后台刷新", keys = { "interval" } },
            p.settings_section { title = "新文章提醒", keys = { "notify", "alert_content", "alert_click", "duration" } },
            f.compose(p.section, { title = "静默时段", description = "按电脑本地时间，可跨午夜。起止相同表示全天静默，只记未读，不补发提醒。",
                children = { p.setting { key = "quiet" },
                    function(c, ui) if c.settings.quiet then return times(c, ui) end end } }),
            p.row { title = "提醒等级与声音", description = "在「渠道与诊断」中分别设置普通提醒和特别关注的显示方式与声音。" },
        } },
        { id = "display", title = "阅读与外观", children = {
            p.settings_section { title = "灵动岛", keys = { "compact", "start_tab", "accent" } },
            p.row { title = "阅读与跳转", description = "点标题读摘要，点「原文」用默认浏览器打开文章。阅读后标为已读，可在摘要页改回未读。" },
        } },
    } }(ctx)
    return page
end
