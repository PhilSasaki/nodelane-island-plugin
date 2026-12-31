-- 岛的界面：胶囊只报当前工作与待确认数，展开体三页分别是工作、待确认、豆包。
local p = require "island.presentation"
local ui = island.ui

local M = {}

local state_label = { running = "进行中", waiting = "等待", done = "完成", failed = "失败" }
local state_icon = { running = "Sync", waiting = "QuietHours", done = "Save", failed = "Error" }

local function first_running(tasks)
    for _, task in ipairs(tasks or {}) do
        if task.state == "running" or task.state == "waiting" then return task end
    end
end

local function one_line(text)
    return (tostring(text or ""):gsub("[\r\n]+", " "))
end

local function work_page(s, actions)
    local tasks = s.tasks or {}
    if #tasks == 0 then
        return ui.vstack {
            key = "work-empty", spacing = 4,
            ui.text("还没有工作项", { style = "subtitle" }),
            ui.text("把本机 AI 的进度 POST 到 /v1/work", { style = "caption" }),
        }
    end
    local items = { key = "tasks" }
    for index, task in ipairs(tasks) do
        if index > 6 then break end
        items[#items + 1] = {
            key = task.id, title = one_line(task.title), icon = state_icon[task.state] or "Sync",
            subtitle = task.detail and one_line(task.detail) or nil,
            trailing = state_label[task.state] or task.state,
        }
    end
    return ui.list(items)
end

local function ask_row(ask, actions)
    local children = { spacing = 6 }
    children[#children + 1] = ui.text(one_line(ask.title), { style = "subtitle", frame = { max_w = 320 } })
    if ask.detail then
        children[#children + 1] = ui.text(one_line(ask.detail), { style = "caption", lines = 2 })
    end
    children[#children + 1] = ui.hstack {
        spacing = 8,
        ui.button(ui.text("批准"), function() actions.decide(ask.id, "approved") end, {
            key = "approve:" .. ask.id, accessible_name = "批准 " .. one_line(ask.title), style = "plain",
        }),
        ui.button(ui.text("拒绝"), function() actions.decide(ask.id, "rejected") end, {
            key = "reject:" .. ask.id, accessible_name = "拒绝 " .. one_line(ask.title), style = "plain",
        }),
    }
    return ui.vstack(children)
end

local function ask_page(s, actions)
    local asks = s.asks or {}
    if #asks == 0 then
        return ui.text("没有待确认的事项", { key = "asks-empty", style = "subtitle" })
    end
    local rows = { key = "asks", spacing = 8 }
    rows[#rows + 1] = ask_row(asks[1], actions)
    if #asks > 1 then
        rows[#rows + 1] = ui.text("还有 " .. (#asks - 1) .. " 条待确认", { key = "asks-more", style = "caption" })
    end
    return ui.vstack(rows)
end

local function doubao_page(s, actions)
    local data = s.doubao or {}
    local rows = { key = "doubao", spacing = 6 }
    if data.linked then
        rows[#rows + 1] = ui.text(data.plan and ("豆包 · " .. data.plan) or "豆包",
            { key = "doubao-plan", style = "subtitle" })
        local parts = {}
        for _, window in ipairs(data.windows or {}) do
            parts[#parts + 1] = string.format("%s剩 %d%%", window.label, math.floor(window.left * 100 + 0.5))
        end
        rows[#rows + 1] = ui.text(#parts > 0 and table.concat(parts, " · ") or "暂无额度读数",
            { key = "doubao-windows", style = "caption", lines = 2 })
    else
        rows[#rows + 1] = ui.text("豆包未接入", { key = "doubao-state", style = "subtitle" })
        rows[#rows + 1] = ui.text(one_line(data.error) ~= "" and one_line(data.error)
            or "在设置里粘贴豆包 Cookie，即可显示套餐与额度。",
            { key = "doubao-hint", style = "caption", lines = 2 })
    end
    rows[#rows + 1] = ui.text(s.bridge or "127.0.0.1:4571", { key = "bridge-addr", style = "caption" })
    rows[#rows + 1] = ui.hstack {
        key = "doubao-actions", spacing = 8,
        ui.button(ui.text("打开设置"), actions.open_settings, {
            key = "doubao-settings", accessible_name = "打开插件设置", style = "plain",
        }),
        ui.button(ui.text("刷新"), actions.refresh_doubao, {
            key = "doubao-refresh", accessible_name = "刷新豆包额度", style = "plain",
        }),
    }
    return ui.vstack(rows)
end

function M.build(s, actions)
    local asks = s.asks or {}
    local running = first_running(s.tasks)
    local title = running and running.title or nil
    if not title then title = #asks > 0 and ("待确认 " .. #asks) or "AI 工作桥" end
    return p.activity {
        size = "l", header_height = 0, icon = "Sync", compact_title = true,
        title = one_line(title),
        status = #asks > 0 and p.chip { key = "ask-chip", text = #asks .. " 待确认", icon = "QuietHours" } or nil,
        bottom = ui.pager {
            key = "pages", initial_page = s.page or 1,
            on_change = function(page) actions.set_page(page) end,
            work_page(s, actions),
            ask_page(s, actions),
            doubao_page(s, actions),
        },
    }
end

-- 待确认提醒：只报标题和说明，操作留在展开体的待确认页，点击整条直达那一页。
function M.ask_alert(ask)
    return p.feedback { kind = "warning", title = one_line(ask.title), subtitle = one_line(ask.detail) }
end

function M.notice_alert(title, detail)
    return p.feedback { kind = "info", title = one_line(title), subtitle = one_line(detail) }
end

return M
