local http, rss = require "island.http", require "island.rss"

local function validator(s)
    -- 响应头是字节串；只把可打印的值交还给宿主作为请求头。
    return s and s:match("^[ -~]+$")
end

local function retry_after(s)
    if not s then return end
    if s:match("^%d+$") then
        local seconds = tonumber(s)
        if seconds and seconds < math.huge then return os.time() + seconds end
        return
    end
    return rss.date(s)
end

local redirect = { [301] = true, [302] = true, [303] = true, [307] = true, [308] = true }

-- 后台刷新、快速添加和测试连接共用校验与取消路径。仅向上次返回正文的地址回传缓存头。
return function(url, cache, done)
    -- 逐跳解析相对地址，整条重定向链共用宿主默认的十秒超时。
    local cancel, visited, clock = nil, {}, island.clock { position_ms = 0 }
    local function send(target, timeout)
        visited[target] = true
        local headers = { Accept = "application/rss+xml, application/atom+xml, application/xml, text/xml, */*;q=0.5" }
        if cache and cache.endpoint == target then
            headers["If-None-Match"], headers["If-Modified-Since"] = cache.etag, cache.modified
        end
        cancel = http.request_async({
            url = target, headers = headers, accept_encoding = "", timeout_ms = timeout,
        }, function(reply, err)
            if not reply then return done(nil, err == "timeout" and "连接超时" or "网络连接失败") end
            local code, h = reply.status, reply.headers
            if redirect[code] then
                local next_url = rss.source(h.location, target)
                if not next_url or visited[next_url] or (target:match("^https:") and next_url:match("^http:")) then
                    return done(nil, "请检查重定向地址")
                end
                local left = math.ceil(10000 - clock:now_ms())
                if left <= 0 then return done(nil, "连接超时") end
                if not send(next_url, left) then done(nil, "请求启动失败") end
                return
            end
            if code == 304 and (headers["If-None-Match"] or headers["If-Modified-Since"]) then
                return done({ unchanged = true })
            end
            if code ~= 200 then
                return done(nil, "HTTP " .. code, retry_after(h["retry-after"]))
            end
            local data = rss.parse(reply.body, target)
            if not data then return done(nil, "未找到有效的 RSS 或 Atom 订阅源") end
            data.endpoint, data.etag, data.modified = target, validator(h.etag), validator(h["last-modified"])
            done(data)
        end)
        return cancel
    end
    if not send(url) then return end
    -- 重定向会替换取消函数；宿主保证取消后不再投递回调。
    return function() cancel() end
end
