--[[
==IslandPlugin==
@id          devices
@name        显示与设备
@description 显示蓝牙与 2.4G 无线鼠标、键盘、耳机、手柄等设备电量，提示连接和断开，可自定义设备名称、图标和显示数量
@version     0.5.16
@author      NodeLane
@api         1
@min_host    0.4.15
@icon        devices.store/icon.png
@tags        设备 蓝牙 电量
==/IslandPlugin==

==Settings==
[accent]
type = "color"
label = "设备强调色"
default = "#0A84FF"

[display_count]
type = "select"
label = "收起时最多显示"
description = "横排和侧边竖排共用此上限。横排按读数宽度显示，放不下的设备记入 +N。展开列表不受影响。"
default = 2
options = [
    { value = 1, label = "1 台" },
    { value = 2, label = "2 台" },
    { value = 3, label = "3 台" },
    { value = 4, label = "4 台" },
]

[show_numbers]
type = "toggle"
label = "显示数字"
description = "在横排收起时的电量环旁显示百分比。侧边竖排只显示图标和电量环。"
default = true

[auto_refresh]
type = "toggle"
label = "自动刷新"
description = "按刷新间隔定时读取蓝牙和 2.4G 无线设备电量；关闭后仅在设备接入、断开或手动刷新时更新。"
default = true

[refresh_interval]
type = "select"
label = "自动刷新间隔"
description = "仅在开启自动刷新时生效。"
default = 30
options = [
    { value = 15, label = "15 秒" },
    { value = 30, label = "30 秒" },
    { value = 60, label = "1 分钟" },
    { value = 300, label = "5 分钟" },
]

[monitor_case]
type = "toggle"
label = "自动读取充电仓"
description = "需开启自动刷新。监听 X5 Pro 状态通知，有仓电量就保存。仅在疑似入仓且缺少仓电量时快速补查，未上报时保留上次读数。"
default = true

[warning]
type = "slider"
label = "预警阈值"
description = "电量不高于此值时使用预警颜色，并触发预警提示。"
default = 25
min = 5
max = 95
step = 1
unit = "%"
gte = "critical"

[critical]
type = "slider"
label = "告警阈值"
description = "电量不高于此值时使用告警颜色，并触发告警提示。"
default = 15
min = 1
max = 90
step = 1
unit = "%"
lte = "warning"

[battery_color]
type = "color"
label = "正常电量颜色"
default = "#30D158"

[warning_color]
type = "color"
label = "预警颜色"
default = "#FF9F0A"

[critical_color]
type = "color"
label = "告警颜色"
default = "#FF453A"

[notify_connect]
type = "toggle"
label = "设备接入时提示"
description = "蓝牙或音频外设连接时在岛上提示。"
default = true

[show_disconnected]
type = "toggle"
label = "提示设备断开"
default = true

[notify_battery]
type = "toggle"
label = "电量提示"
description = "设备电量降至预警或告警阈值时提示。"
default = true

[device_options]
type = "custom"
label = "设备选项"
default = []
==/Settings==

==Channels==
[connected]
label = "设备已连接"
description = "蓝牙或音频外设连接时提示。"
kind  = "alert"
level = "banner"

[disconnected]
label = "设备已断开"
description = "蓝牙或音频外设断开时提示。"
kind  = "alert"
level = "peek"

[battery]
label = "设备电量"
description = "在灵动岛上显示已连接蓝牙与 2.4G 无线设备的电量。"
kind  = "activity"
resident = "always"

[battery_low]
label = "设备电量提醒"
description = "设备电量降至预警或告警阈值时提醒。"
kind  = "alert"
level = "banner"
==/Channels==
]]
local devices = require "island.devices"
local p = require "island.presentation"
local ffi = require "ffi"
local ui, cfg, C = island.ui, {}, island.ui.color
local color = C.text
local accent, charged, warning, critical, bolt_ink
local prefs = island.prefs

local icon_choices = {
  { value = "auto", label = "跟随设备" },
  { value = "mouse", label = "鼠标" },
  { value = "keyboard", label = "键盘" },
  { value = "gamepad", label = "手柄" },
  { value = "headphones", label = "头戴式耳机" },
  { value = "earbuds", label = "耳塞" },
  { value = "speaker", label = "音箱" },
  { value = "microphone", label = "麦克风" },
  { value = "phone", label = "手机" },
  { value = "camera", label = "摄像头" },
  { value = "bluetooth", label = "蓝牙" },
  { value = "file", label = "本地图片" },
}

