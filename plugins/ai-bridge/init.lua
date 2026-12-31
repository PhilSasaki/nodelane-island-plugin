--[[
==IslandPlugin==
@id          ai-bridge
@name        AI 工作桥
@description 本机 AI 通过 127.0.0.1 上的 HTTP 把任务、进度和待确认推到岛上，同时展示豆包接入状态与额度。
@version     0.1.0
@author      NodeLane
@api         1
@min_host    0.4.16
@icon        ai-bridge.store/icon.png
@tags        效率 AI 开发
==/IslandPlugin==

==Settings==
[port]
type = "number"
label = "桥接端口"
description = "只在 127.0.0.1 上监听，改端口后本机 AI 的推送地址要同步修改。"
default = 4571
min = 1024
max = 65535
step = 1

[allow_lan]
type = "toggle"
label = "允许局域网访问"
description = "开启后监听 0.0.0.0，同网段设备也能推送；建议同时设置访问令牌。"
default = false

[keep_done]
type = "slider"
label = "已结束工作项保留"
description = "完成或失败的工作项在岛上保留的时长，待确认事项按各自有效期落定。"
default = 10
min = 1
max = 120
step = 1
unit = "分钟"

[bridge]
type = "custom"
label = "桥接凭据"
default = {}

[doubao]
type = "custom"
label = "豆包接入"
default = {}
==/Settings==

==Channels==
[work]
label = "AI 工作"
description = "本机 AI 的任务进度与待确认事项。"
kind     = "activity"
resident = "always"

[ask]
label = "AI 待确认"
description = "AI 需要批准或拒绝时提醒。"
kind  = "alert"
level = "banner"

[notice]
label = "AI 通知"
description = "AI 推过来的短提示。"
kind  = "alert"
level = "peek"
==/Channels==
]]

local json = require "island.json"
local net = require "net"
local proto = require "proto"
local work = require "work"
local views = require "views"
local doubao = require "doubao"
local prefs = require "prefs"

local VERSION = "0.1.0"
-- 宿主没有可等待的套接字句柄，桥只能按固定间隔做非阻塞轮询；每次 tick 只处理少量连接并立刻返回，
-- 200 ms 间隔在可接受延迟内把唤醒次数压到最低。
local POLL_MS = 200
local MAX_FAILURES = 5

local settings = island.settings

local function integer(value, fallback, min, max)
    local number = tonumber(value)
    if not number or number ~= number then return fallback end
    number = math.floor(number)
    if number < min or number > max then return fallback end
    return number
end

local port = integer(settings.port, 4571, 1024, 65535)
local keep = integer(settings.keep_done, 10, 1, 120) * 60

local function secret(slot)
    if type(slot) ~= "string" or slot == "" then return nil end
    local ok, value = pcall(island.secrets.get, slot)
    if ok and type(value) == "string" and value ~= "" then return value end
end

local bridge_settings = type(settings.bridge) == "table" and settings.bridge or {}
local token = secret(bridge_settings.token) or ""

local state = work.new(os.time())
local asked = {}
local page = 1
local clock = 0
local last_notice = 0
local failures = 0
local act, server, reason, timer

local actions = {}

function actions.set_page(value)
    if type(value) == "number" and value >= 1 and value <= 3 then page = value end
end

function actions.open_settings()
    island.open_settings()
end

local publish

function actions.refresh_doubao()
    doubao.read(true, publish)
end

local function dismiss(id)
    local handle = asked[id]
    if not handle then return end
    asked[id] = nil
    pcall(function() handle:dismiss() end)
end

function actions.decide(id, decision)
    local ask, err = work.decide(state, id, decision, os.time())
    if not ask then
        island.log.warn("AI 工作桥无法落定待确认", tostring(id), tostring(err))
        return
    end
    dismiss(id)
    publish()
end

publish = function()
    if not act then return end
    local address
    if server then
        address = server.host .. ":" .. server.port
    else
        address = "未监听 · " .. (reason == "bind" and "端口被占用" or tostring(reason))
    end
    local ok, err = pcall(function()
        act:set {
            tasks = work.list(state),
            asks = work.pending(state, os.time()),
            doubao = doubao.snapshot(),
            bridge = address,
            page = page,
        }
    end)
    if not ok then island.log.warn("AI 工作桥刷新界面失败", tostring(err)) end
end

local function open_asks()
    actions.set_page(2)
    publish()
    if act then island.expand(act) end
end

local function raise_ask(ask)
    local handle
    handle = island.alert {
        id = "ask:" .. ask.id,
        channel = "ask",
        view = function() return views.ask_alert(ask) end,
        on_click = open_asks,
        on_end = function()
            if asked[ask.id] == handle then asked[ask.id] = nil end
        end,
    }
    asked[ask.id] = handle
end

-- 待确认集合是唯一事实来源：新出现的气泡提醒，落定或过期的收掉，Lua 侧不另存状态机。
local function sync_asks(now)
    local pending = work.pending(state, now)
    local seen = {}
    for _, ask in ipairs(pending) do
        seen[ask.id] = true
        if not asked[ask.id] then raise_ask(ask) end
    end
    for id in pairs(asked) do
        if not seen[id] then dismiss(id) end
    end
end

local function push_notice(title, detail)
    local now = os.time()
    if now - last_notice < 2 then return nil, "too_frequent" end
    last_notice = now
    island.alert {
        id = "notice:" .. string.format("%d", now),
        channel = "notice",
        view = function() return views.notice_alert(title, detail) end,
        duration = 6,
    }
    return true
end

local function serve(request)
    local status, body = proto.route({
        json = json, work = state, doubao = doubao, token = token, keep = keep,
        notify = push_notice, version = VERSION,
        now = function() return os.time() end,
    }, request)
    local ok, err = pcall(function()
        sync_asks(os.time())
        publish()
    end)
    if not ok then island.log.warn("AI 工作桥同步界面失败", tostring(err)) end
    return status, body
end

server, reason = net.start {
    host = settings.allow_lan and "0.0.0.0" or "127.0.0.1",
    port = port,
    route = serve,
    parse = proto.parse,
    on_error = function(message) island.log.warn("AI 工作桥路由异常", message) end,
}

if not server then
    island.log.warn("AI 工作桥未监听端口 " .. port .. "（" .. tostring(reason) .. "）")
end

act = island.activity {
    id = "work",
    channel = "work",
    state = {},
    view = function(s) return views.build(s, actions) end,
}

island.preferences { mount = prefs.mount }

-- 展开时顺手刷一次豆包读数；限频和去重都在 doubao 里，展开本身不会连发请求。
island.on("presentation", function(id, presentation)
    if id == "work" and presentation == "expanded" then doubao.read(false, publish) end
end)

island.on("unload", function()
    if timer then
        pcall(timer)
        timer = nil
    end
    if server then
        pcall(function() server:close() end)
        server = nil
    end
    for id in pairs(asked) do dismiss(id) end
    doubao.stop()
end)

publish()

timer = island.every(POLL_MS, function()
    if not server then return end
    clock = clock + POLL_MS
    local ok, err = pcall(function() server:tick(clock) end)
    if ok then
        failures = 0
        return
    end
    failures = failures + 1
    if failures == MAX_FAILURES then
        island.log.warn("AI 工作桥轮询连续失败，已停止监听", tostring(err))
        pcall(function() server:close() end)
        server, reason = nil, "轮询失败"
        publish()
        if timer then
            pcall(timer)
            timer = nil
        end
    end
end)
