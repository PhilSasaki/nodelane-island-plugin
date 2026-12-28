-- 单场记录和可单独清理的队徽缓存分开存放，不保存赛中比分。
local ffi = require "ffi"
ffi.cdef [[
    uint32_t __stdcall GetEnvironmentVariableW(const uint16_t *, uint16_t *, uint32_t);
    int __stdcall SHCreateDirectoryExW(void *, const uint16_t *, void *);
    void *__stdcall CreateFileW(const uint16_t *, uint32_t, uint32_t, void *, uint32_t, uint32_t, void *);
    int __stdcall GetFileSizeEx(void *, int64_t *);
    int __stdcall ReadFile(void *, void *, uint32_t, uint32_t *, void *);
    int __stdcall WriteFile(void *, const void *, uint32_t, uint32_t *, void *);
    int __stdcall CloseHandle(void *);
    int __stdcall MoveFileExW(const uint16_t *, const uint16_t *, uint32_t);
    uint32_t __stdcall GetLastError(void);
]]
local win, shell = ffi.load("kernel32"), ffi.load("shell32")
local invalid = ffi.cast("void *", -1)
local M = {}

local function append(buf, n, ascii)
    for i = 1, #ascii do buf[n + i - 1] = ascii:byte(i) end
    buf[n + #ascii] = 0
    return buf
end

local function path(suffix)
    local buf = ffi.new("uint16_t[32768]")
    local key = append(ffi.new("uint16_t[13]"), 0, "LOCALAPPDATA")
    local n = win.GetEnvironmentVariableW(key, buf, 32768)
    if n == 0 or n + #suffix >= 32768 then return end
    return append(buf, n, suffix)
end

local dir = path([[\Island\state]])
local file = path([[\Island\state\football.tsv]])
local tmp = path([[\Island\state\football.tsv.tmp]])
local cache = [[\Island\state\football\crests]]
local crestDir = path(cache)
local flags = { y = true, n = false }

local function read(name, limit)
    if not name then return end
    local h = win.CreateFileW(name, 0x80000000, 1, nil, 3, 0x80, nil)
    if h == invalid then return nil, win.GetLastError() end
    local size = ffi.new("int64_t[1]")
    if win.GetFileSizeEx(h, size) == 0 or size[0] > limit then
        win.CloseHandle(h)
        return
    end
    local buf, n = ffi.new("uint8_t[?]", tonumber(size[0])), ffi.new("uint32_t[1]")
    local ok = win.ReadFile(h, buf, ffi.sizeof(buf), n, nil)
    win.CloseHandle(h)
    if ok ~= 0 and n[0] == ffi.sizeof(buf) then return ffi.string(buf, n[0]) end
end

-- 先完整写临时文件再原子替换，避免留下半张图片或丢失防剧透和去重记录。
local function write(folder, name, temp, data)
    if not temp then return false end
    shell.SHCreateDirectoryExW(nil, folder, nil)
    local h = win.CreateFileW(temp, 0x40000000, 0, nil, 2, 0x80, nil)
    if h == invalid then return false end
    local n = ffi.new("uint32_t[1]")
    local ok = win.WriteFile(h, data, #data, n, nil)
    win.CloseHandle(h)
    return ok ~= 0 and n[0] == #data and win.MoveFileExW(temp, name, 9) ~= 0
end

function M.crest(id)
    -- 与宿主图片解码的 32 MiB 输入上限一致。
    return read(path(cache .. "\\" .. id .. ".png"), 32 * 1024 * 1024)
end

function M.saveCrest(id, data)
    local name = cache .. "\\" .. id .. ".png"
    return write(crestDir, path(name), path(name .. ".tmp"), data)
end

function M.load()
    local data, code = read(file, 131071)
    if code == 2 or code == 3 then return {} end
    if not data then return end
    local records = {}
    for line in data:gmatch("[^\n]+") do
        -- 旧版六列记录没有星标；预约仍然只代表开球提醒。
        if line:match("\t%d+$") then line = line .. "\t-" end
        local id, date, book, hide, plan, sent, star =
            line:match("^([%w._%-]+:%d+)\t(%d+)\t([yn-])\t([yn-])\t(%w+)\t(%d+)\t([yn-])$")
        if not id or #date > 10 or #plan > 10 or #sent > 10 then return end
        records[id] = { date = tonumber(date), book = flags[book], hide = flags[hide],
            plan = plan ~= "none" and plan or nil, sent = tonumber(sent), star = flags[star] }
    end
    return records
end

local function flag(value)
    if value == nil then return "-" end
    return value and "y" or "n"
end

function M.save(records, now)
    if not tmp then return false end
    local rows = {}
    for id, r in pairs(records) do
        if r.date >= now - 90 * 86400 then
            rows[#rows + 1] = table.concat({ id, r.date, flag(r.book), flag(r.hide),
                r.plan or "none", r.sent or 0, flag(r.star) }, "\t") .. "\n"
        else
            records[id] = nil
        end
    end
    local data = table.concat(rows)
    if #data >= 131072 then return false end
    return write(dir, file, tmp, data)
end

return M
