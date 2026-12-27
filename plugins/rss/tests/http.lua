-- 本地回放传输和时钟。解析、已读文件、页面和交互仍走真实模块与宿主。
local rss = require "island.rss"
local now = os.time { year = 2026, month = 12, day = 27, hour = 22, min = 59, sec = 0 }
local date, pending, timers = os.date, {}, {}
local opened, fail_start, fail_open
os.time = function() return math.floor(now) end
os.date = function(fmt, t) return date(fmt, t or os.time()) end
rss.open = function(url)
    if fail_open then fail_open = nil; return nil, "unavailable" end
    opened = url
    return 1
end
island.after = function(ms, fn)
    assert(ms > 0)
    local job = { due = now + ms / 1000, fn = fn }
    timers[job] = true
    return { cancel = function() timers[job] = nil end }
end

local function tick(seconds)
    local target = now + seconds
    while true do
        local job
        for t in pairs(timers) do
            if t.due <= target and (not job or t.due < job.due) then job = t end
        end
        if not job then break end
        timers[job], now = nil, job.due
        job.fn()
    end
    now = target
end

island.on("step", function(input)
    local cmd, key, body = input:match("^(%S+)%s*(%S*)%s*(.*)$")
    if cmd == "tick" then tick(tonumber(key))
    elseif cmd == "idle" then assert(not next(pending) and not next(timers))
    elseif cmd == "pending" then
        local n = 0
        for _ in pairs(pending) do n = n + 1 end
        assert(n == tonumber(key), "并发请求数 " .. n)
    elseif cmd == "waiting" then assert(pending[key])
    elseif cmd == "absent" then assert(not pending[key])
    elseif cmd == "opened" then assert(opened == key); opened = nil
    elseif cmd == "unopened" then assert(not opened)
    elseif cmd == "fail-open" then fail_open = true
    elseif cmd == "fail-start" then fail_start = key
    elseif cmd == "cached" then
        local h = pending[key].headers
        assert(h["If-None-Match"] == '"v1"' and h["If-Modified-Since"] == "Tue, 03 Jun 2003 09:39:21 GMT")
    elseif cmd == "clean" then
        local h = pending[key].headers
        assert(not h["If-None-Match"] and not h["If-Modified-Since"])
    else
        local job = assert(pending[key], "缺少请求 " .. key)
        pending[key] = nil
        if cmd == "timeout" then job.done(nil, "timeout")
        else
            local h = { etag = '"v1"', ["last-modified"] = "Tue, 03 Jun 2003 09:39:21 GMT" }
            if cmd == "302" then h.location = body end
            if cmd == "429" then h["retry-after"] = body end
            job.done({ status = tonumber(cmd), headers = h, body = body })
        end
    end
    island.activity { id = "receipt" }
end)

return { request_async = function(opts, done)
    assert(not opts.body and not opts.follow_redirects)
    local key = assert(opts.url:match("^https://example%.org/(.*)$"))
    if key == fail_start then fail_start = nil; return nil, "unavailable" end
    assert(not pending[key])
    pending[key] = { headers = opts.headers, done = done }
    return function() pending[key] = nil end
end }
