---@meta island.devices

---@alias IslandDeviceKind "headphones"|"speaker"|"microphone"|"phone"|"camera"|"bluetooth"|"mouse"|"keyboard"|"gamepad"|"wireless"

---@class IslandDevicePartBattery
---@field battery integer # 0–100
---@field charging? boolean

---@class IslandDeviceParts
---@field left? IslandDevicePartBattery
---@field right? IslandDevicePartBattery
---@field case? IslandDevicePartBattery

---@class IslandDevice
---@field id string
---@field name string
---@field kind IslandDeviceKind
---@field connected boolean
---@field bluetooth boolean
---@field battery? integer # 0–100；合并自蓝牙 PnP / GATT BAS / AirPods 广播 / 华为耳机 SPP、Xbox 适配器或受支持的 2.4G 接收器。
---@field charging? boolean # 已知充电状态时为布尔值，未知时省略。
---@field approximate? boolean # 电量由分段档位或电压曲线换算时为 true。
---@field parts? IslandDeviceParts # 分体耳机（如 AirPods、HUAWEI FreeClip 2）的左耳、右耳与充电盒独立电量。

---@class IslandDeviceEvent: IslandDevice
---@field action "connected"|"disconnected"

---@class IslandDevices
---@field list fun(refresh_battery?: boolean, priority?: boolean, monitor_case?: boolean): IslandDevice[]?, string? # true 时开启后台采集，第二项指定优先查询 X5 Pro，第三项指定是否保持 X5 Pro 电量订阅。后两项仅在刷新时生效，默认 false。收到 island.devices.battery 或 island.devices.parts 时用 list() 读取缓存。
---@field poll_cases fun(): table<string, integer> # 取走已确认的 X5 Pro 充电仓电量，按设备 ID 合并为最后有效值，即使设备刚断开也保留至取走。
---@field watch fun(event?: string): IslandSubscription?, string? # 连接事件入队后投递 event（默认 island.devices）。在线 X5 Pro 的经典端点延迟就绪时单独投递 island.devices.classic_ready。
---@field poll fun(): IslandDeviceEvent[]
local devices = {}

return devices