-- 文件选择器返回 UTF-8 绝对路径。用宽字符 API 读取本地文件，按宿主的 32 MiB 上限交给 WIC 解码。
ffi.cdef [[
  int MultiByteToWideChar(uint32_t, uint32_t, const char *, int, uint16_t *, int);
  void *CreateFileW(const uint16_t *, uint32_t, uint32_t, void *, uint32_t, uint32_t, void *);
  int GetFileSizeEx(void *, int64_t *);
  int ReadFile(void *, void *, uint32_t, uint32_t *, void *);
  int WriteFile(void *, const void *, uint32_t, uint32_t *, void *);
  int CloseHandle(void *);
  uint32_t GetEnvironmentVariableW(const uint16_t *, uint16_t *, uint32_t);
  uint32_t GetCurrentThreadId(void);
  int SHCreateDirectoryExW(void *, const uint16_t *, void *);
  int MoveFileExW(const uint16_t *, const uint16_t *, uint32_t);
  int DeleteFileW(const uint16_t *);
  int32_t BCryptHash(void *, const void *, uint32_t, const char *, uint32_t, uint8_t *, uint32_t);
]]
local function wide(s)
  local buf = ffi.new("uint16_t[?]", #s + 1)
  if ffi.C.MultiByteToWideChar(65001, 8, s, #s, buf, #s) ~= 0 then return buf end
end

local function read_file(path, limit)
  if not path then return end
  local file = ffi.C.CreateFileW(path, 0x80000000, 5, nil, 3, 0, nil) -- 只读，共享读和原子替换
  if file == ffi.cast("void *", -1) then return end
  local length, read = ffi.new("int64_t[1]"), ffi.new("uint32_t[1]")
  local size = ffi.C.GetFileSizeEx(file, length) ~= 0 and tonumber(length[0]) or 0
  local buffer
  if size > 0 and size <= limit then
    buffer = ffi.new("uint8_t[?]", size)
    if ffi.C.ReadFile(file, buffer, size, read, nil) == 0 then buffer = nil end
  end
  ffi.C.CloseHandle(file)
  if not buffer or read[0] ~= size then return end
  return ffi.string(buffer, size)
end

local function load_image(path)
  if not path:match("^%a:[/\\]") or path:find("%z") then return end
  local bytes = read_file(wide(path), 32 * 1024 * 1024)
  if not bytes then return end
  local ok, image = pcall(ui.image_source, { bytes = bytes })
  if ok then return image end
end

-- custom 数组由用户配置，逐字段校验；默认值省略，图片只存路径。
local function device_option(id, show, values)
  local opt = { id = id }
  if show == false then opt.show = false end
  if type(values.name) == "string" and values.name:find("%S") and not values.name:find("%z") then
    opt.name = values.name
  end
  if values.icon and values.icon ~= "auto" then
    for _, choice in ipairs(icon_choices) do
      if choice.value == values.icon then opt.icon = choice.value; break end
    end
  end
  if opt.icon == "file" and type(values.path) == "string" and not values.path:find("%z") then
    opt.path = values.path
  end
  return opt
end

local options, images = {}, {}
-- 偏好会话关闭时宿主会清空 ctx.settings；运行配置只保留自己的快照。
local function configure(settings)
  for key, value in pairs(settings) do cfg[key] = value end
  -- 相同路径只解码一次，电量刷新和视图构建都不读文件。
  local previous = images
  options, images = {}, {}
  for _, value in ipairs(type(cfg.device_options) == "table" and cfg.device_options or {}) do
    if type(value) == "table" and type(value.id) == "string" then
      local opt = device_option(value.id, value.show, value)
      options[opt.id] = opt
      if opt.path then
        images[opt.path] = images[opt.path] or previous[opt.path] or load_image(opt.path)
      end
    end
  end
  -- 配置保留原始色值，读数、图标和圆环复用本次设置生成的前景。
  accent, charged = C.adaptive(cfg.accent), C.adaptive(cfg.battery_color)
  warning, critical = C.adaptive(cfg.warning_color), C.adaptive(cfg.critical_color)
  bolt_ink = C.adaptive(cfg.battery_color, { usage = "icon" })
end
configure(island.settings)

local kinds = {
  headphones = { symbol = "Headphones", label = "耳机" },
  speaker    = { symbol = "Volume",     label = "音频输出" },
  microphone = { symbol = "Mic",        label = "音频输入" },
  phone      = { symbol = "Phone",      label = "手机音频" },
  camera     = { symbol = "Video",      label = "视频设备" },
  bluetooth  = { symbol = "Bluetooth",  label = "蓝牙设备" },
  mouse      = { symbol = string.char(0xEE, 0xA5, 0xA2), label = "无线鼠标" },
  keyboard   = { symbol = string.char(0xEE, 0x9D, 0xA5), label = "无线键盘" },
  gamepad    = { symbol = string.char(0xEE, 0x9F, 0xBC), label = "无线手柄" },
  wireless   = { symbol = "Bluetooth",  label = "无线设备" },
}

local PART_KEYS = {
  { "left",  "左", "L" },
  { "right", "右", "R" },
  { "case",  "盒" },
}

local function device_model(dev)
  local name = type(dev.name) == "string" and dev.name:lower() or ""
  return name:gsub("[%s_%-]", ""), name
end

local function is_x5_pro(model)
  return model == "edifierx5pro" or model == "漫步者x5pro"
end

local function valid_part(level, x5)
  -- X5 Pro 的 0 表示该部件未上报，其他设备仍可显示真实的 0%。
  return type(level) == "number" and level >= 0 and level <= 100
    and (not x5 or (level >= 1 and level % 1 == 0))
end

local function normalize_parts(raw, x5)
  if type(raw) ~= "table" then return nil end
  local out, has_any = {}, false
  for _, spec in ipairs(PART_KEYS) do
    local key = spec[1]
    local entry = raw[key]
    local level = type(entry) == "table" and entry.battery
    if valid_part(level, x5) then
      out[key] = {
        battery = level,
        charging = type(entry.charging) == "boolean" and entry.charging or nil,
      }
      has_any = true
    end
  end
  return has_any and out or nil
end

-- 仅在收到 X5 Pro 的实际电量时加载。磁盘只保存设备 ID 的 SHA-256 摘要和盒电量。
local case_history, case_store
local function case_root()
  local buf = ffi.new("uint16_t[32768]")
  local n = ffi.C.GetEnvironmentVariableW(wide("LOCALAPPDATA"), buf, 32768)
  if n > 2 and n < 32768 and buf[1] == 58 and buf[2] == 92 then return buf end
end

local function load_cases()
  local base = case_root()
  if not base then return end
  local n = 0
  while base[n] ~= 0 do n = n + 1 end
  local function path(suffix)
    local buf = ffi.new("uint16_t[?]", n + #suffix + 1)
    ffi.copy(buf, base, 2 * n)
    for i = 1, #suffix do buf[n + i - 1] = suffix:byte(i) end
    return buf
  end
  local dir = [[\Island\state]]
  local file = dir .. [[\devices-x5-case.tsv]]
  local store = { dir = path(dir), file = path(file), temp = path(file .. "." .. ffi.C.GetCurrentThreadId() .. ".tmp"),
    bcrypt = ffi.load("bcrypt"), shell = ffi.load("shell32") }
  local seen = {}
  for line in (read_file(store.file, 4096) or ""):gmatch("([^\n]+)\n") do
    local key, value = line:match("^([0-9a-f]+)\t([1-9]%d?%d?)\r?$")
    if key and #key == 64 and not seen[key] and tonumber(value) <= 100 then
      case_history[#case_history + 1] = { id = key, battery = tonumber(value) }
      seen[key] = true
      if #case_history == 32 then break end
    end
  end
  return store
end

local function save_cases(store)
  local lines = {}
  for i, entry in ipairs(case_history) do lines[i] = entry.id .. "\t" .. entry.battery .. "\n" end
  local data, written = table.concat(lines), ffi.new("uint32_t[1]")
  store.shell.SHCreateDirectoryExW(nil, store.dir, nil)
  local file = ffi.C.CreateFileW(store.temp, 0x40000000, 0, nil, 1, 0x80, nil) -- CREATE_NEW
  if file == ffi.cast("void *", -1) then return end
  local ok = ffi.C.WriteFile(file, data, #data, written, nil)
  ffi.C.CloseHandle(file)
  if ok == 0 or written[0] ~= #data or ffi.C.MoveFileExW(store.temp, store.file, 9) == 0 then
    ffi.C.DeleteFileW(store.temp)
  end
end

local function case_key(store, id)
  -- Windows 10+ 的 BCRYPT_SHA256_ALG_HANDLE 伪句柄无需打开或关闭。
  local hash = ffi.new("uint8_t[32]")
  if store.bcrypt.BCryptHash(ffi.cast("void *", 0x41), nil, 0, id, #id, hash, 32) ~= 0 then return end
  return (ffi.string(hash, 32):gsub(".", function(c) return string.format("%02x", c:byte()) end))
end

local function remember_case(id, parts)
  if type(id) ~= "string" or not id:find("%S") then return parts end
  if not case_history then
    case_history = {}
    local ok, store = pcall(load_cases)
    if ok then case_store = store end
  end
  if case_store then
    local ok, key = pcall(case_key, case_store, id)
    if ok and key then id = key else case_store = nil end
  end
  local index
  for i, entry in ipairs(case_history) do
    if entry.id == id then index = i; break end
  end
  if parts and parts.case then
    if index and case_history[index].battery == parts.case.battery then return parts end
    if index then table.remove(case_history, index)
    elseif #case_history == 32 then table.remove(case_history, 1) end
    case_history[#case_history + 1] = { id = id, battery = parts.case.battery }
    if case_store then pcall(save_cases, case_store) end
  elseif index then
    parts = parts or {}
    parts.case = { battery = case_history[index].battery, previous = true }
  end
  return parts
end

-- 分体读数优先。连接提示或首次采样可能只有名称，不能把所有蓝牙耳机都当成耳塞。
local function is_earbuds(dev, parts)
  if parts then return true end
  if dev.kind ~= "headphones" and dev.kind ~= "bluetooth" and dev.kind ~= "wireless" then return false end
  local model, name = device_model(dev)
  if model:find("airpodsmax") or model:find("freebudsstudio")
      or model:find("头戴") or model:find("頭戴") then return false end
  if is_x5_pro(model) then return true end
  return (model:find("freeclip") or model:find("freearc") or model:find("airpods")
    or model:find("buds") or model:find("openfit") or model:find("opendots")
    or model:find("真无线") or model:find("真無線") or name:find("%f[%a]tws%f[%A]")
    or name:find("%f[%a]wf[%s%-]?%d")) ~= nil
end

-- 两只耳塞的短柄朝内，最小的 12 DIP 图标也保留中间的间隙。
local function earbud_icon(key, size, tint)
  local u = size / 20
  return ui.canvas(size, size, function(g)
    local head = { corner = 4 * u, color = tint }
    local stem = { corner = 1.25 * u, color = tint }
    g:rect(0, 2 * u, 8 * u, 8 * u, head)
    g:rect(5.5 * u, 6 * u, 2.5 * u, 12 * u, stem)
    g:rect(12 * u, 2 * u, 8 * u, 8 * u, head)
    g:rect(12 * u, 6 * u, 2.5 * u, 12 * u, stem)
  end, { key = key })
end

-- 始终按原始型号和分体读数识别设备，别名和图标只参与显示。
local function device_item(dev, kind, parts, opt)
  local original = type(dev.name) == "string" and dev.name ~= "" and dev.name or kind.label
  local id = tostring(dev.id or original)
  opt = opt or options[id] or {}
  local earbuds = is_earbuds(dev, parts)
  local icon = opt.icon or (earbuds and "earbuds" or nil)
  local symbol = (kinds[icon] or kind).symbol
  -- 偏好列表只支持系统符号；岛上和编辑预览使用双耳塞图形。
  if icon == "earbuds" then symbol = dev.bluetooth and "Bluetooth" or "Headphones" end
  return {
    id = id, source = dev, original = original, name = opt.name or original,
    icon = icon, symbol = symbol, image = images[opt.path],
    kind_label = earbuds and "真无线耳机" or dev.kind == "headphones" and "头戴式耳机" or kind.label,
    battery = dev.battery, parts = parts, charging = dev.charging == true,
    approximate = dev.approximate == true, show = opt.show ~= false,
  }
end

local function device_icon(item, key, size, tint)
  if item.icon == "file" then
    return ui.image(item.image, { key = key, size = size, fit = "contain", placeholder = "#00000000" })
  end
  if item.icon == "earbuds" then return earbud_icon(key, size, tint or C.icon) end
  return ui.symbol(item.symbol, { key = key, size = size, color = tint })
end

local function same_parts(a, b)
  if a == nil and b == nil then return true end
  if a == nil or b == nil then return false end
  for _, spec in ipairs(PART_KEYS) do
    local key = spec[1]
    local pa, pb = a[key], b[key]
    if (pa == nil) ~= (pb == nil) then return false end
    if pa and (pa.battery ~= pb.battery or pa.charging ~= pb.charging or pa.previous ~= pb.previous) then
      return false
    end
  end
  return true
end

local function preference_subtitle(item)
  local text = item.kind_label
  if item.battery then
    text = text .. " · " .. (item.approximate and "≈" or "") .. item.battery .. "%"
  end
  local parts, charging = {}, false
  for _, spec in ipairs(PART_KEYS) do
    local part = item.parts and item.parts[spec[1]]
    if part then
      parts[#parts + 1] = spec[2] .. (part.previous and " 上次 " or " ") .. part.battery .. "%"
        .. (part.charging and " 充电" or "")
      charging = charging or part.charging
    end
  end
  if #parts > 0 then text = text .. "（" .. table.concat(parts, " · ") .. "）" end
  return text .. (item.charging and not charging and " · 充电中" or "")
end

local function digest(value)
  local hash = 5381
  for i = 1, #value do
    hash = (hash * 33 + value:byte(i)) % 0x80000000
  end
  return string.format("%08x", hash)
end

local function battery_tone(level)
  if level and level <= cfg.critical then return critical end
  if level and level <= cfg.warning then return warning end
  return charged
end

local function battery_text(battery, tint)
  return ui.text(battery .. "%", { key = "bat", style = "metric", color = tint, transition = "numeric" })
end

local function battery_ring(level, tint, size, width, key, center)
  return ui.ring(level / 100, {
    key = key, frame = { w = size, h = size }, width = width, color = tint, cap = "round", center = center,
  })
end

local function bolt(key, badge)
  -- 闪电底面遮住右下角的圆环，前景按此处底色适配。展开时底面与图标一起迁移。
  return ui.zstack { key = key, surface = "neutral", ui.canvas(badge and 10 or 12, badge and 12 or 16, function(g)
    g:fill(badge and {{6.5, 1}, {1, 7}, {4.5, 7}, {3.5, 12}, {9, 5}, {5.5, 5}}
      or {{8, 0}, {0, 9}, {5, 9}, {4, 16}, {12, 6}, {7, 6}}, { color = bolt_ink })
  end) }
end

local function charging_only(id)
  -- 部分手柄只报充电状态，直接把闪电迁入读数区，不画虚假的电量环。
  return ui.symbol("BatteryCharging", { key = "bolt:" .. id, size = 22, color = charged })
end

local function compact_ring(item)
  local id = item.id
  if not item.battery and item.charging and not item.icon then return charging_only(id) end
  local tint = item.icon == "earbuds" and C.icon or accent
  local content = device_icon(item, "icon:" .. id, item.battery and 12 or 16, tint)
  if item.battery then
    content = battery_ring(item.battery, battery_tone(item.battery), 22, 3, "ring:" .. id, content)
  elseif item.charging then
    -- 只有充电状态时保留自选图标，给闪电留出空间，不画虚假的电量环。
    content = ui.zstack { frame = { w = 22, h = 22 }, content }
  end
  if not item.charging then return content end
  return ui.zstack { align = "end", content, bolt("bolt:" .. id, true) }
end

local function connection_alert(dev, kind, spec)
  local item = device_item(dev, kind, normalize_parts(dev.parts))
  spec.title, spec.icon = item.name, item.symbol
  if item.icon ~= "earbuds" and item.icon ~= "file" then return p.alert(spec) end
  -- p.alert 只接收系统符号，耳塞和本地图片沿用电量卡片的图形。
  local background = spec.background or spec.color
  return {
    compact = {
      leading = ui.hstack { spacing = p.gap.inline, device_icon(item, "icon", p.size.icon, spec.color),
        ui.text(spec.title, { key = "title", color = color.primary, transition = "fade" }) },
      trailing = spec.status,
    },
    expanded = {
      size = spec.size, center = p.titles(spec.title, spec.subtitle), trailing = spec.trailing,
      leading = ui.zstack {
        ui.canvas(52, 52, function(g)
          g:rect(0, 0, 52, 52, { corner = 14, color = background })
        end, { opacity = spec.background and 1 or 0.2 }),
        device_icon(item, "icon", 24, spec.color),
      },
    },
  }
end

local function connected_view(dev, kind)
  local compact_trailing, expanded_trailing
  local battery = dev.battery
  if battery ~= nil then
    local tone = battery_tone(battery)
    compact_trailing = battery_text(battery, tone)
    expanded_trailing = ui.hstack {
      spacing = p.gap.inline,
      ui.ring(battery / 100, { color = tone }),
      battery_text(battery, color.primary),
    }
  else
    compact_trailing = ui.text("已连接", { color = C.positive })
    expanded_trailing = ui.symbol("Check", { size = 20, color = C.positive })
  end
  return connection_alert(dev, kind, {
    size = "s", color = accent, compact_title = true,
    subtitle = "已连接 · " .. kind.label .. (dev.charging == true and " · 充电中" or ""),
    status = compact_trailing, trailing = expanded_trailing,
  })
end

local function disconnected_view(dev, kind)
  return connection_alert(dev, kind, {
    size = "s", color = color.secondary, background = p.color.surface,
    subtitle = kind.label .. "已断开连接", compact_title = true,
    status = ui.text("已断开", { color = color.tertiary }),
  })
end

local function battery_items(rows, live)
  local list = {}
  for _, dev in ipairs(rows or {}) do
    if type(dev) == "table" and dev.connected ~= false then
      local x5 = is_x5_pro(device_model(dev))
      local parts = normalize_parts(dev.parts, x5)
      if type(dev.battery) == "number" or (dev.battery == nil and (dev.charging == true or parts)) then
        if live and x5 and (parts or dev.battery) then parts = remember_case(dev.id, parts) end
        list[#list + 1] = device_item(dev, kinds[dev.kind] or kinds.wireless, parts)
      end
    end
  end
  table.sort(list, function(a, b)
    if a.battery ~= b.battery then return (a.battery or 101) < (b.battery or 101) end
    if a.name ~= b.name then return a.name < b.name end
    return a.id < b.id
  end)
  return list
end

local function same_battery(a, b)
  if #a ~= #b then return false end
  for i = 1, #a do
    local x, y = a[i], b[i]
    if x.id ~= y.id or x.name ~= y.name or x.original ~= y.original or x.symbol ~= y.symbol
      or x.icon ~= y.icon or x.image ~= y.image
      or x.kind_label ~= y.kind_label or x.battery ~= y.battery
      or x.charging ~= y.charging or x.approximate ~= y.approximate
      or not same_parts(x.parts, y.parts) or x.show ~= y.show then
      return false
    end
  end
  return true
end

local function active_items(list)
  local out = {}
  for _, item in ipairs(list) do
    if item.show ~= false then out[#out + 1] = item end
  end
  return out
end

local function circle(key, symbol, label, click, loading)
  return ui.button(ui.symbol(symbol, { size = 16 }), click, {
    key = key, accessible_name = label, frame = { w = 32, h = 32 }, shrink = false, loading = loading,
  })
end

local refresh_devices

local function device_reading(item, id)
  local level = item.battery
  local tone = battery_tone(level)
  local value = level and (item.approximate and "≈" or "") .. level .. "%"
  local reading = { spacing = 5, frame = { w = "fit" }, shrink = false }
  if item.charging then
    -- 流光由宿主在可见时推进，不改变代表真实电量的圆环。静态预览仍保留闪电。
    reading[1] = ui.canvas(24, 10, function(g)
      local glow = g:linear_gradient(0, 0, 22, 0, {{0, "#00000000"}, {1, bolt_ink}})
      for x = 1, 17, 8 do
        g:fill({{x, 9}, {x + 3, 1}, {x + 6, 1}, {x + 3, 9}}, { color = glow })
      end
    end, { key = "row:flow:" .. id, scroll = { axis = "x", period_ms = 1600 } })
    reading[2] = level and bolt("bolt:" .. id) or charging_only(id)
  end
  if value then
    reading[#reading + 1] = ui.text(value, { key = "battery:" .. id, style = "kpi",
      color = tone, transition = "numeric" })
  end
  return ui.hstack(reading)
end

local function part_readings(item, id, height)
  local parts = item.parts
  local total_only = parts.case and parts.case.previous and not (parts.left or parts.right)
  local column_width, divider = 38, math.min(32, height - 12)
  local charging = total_only and item.charging or false
  local columns = { spacing = 3, frame = { w = "fit" }, shrink = false }
  -- 仅系统总电量时保留原读数，不生成空的左右耳列；分耳时由整组接收胶囊的总读数。
  if total_only then columns[1] = device_reading(item, id) else columns.key = "battery:" .. id end
  for i = total_only and 3 or 1, #PART_KEYS do
    local spec = PART_KEYS[i]
    local key = spec[1] .. ":" .. id
    local part = parts[spec[1]]
    local level = part and part.battery
    if i > 1 then
      columns[#columns + 1] = ui.canvas(1, divider, function(g)
        g:rect(0, 0, 1, divider, { color = C.divider })
      end, { key = "part:divider:" .. key })
    end
    local label
    if spec[1] == "case" then
      -- 盒盖与盒身之间留一条透明缝，随卡片底色变化。
      label = ui.canvas(12, 10, function(g)
        g:rect(0, 0, 12, 4, { corner = 2, color = color.secondary })
        g:rect(0, 2, 12, 2, { color = color.secondary })
        g:rect(0, 5, 12, 5, { corner = 2.5, color = color.secondary })
        g:rect(0, 5, 12, 2.5, { color = color.secondary })
      end, { key = "part:label:" .. key })
    else
      label = ui.text(spec[3], { key = "part:label:" .. key, style = "label", color = color.secondary })
    end
    if part and part.previous then
      label = ui.hstack { spacing = 2, frame = { w = "fit" }, label,
        ui.text("上次", { key = "part:previous:" .. key, style = "caption", color = color.secondary }) }
    elseif part and part.charging then
      charging = true
      label = ui.hstack { spacing = 2, frame = { w = "fit" }, label, bolt("part:bolt:" .. key) }
    end
    -- 固定三列和标签行高度，缺失读数与真实的 0% 分开处理。
    columns[#columns + 1] = ui.vstack { spacing = height <= 40 and 0 or 1, frame = { w = column_width },
      ui.text(level and level .. "%" or "--", { key = "part:value:" .. key,
        style = "title", transition = "numeric", color = level and not part.previous and battery_tone(level) or color.secondary }),
      ui.zstack { frame = { w = column_width, h = 16 }, label },
    }
  end
  return ui.hstack(columns), charging
end

local function device_row(item, height, paged)
  -- 单页让胶囊图元按设备 ID 迁入对应行；分页时固定顶栏接收迁移，页内副本另用 Key。
  local id, level = (paged and "page:" or "") .. item.id, item.battery
  local side = math.min(height - 8, 38)
  -- 系统符号自带留白，实心耳塞占满画布，按可见轮廓对齐大小。
  local icon = device_icon(item, "icon:" .. id, side * (item.icon == "earbuds" and 0.46 or 0.56))
  if level then
    icon = battery_ring(level, battery_tone(level), side, 3, "ring:" .. id, icon)
  else
    icon = ui.zstack { frame = { w = side, h = side }, icon }
  end
  local subtitle, reading
  local charging = not item.parts and item.charging
  if item.parts then
    local part_charging
    reading, part_charging = part_readings(item, id, height)
    subtitle = ui.hstack { key = part_charging and "bolt:" .. id or nil, spacing = 5,
      ui.text(item.kind_label, { key = "row:kind:" .. id, style = "caption", color = color.secondary }),
      -- 只有整机上报充电时保留设备级提示，避免给未确认的部件加闪电。
      item.charging and not part_charging and bolt("bolt:" .. id) or nil,
    }
  else
    local label = { item.kind_label }
    if charging then label[2] = { text = " · 充电中", color = charged } end
    subtitle = ui.text(label, { key = "row:kind:" .. id, style = "caption", color = color.secondary,
      scroll = { mode = "bounce", speed = 20, delay_ms = 1200 } })
    reading = device_reading(item, id)
  end
  return ui.zstack { key = "row:" .. id, frame = { w = "fill", h = height },
    ui.canvas(340, height, function(g)
      g:rect(0, 0, 340, height, { corner = 13, color = charging and cfg.battery_color or p.color.primary })
    end, { frame = { w = "fill", h = height }, opacity = charging and 0.11 or 0.08 }),
    ui.hstack { spacing = 10, padding = { left = 10, right = item.parts and 10 or 14 },
      frame = { w = "fill" },
      icon,
      ui.vstack { align = "start", spacing = 1, frame = { w = "fill" },
        ui.text(item.name:gsub("[\r\n]+", " "), { key = "row:name:" .. id, style = "title",
          frame = { w = "fill" }, scroll = { mode = "bounce", speed = 24, delay_ms = 1200 } }),
        subtitle,
      },
      reading,
    },
  }
end

local function device_list(items)
  -- 32 DIP 顶栏下，M/L/XL 正文分别余 64/122/172 DIP。宿主最多八页，每页四台。
  local count = math.min(#items, 4)
  local height = ({64, 58, 52, 40})[count]
  local pages = { key = "devices" }
  for first = 1, math.min(#items, 32), 4 do
    local rows = { key = "devices:" .. first, spacing = count == 4 and 4 or 6, frame = { w = "fill" } }
    for i = first, math.min(first + 3, #items) do
      rows[#rows + 1] = device_row(items[i], height, #items > 4)
    end
    pages[#pages + 1] = ui.vstack(rows)
  end
  return #pages == 1 and pages[1] or ui.pager(pages)
end

-- shortcut: 宿主未向常驻活动提供测量接口，按内置单栏 132 DIP 和实测 caption 字宽计算，接口开放后改用主题实际尺寸。
local function horizontal_count(items, limit)
  local width = 0
  for i = 1, limit do
    local item, rest = items[i], #items - i
    -- 电量环和充电标志占 22 DIP，只有分体读数时只显示 16 DIP 图标。
    width = width + ((item.battery or item.charging) and 22 or 16)
    if cfg.show_numbers and item.battery then
      width = width + 2 + 6.2 * #tostring(item.battery) + 9.3 -- 间距、等宽数字、百分号
    end
    -- 每多显示一台，+N 也可能少一位或消失。
    local tail = rest > 0 and 4 + 7.8 + 6.2 * #tostring(rest) or 0
    if width + tail > 132 then return i - 1 end
    width = width + 4
  end
  return limit
end

local function append_count(stack, total)
  if #stack < total then
    stack[#stack + 1] = ui.text("+" .. (total - #stack), { key = "count", style = "caption",
      color = color.secondary, shrink = false })
  end
end

local function battery_views(state)
  local active = state.devices
  if #active == 0 then
    local icon = ui.symbol("Battery", { key = "icon", color = accent })
    return {
      compact = { leading = icon }, minimal = icon,
      expanded = { size = "s", leading = icon, center = p.titles("设备电量", "暂无设备") },
    }
  end
  -- 上限只影响收起视图。竖排省略百分比，四个图标和 +N 能放进 128 DIP。
  local limit = math.min(#active, cfg.display_count)
  local shown = horizontal_count(active, limit)
  local style = shown >= 2 and #active > 2 and "caption" or "label"
  local row = { spacing = 4, frame = { w = "fit" } }
  local vertical = { spacing = 4, align = "center" }
  for i = 1, limit do
    local item = active[i]
    vertical[i] = compact_ring(item)
    if i <= shown then
      row[i] = ui.hstack { spacing = 2, frame = { w = "fit" }, vertical[i],
        cfg.show_numbers and item.battery and ui.text(item.battery .. "%", { key = "battery:" .. item.id,
          style = style, color = battery_tone(item.battery), transition = "numeric" }) or nil,
      }
    end
  end
  local center = ui.text("共 " .. #active .. " 台设备", { key = "count", style = "label", color = color.secondary })
  if #active > 4 then
    -- 分页器内部不参与迁移，顶栏接收横排读数和仅在竖排出现的图标。
    local summary = { spacing = 4 }
    for i = 1, limit do summary[i] = row[i] or vertical[i] end
    summary[#summary + 1] = ui.text("共 " .. #active .. " 台", { key = "count", style = "caption", color = color.secondary })
    center = ui.hstack(summary)
  end
  append_count(row, #active)
  append_count(vertical, #active)
  return {
    active = true,
    compact = { leading = ui.hstack(row), vertical = ui.vstack(vertical) },
    minimal = vertical[1],
    expanded = {
      size = #active == 1 and "m" or #active == 2 and "l" or "xl", header_height = 32,
      leading = ui.text("设备电量", { style = "subtitle", color = color.primary }),
      center = center,
      trailing = ui.hstack { spacing = 6, frame = { w = "fit" },
        circle("refresh", "Refresh", "刷新设备电量", refresh_devices, state.refreshing == true),
        circle("settings", "Settings", "设备设置", island.open_settings),
      },
      bottom = device_list(active),
    },
  }
end

local function sample_items()
  return battery_items {
    { id = "preview-gamepad", name = "Xbox 无线手柄", kind = "gamepad",
      connected = true, bluetooth = false, battery = 20, approximate = true },
    { id = "preview-headphones", name = "AirPods Pro", kind = "headphones",
      connected = true, bluetooth = true, battery = 70, approximate = true,
      parts = {
        left = { battery = 80, charging = false },
        right = { battery = 70, charging = false },
        case = { battery = 95, charging = true },
      } },
    { id = "preview-mouse", name = "2.4G 无线鼠标", kind = "mouse",
      connected = true, bluetooth = false, battery = 86 },
    { id = "preview-keyboard", name = "无线机械键盘", kind = "keyboard",
      connected = true, bluetooth = false, battery = 58, charging = true },
  }
end

local known, pending, alerts, last_slot = {}, {}, {}, {}
local battery_act, battery_timer, page, refresh_timeout
local refreshing = false
local last_rows, last_items
local low_state, low_alerts = {}, {}
local have_baseline = false

local function dismiss_low_alert(id)
  local entry = low_alerts[id]
  if not entry then return end
  low_alerts[id] = nil
  if entry.handle then entry.handle:dismiss() end
end

local function low_alert_view(item, stage)
  local tone = battery_tone(item.battery)
  local label = stage >= 2 and "电量告急" or "电量偏低"
  return p.alert {
    size = "s", icon = "BatteryLow", color = tone, compact_title = true,
    title = item.name, subtitle = label .. " · 剩余 " .. item.battery .. "%",
    status = ui.text(item.battery .. "%", { style = "metric", color = tone, transition = "numeric" }),
    trailing = ui.hstack { spacing = p.gap.inline,
      battery_ring(item.battery, tone, 22, 3, "low:ring", nil),
      ui.text(item.battery .. "%", { style = "metric", color = tone, transition = "numeric" }),
    },
  }
end

local function update_low_alerts(items, quiet)
  local present = {}
  for _, item in ipairs(items) do
    if item.show ~= false then
      present[item.id] = true
      local previous = low_state[item.id]
      local level = item.battery
      local stage
      -- 充电中不触发低电量告警，并在接入充电时撤回已存在的提醒；放电时回升超过阈值 3 个百分点才解除。
      if level == nil or item.charging == true then
        stage = 0
      elseif level <= cfg.critical + ((previous == 2) and 3 or 0) then
        stage = 2
      elseif level <= cfg.warning + ((previous == 1) and 3 or 0) then
        stage = 1
      else
        stage = 0
      end
      low_state[item.id] = stage
      if previous ~= nil then
        if stage > previous and cfg.notify_battery and not quiet then
          dismiss_low_alert(item.id)
          local entry = {}
          entry.handle = island.alert {
            id = "battery-low:" .. digest(item.id),
            channel = "battery_low",
            accent = battery_tone(item.battery),
            view = low_alert_view(item, stage),
            on_end = function() if low_alerts[item.id] == entry then low_alerts[item.id] = nil end end,
          }
          low_alerts[item.id] = entry
        elseif not cfg.notify_battery or stage ~= previous then
          dismiss_low_alert(item.id)
        end
      end
    end
  end
  for id in pairs(low_state) do
    if not present[id] then
      low_state[id] = nil
      dismiss_low_alert(id)
    end
  end
end

local function sync_battery(rows, force, quiet)
  local list = battery_items(rows, true)
  local changed = not last_items or not same_battery(last_items, list)
  last_items, last_rows = list, rows
  if not changed and not force then return false end
  -- 保存后即使显示结果没变（如手选了默认图标），也要退出编辑页。
  if page and page:is_open() then page:set {} end
  update_low_alerts(list, quiet)
  local active = active_items(list)
  if #active == 0 then
    if battery_act then battery_act:finish(); battery_act = nil end
    return changed
  end
  local state = { devices = active, refreshing = refreshing }
  if battery_act then
    battery_act:set(state)
  else
    battery_act = island.activity {
      id = "battery", channel = "battery", priority = 25, accent = accent,
      state = state, view = battery_views,
    }
  end
  return true
end

local function preview(request)
  if request.kind == "activity" and request.channel == "battery" then
    return { view = battery_views { devices = sample_items() }, accent = accent }
  end
  if request.kind ~= "alert" then return end
  local dev = { name = "蓝牙耳机", battery = 82 }
  if request.channel == "connected" then
    return { view = connected_view(dev, kinds.headphones), accent = accent }
  elseif request.channel == "disconnected" then
    return { view = disconnected_view(dev, kinds.headphones), accent = accent }
  elseif request.channel == "battery_low" then
    local item = { id = "preview-low", name = "无线鼠标", kind = "mouse", battery = 15 }
    return { view = low_alert_view(item, 2), accent = accent }
  end
end

local function monitor_case()
  return cfg.auto_refresh ~= false and cfg.monitor_case ~= false
end

local requested_monitor
local function read_devices(refresh, settling_id, priority)
  local monitor = refresh and monitor_case()
  local rows, err = devices.list(refresh, priority == true, monitor)
  if not rows then
    island.log.warn("读取设备列表失败", err)
    return
  end
  if refresh then requested_monitor = monitor end
  local current, receivers = nil, {}
  for _, dev in ipairs(rows) do
    -- 首次枚举不覆盖正在防抖的设备，保留事件到来前的在线状态。
    if dev.id == settling_id then
      current = dev
    elseif not have_baseline and not pending[dev.id] then
      known[dev.id] = dev.connected ~= false or nil
    end
    local root = type(dev.id) == "string" and dev.id:match("^(usb:[^#]*)")
    if root and dev.connected ~= false then
      if not have_baseline and root ~= settling_id and not pending[root] then known[root] = true end
      if known[root] or root == settling_id then
        -- 仅唯一在线槽位能代表接收器。根行或第二个槽位出现时立即清除旧对应关系。
        last_slot[root] = root ~= dev.id and not receivers[root] and dev or nil
        receivers[root] = true
      end
    end
  end
  -- 后台首轮尚未返回时可能是空数组，此时仍需根据首次连接事件推断旧状态。
  if #rows > 0 then have_baseline = true end
  return rows, current, receivers[settling_id] == true
end

-- 设置可能在首次枚举完成前变更。仅在 X5 Pro 在线且订阅状态不符时补发一次。
local function apply_monitor_case(rows)
  if not rows or requested_monitor == monitor_case() then return end
  for _, dev in ipairs(rows) do
    if dev.connected ~= false and is_x5_pro(device_model(dev)) then
      read_devices(true)
      return
    end
  end
end

-- 音频端点、经典蓝牙和低功耗服务可能先后上线。每次连续缺失分耳只补采一次。
local missing_x5, x5_retry = {}
local function cancel_x5_retry()
  if x5_retry then x5_retry:cancel(); x5_retry = nil end
  missing_x5 = {}
end

local function missing_ears(dev)
  if dev.connected == false or not dev.id or not is_x5_pro(device_model(dev)) then return false end
  local parts = normalize_parts(dev.parts, true)
  return not parts or not (parts.left or parts.right)
end

local function recover_x5(rows)
  if not rows then return end
  local current, started = {}, false
  for _, dev in ipairs(rows) do
    if missing_ears(dev) then
      current[dev.id] = true
      if not missing_x5[dev.id] then started = true end
    end
  end
  missing_x5 = current
  if not next(current) then cancel_x5_retry(); return end
  if not started or x5_retry then return end
  x5_retry = island.after(2500, function()
    x5_retry = nil
    -- 不使用触发定时器时的旧列表；期间可能已断开、恢复或换成另一副耳机。
    for _, dev in ipairs(read_devices(false) or {}) do
      if missing_x5[dev.id] and missing_ears(dev) then
        read_devices(true, nil, true)
        return
      end
    end
  end)
end

local function set_refreshing(value, rows)
  local changed = refreshing ~= value
  refreshing = value
  if rows and sync_battery(rows) then return end
  if not changed then return end
  if battery_act then battery_act:set { refreshing = refreshing } end
  if page and page:is_open() then page:set {} end
end

refresh_devices = function()
  -- list(true) 返回的设备列表可能还没有电量。采集期间只更新刷新按钮。
  if refreshing or not read_devices(true, nil, true) then return end
  cancel_x5_retry()
  set_refreshing(true)
  refresh_timeout = island.after(8000, function()
    refresh_timeout = nil
    set_refreshing(false)
  end)
end

local function settle(event)
  local id = event.id
  pending[id] = nil
  local reconnect = event.action == "connected" and is_x5_pro(device_model(event))
  missing_x5[id] = nil
  local rows, dev, online = read_devices(true, id, reconnect)
  if not rows then
    if not have_baseline and not pending[id] then known[id] = nil end
    return
  end

  -- 空快照可能先于断开事件到达，先沿用最后一个唯一槽位的名称和图标。
  if dev then online = dev.connected ~= false end
  dev = last_slot[id] or dev or event
  if not online then last_slot[id] = nil end
  local was_online = known[id] == true
  known[id] = online or nil
  if online == was_online then return end

  if alerts[id] then
    alerts[id]:dismiss()
    alerts[id] = nil
  end
  if not online and not cfg.show_disconnected then return end
  if online and not cfg.notify_connect then return end
  local kind = kinds[dev.kind] or kinds.bluetooth
  alerts[id] = island.alert {
    id = (online and "device:on:" or "device:off:") .. id,
    channel = online and "connected" or "disconnected",
    accent = accent,
    view = online and connected_view(dev, kind) or disconnected_view(dev, kind),
    on_end = function() alerts[id] = nil end,
  }
end

local function read_receipt()
  -- 合盖可能使设备在插件收到通知前消失。原生模块单独保留每台 X5 Pro 的最后有效仓值。
  for id, level in pairs(devices.poll_cases()) do
    if valid_part(level, true) then remember_case(id, { case = { battery = level } }) end
  end
  return read_devices(false)
end

-- 订阅通知只更新读数，不能提前结束手动刷新，也不启动新的采集。
island.on("island.devices.parts", function()
  local rows = read_receipt()
  if rows then sync_battery(rows) end
end)
-- 连接防抖和周期查询都不发布中间结果。收到回执后，读数和按钮一次更新。
island.on("island.devices.battery", function()
  if refresh_timeout then refresh_timeout:cancel(); refresh_timeout = nil end
  local rows = read_receipt()
  set_refreshing(false, rows)
  apply_monitor_case(rows)
  recover_x5(rows)
end)
-- 同一容器仍有在线音频接口时，经典地址重新就绪不产生第二条连接提醒。
island.on("island.devices.classic_ready", function()
  cancel_x5_retry()
  read_devices(true, nil, true)
end)
set_refreshing(false, read_devices(true))
local subscription = island.on("island.devices", function()
  for _, event in ipairs(devices.poll()) do
    local id = event.id
    if not have_baseline and known[id] == nil then
      -- watch 只为真实连接变化投递事件：首次断开前在线，首次连接前离线。
      known[id] = event.action == "disconnected"
    end
    if pending[id] then pending[id]:cancel() end
    pending[id] = island.after(250, function() settle(event) end)
  end
end)

local watch, err = devices.watch()
if not watch then
  subscription:cancel()
  island.log.warn("订阅设备事件失败", err)
end
-- 首次订阅可能等待系统枚举设备。就绪后再声明预览，避免把初始化时间算入预览限时。
island.preview(preview)

-- 连接事件不可用时，仍可按周期刷新电量、修改设置并正常卸载。
local function refresh_seconds()
  local seconds = tonumber(cfg.refresh_interval)
  return (seconds == 15 or seconds == 30 or seconds == 60 or seconds == 300) and seconds or 30
end

local function schedule_battery_timer()
  if battery_timer then battery_timer:cancel(); battery_timer = nil end
  if cfg.auto_refresh == false then return end
  battery_timer = island.every(refresh_seconds() * 1000, function()
    if not refreshing then read_devices(true) end
  end)
end
schedule_battery_timer()

island.on("settings", function(settings)
  local previous_accent, previous_auto, previous_interval = cfg.accent, cfg.auto_refresh, cfg.refresh_interval
  -- 旧阈值的滞回区不适用于新阈值，按当前电量静默重建基线。
  if cfg.warning ~= settings.warning or cfg.critical ~= settings.critical then
    for id in pairs(low_alerts) do dismiss_low_alert(id) end
    low_state = {}
  end
  configure(settings)
  if cfg.auto_refresh ~= previous_auto or cfg.refresh_interval ~= previous_interval then
    schedule_battery_timer()
  end
  if battery_act and previous_accent ~= cfg.accent then
    battery_act:finish()
    battery_act = nil
  end
  if previous_auto == false and cfg.auto_refresh ~= false and not refreshing then
    read_devices(true)
  else
    apply_monitor_case(last_rows)
  end
  if last_rows then sync_battery(last_rows, true, true) end
end)

local function device_section(edit, save, failure)
  local rows = {}
  for i, item in ipairs(last_items or {}) do
    local missing = item.icon == "file" and not item.image
    rows[i] = prefs.entity_item {
      id = digest(item.id), title = item.name, subtitle = preference_subtitle(item),
      -- 列表只支持系统符号，本地图片在编辑页预览。
      icon = item.icon ~= "file" and item.symbol or nil,
      badges = missing and { prefs.badge { text = "请重选图片", tone = "warning" } } or nil,
      enabled = item.show,
      on_toggle = function(value) save(item.id, value, options[item.id] or {}) end,
      on_edit = function() edit(item) end,
    }
  end
  local children = { failure }
  children[#children + 1] = #rows == 0 and prefs.row { title = "尚未发现带电量数据的设备", icon = "Battery" }
    or prefs.collection { items = rows }
  return prefs.section {
    title = "设备",
    description = "点编辑可更改设备名称和图标。关闭后不显示该设备，也不再提醒它的低电量。",
    children = children,
  }
end

local function device_editor(draft, failure)
  local item = draft.item
  local preview = device_item(item.source, kinds[item.source.kind] or kinds.wireless, item.parts, draft)
  preview.image = draft.image
  local file = draft.icon == "file"
  local children = {
    prefs.island_preview { id = "preview", view = battery_views { devices = { preview } }, accent = accent },
    prefs.text { id = "name", label = "显示名称", value = draft.name or "",
      placeholder = "留空使用原名", on_change = "name" },
    prefs.select { id = "icon", label = "设备图标", options = icon_choices,
      value = draft.icon or "auto", on_change = "icon" },
    prefs.file_picker { id = "path", label = "本地图片", value = draft.path or "", visible = file,
      placeholder = "选择图片，保存后请保留原文件", on_change = "path" },
  }
  if file and draft.path and not draft.image then
    children[#children + 1] = prefs.callout { title = "无法读取图片，请重新选择。", tone = "warning" }
  end
  children[#children + 1] = failure
  return prefs.subview {
    title = "编辑设备 · " .. item.original, on_close = "cancel", children = children,
    footer_actions = {
      prefs.action { label = "取消", on_click = "cancel" },
      prefs.action { label = "保存", style = "primary", disabled = file and not draft.image, on_click = "save" },
    },
  }
end

local function refresh_section()
  return prefs.section {
    title = "刷新",
    description = "自动刷新按间隔读取设备电量；关闭后仍会响应设备接入、断开，也可随时手动刷新。",
    actions = { prefs.action { label = "立即刷新", icon = "Refresh", loading = refreshing,
      on_click = function() refresh_devices() end } },
    children = {
      prefs.setting { key = "auto_refresh" },
      prefs.setting { key = "refresh_interval" },
      prefs.setting { key = "monitor_case" },
    },
  }
end

island.preferences { mount = function(ctx)
  page = ctx.session
  local draft, failed
  local function save(id, show, values)
    -- 只替换当前设备，原样保留离线设备的设置。全部恢复默认时移除这一条。
    local list = setmetatable({}, { __island_array = true })
    for _, opt in ipairs(type(cfg.device_options) == "table" and cfg.device_options or {}) do
      if type(opt) ~= "table" or opt.id ~= id then list[#list + 1] = opt end
    end
    local entry = device_option(id, show, values)
    if entry.show == false or entry.name or entry.icon then list[#list + 1] = entry end
    local patch = { device_options = list }
    failed = not pcall(ctx.config.commit, { settings = patch })
    if failed then return ctx.session:set {} end
    if entry.path and values.image then images[entry.path] = values.image end
    draft = nil
    configure(patch)
    sync_battery(last_rows, true, true)
  end
  local function edit(item)
    local opt = options[item.id] or {}
    draft = { item = item, name = opt.name, icon = opt.icon, path = opt.path, image = item.image }
    failed = false
    ctx.session:set {}
  end
  return {
    actions = {
      name = function(value)
        draft.name = value:find("%S") and value or nil
        ctx.session:set {}
      end,
      icon = function(value)
        draft.icon = value ~= "auto" and value or nil
        ctx.session:set {}
      end,
      path = function(value)
        draft.path, draft.image = value, load_image(value)
        ctx.session:set {}
      end,
      cancel = function()
        draft, failed = nil, false
        ctx.session:set {}
      end,
      save = function()
        if draft.icon == "file" and not draft.image then return end
        save(draft.item.id, draft.item.show, draft)
      end,
    },
    view = function()
      local failure = failed and prefs.callout { title = "保存失败，已保留原来的设备设置。", tone = "warning" } or nil
      return prefs.page { subview = draft and device_editor(draft, failure), tabs = { {
        id = "devices", title = "显示与设备", children = draft and {} or {
          device_section(edit, save, failure),
          refresh_section(),
          prefs.settings_section { title = "电量显示", keys = { "display_count", "show_numbers" } },
          prefs.settings_section { title = "电量阈值与颜色",
            keys = { "warning", "critical", "battery_color", "warning_color", "critical_color" } },
          prefs.settings_section { title = "提示", keys = { "notify_connect", "show_disconnected", "notify_battery" } },
          prefs.settings_section { title = "外观", keys = { "accent" } },
        },
      } } }
    end,
  }
end }

island.on("unload", function()
  cancel_x5_retry()
  if battery_timer then battery_timer:cancel() end
  if refresh_timeout then refresh_timeout:cancel() end
  if watch then watch:cancel() end
  for _, timer in pairs(pending) do timer:cancel() end
  for id in pairs(low_alerts) do dismiss_low_alert(id) end
end)
