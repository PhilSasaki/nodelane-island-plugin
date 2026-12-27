local rss = require "island.rss"
local M = { modes = { updates = "普通提醒", priority = "特别关注", mute = "仅收录" } }

local function trim(s)
    return type(s) == "string" and s:match("^%s*(.-)%s*$") or ""
end

function M.check_url(list, value, id)
    if not M.valid(list) then return nil, "请检查订阅列表" end
    -- 快速添加允许只粘贴域名，手动编辑和网络返回的地址仍走完整的 URL 校验。
    if not id and value:match("^%s*[%w%-]+%.[%w%-]") then
        value = "https://" .. trim(value)
    end
    local url = rss.source(value)
    if not url then return nil, "请填写不含账号密码的 HTTP 或 HTTPS 地址" end
    for _, v in ipairs(list) do
        if v.id ~= id and rss.source(v.url) == url then return nil, "这个地址已在订阅列表中" end
    end
    return url
end

local function valid_words(words)
    if words == nil then return true end
    if type(words) ~= "table" then return false end
    for i, word in pairs(words) do
        if type(i) ~= "number" or trim(word) == "" then return false end
    end
    return true
end

-- 手动编辑与外部配置共用校验。切换到仅收录后，隐藏的关键词仍会随草稿一起保存。
function M.check_fields(v)
    if v.name ~= nil and (type(v.name) ~= "string" or v.name:find("%c")) then
        return { name = "请填写单行名称" }
    end
    local n = v.interval
    if n ~= nil and (type(n) ~= "number" or n % 1 ~= 0 or n < 0) then
        return { interval = "请填写正整数秒数，或填 0 跟随默认" }
    end
    if not valid_words(v.include) or not valid_words(v.exclude) then
        return "请检查提醒关键词，不能包含空白词条"
    end
end

-- custom 可以在宿主外手动修改。结构错误时禁止用空列表覆盖设置或阅读记录。
function M.valid(list)
    if type(list) ~= "table" then return false end
    -- 宿主只给空容器保留类型标记。外部误写为 {} 时不能按「删除全部」处理。
    local mt = getmetatable(list)
    if not next(list) and mt and mt.__island_array == false then return false end
    local ids, count = {}, 0
    for i, v in pairs(list) do
        if type(i) ~= "number" or type(v) ~= "table" or trim(v.id) == "" or ids[v.id]
            or type(v.url) ~= "string" or M.check_fields(v)
            or (v.enabled ~= nil and type(v.enabled) ~= "boolean")
            or (v.mode ~= nil and not M.modes[v.mode])
            or (v.in_summary ~= nil and type(v.in_summary) ~= "boolean")
            or (v.use_color ~= nil and type(v.use_color) ~= "boolean")
            or (v.color ~= nil and (type(v.color) ~= "string" or not v.color:match("^#%x%x%x%x%x%x$"))) then return false end
        ids[v.id], count = true, count + 1
    end
    for i = 1, count do if not list[i] then return false end end
    return true
end

function M.name(feed)
    local name = trim(feed.config.name)
    if name ~= "" then return name end
    return feed.title or feed.host
end

function M.should_notify(cfg)
    if not cfg.notify or not cfg.quiet then return cfg.notify end
    local now, a, b = os.date("%H:%M"), cfg.quiet_start, cfg.quiet_end
    -- 开始包含、结束不包含。相同时间表示全天静默。
    if a < b then return now < a or now >= b end
    return now >= b and now < a
end

local function contains(text, words)
    for _, word in ipairs(words or {}) do
        if text:find(trim(word):lower(), 1, true) then return true end
    end
    return false
end

function M.channel(item)
    local v = item.feed.config
    if v.mode == "mute" then return end
    local text = (v.in_summary and item.title .. "\n" .. item.summary or item.title):lower()
    if contains(text, v.exclude) then return end
    if not v.include or #v.include == 0 or contains(text, v.include) then return v.mode or "updates" end
end

-- 一行一个源，每篇文章用一个已读位和 32 位十六进制标识。空源也要记录首次成功。
local function decode(raw)
    if raw == "" then return {} end
    if not raw or raw:sub(1, 3) ~= "v1\n" or raw:sub(-1) ~= "\n" then return end
    local history = {}
    for line in raw:sub(4):gmatch("([^\n]*)\n") do
        local key, seen = line:sub(1, 32), {}
        if #key ~= 32 or history[key] or not line:match("^[%da-f]+$") or (#line - 32) % 33 ~= 0 then return end
        for i = 33, #line, 33 do
            local flag, id = line:sub(i, i), line:sub(i + 1, i + 32)
            if (flag ~= "1" and flag ~= "0") or seen[id] ~= nil then return end
            seen[id] = flag == "1"
        end
        history[key] = seen
    end
    return history
end

local stored
function M.load()
    stored = rss.history()
    local history = decode(stored)
    if not history then
        stored = nil
        M.warning = "无法读取本机记录，仅在本次运行内保存已读状态"
    end
    return history or {}
end

function M.save(feeds)
    if not stored then return end
    local parts = { "v1\n" }
    for key, feed in pairs(feeds) do
        if feed.seen then
            parts[#parts + 1] = key
            for id, unread in pairs(feed.seen) do parts[#parts + 1] = (unread and "1" or "0") .. id end
            parts[#parts + 1] = "\n"
        end
    end
    local raw = table.concat(parts)
    if raw == stored or (stored == "" and raw == "v1\n") then return end
    if rss.history(raw) then stored, M.warning = raw, nil
    else M.warning = "保存已读记录失败，重启后可能重复提醒" end
end

function M.receive(feed, data, pending)
    local seen, changed, dates = feed.seen or {}, not feed.seen, {}
    for _, old in ipairs(feed.items) do dates[old.id] = old.sort_time end
    for _, item in ipairs(data.items) do
        item.feed, item.key = feed, feed.key .. item.id
        item.sort_time = item.time or dates[item.id] or feed.checked
        -- false 表示见过且已读，nil 才是首次出现。首轮历史文章默认已读。
        if seen[item.id] == nil then
            seen[item.id], changed = feed.seen ~= nil, true
            if feed.seen and pending then pending[item.key] = true end
        end
    end
    feed.title = data.title ~= "" and data.title or nil
    feed.seen, feed.items = seen, data.items
    feed.endpoint, feed.etag, feed.modified = data.endpoint, data.etag, data.modified
    return changed
end

function M.unread(item)
    return item.feed.seen[item.id]
end

return M
