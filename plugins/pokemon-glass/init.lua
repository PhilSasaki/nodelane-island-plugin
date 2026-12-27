--[[
==IslandPlugin==
@id          pokemon-glass
@name        宝可梦 · 液态玻璃
@description 六款玻璃与宝可梦立绘自由搭配。电光、水波、星轨等特效铺满整座岛，可调节背景透明度或换用本地图片。
@version     0.2.1
@author      NodeLane
@api         1
@min_host    0.4.16
@icon        pokemon-glass.store/icon.png
@tags        系统 主题
==/IslandPlugin==

==Settings==
[scene]
type = "select"
label = "玻璃样式"
default = "sky"
options = [
    { value = "sky", label = "晴空电光" },
    { value = "tide", label = "潮汐水镜" },
    { value = "ribbon", label = "缎带虹彩" },
    { value = "moon", label = "月光烟晶" },
    { value = "dex", label = "赤红图鉴" },
    { value = "garden", label = "晨露花园" },
]

[effects]
type = "select"
label = "动态特效"
description = "轻量保留全宽流光，完整增加粒子和指针光晕。关闭后仅随岛开合取景。开启「减少动画」时暂停特效。"
default = "full"
options = [
    { value = "off", label = "关闭" },
    { value = "light", label = "轻量" },
    { value = "full", label = "完整" },
]

[transparency]
type = "slider"
label = "背景透明度"
description = "100% 隐去玻璃、特效、立绘和阴影，内容和点击范围不变。系统开启高对比度或关闭透明效果时保留实色底。"
default = 10
min = 0
max = 100
step = 1
unit = "%"

[clarity]
type = "slider"
label = "玻璃清晰度"
description = "向右调，底图从磨砂变清晰。透明度保持不变。"
default = 82
min = 0
max = 100
step = 1
unit = "%"

[portrait]
type = "select"
label = "宝可梦立绘"
default = "auto"
options = [
    { value = "auto", label = "跟随玻璃样式" },
    { value = "pikachu", label = "皮卡丘" },
    { value = "vaporeon", label = "水伊布" },
    { value = "sylveon", label = "仙子伊布" },
    { value = "umbreon", label = "月亮伊布" },
    { value = "charizard", label = "喷火龙" },
    { value = "eevee", label = "伊布" },
    { value = "custom", label = "本地图片" },
]

[file]
type = "text"
label = "立绘文件"
default = ""
placeholder = "选择本地 PNG 或 JPEG 图片"

[sharpness]
type = "slider"
label = "立绘清晰度"
default = 100
min = 0
max = 100
step = 1
unit = "%"

[opacity]
type = "slider"
label = "立绘不透明度"
description = "调到 0% 隐藏立绘，保留玻璃和特效。"
default = 94
min = 0
max = 100
step = 1
unit = "%"

[scale]
type = "slider"
label = "立绘大小"
default = 100
min = 50
max = 160
step = 1
unit = "%"

[x]
type = "slider"
label = "水平位置"
default = 70
min = 0
max = 100
step = 1
unit = "%"

[y]
type = "slider"
label = "垂直位置"
default = 46
min = 0
max = 100
step = 1
unit = "%"
==/Settings==
]]

local store = "pokemon-glass.store/"
local pairs_by_scene = {
    sky = "pikachu", tide = "vaporeon", ribbon = "sylveon",
    moon = "umbreon", dex = "charizard", garden = "eevee",
}
-- 紧凑态按立绘原图中的脸部中心取景，不依赖岛上有哪些内容。
local focus = {
    pikachu = { .304, .369 }, vaporeon = { .487, .357 }, sylveon = { .359, .460 },
    umbreon = { .705, .369 }, charizard = { .484, .240 }, eevee = { .447, .477 },
    custom = { .5, .5 },
}

local strength = { off = 0, light = .58, full = 1 }
local material = require "effects" .. require "glass"
local theme = {
    palette = {
        light = {
            surface = { fill = "#F5FAFF", on_fill = "#101E34" },
            text = { secondary = "#253750", tertiary = "#334866", disabled = "#43506B" },
            icon = "#152746", focus = "#1052A4",
        },
        dark = {
            surface = { fill = "#101433", on_fill = "#FFFFFF" },
            text = { secondary = "#EDF3FF", tertiary = "#D1DBF8", disabled = "#B9C3E5" },
            icon = "#F4F6FF", focus = "#FFDF8E",
        },
    },
    adapt = function(ctx)
        -- 根底色还要透出底图和立绘，预留比实色局部底面更高的对比度。
        if ctx.usage == "text" then
            return { opaque = true, min_contrast = ctx.surface == "surface" and 8.5 or 4.5 }
        elseif ctx.usage == "icon" or ctx.usage == "series" or ctx.usage == "stroke" then
            return { opaque = true, min_contrast = ctx.surface == "surface" and 5.5 or 3 }
        end
    end,
}

local function local_image(path)
    -- 只接受盘符绝对路径。先用宿主图片资源接口解码，沿用文件大小和像素预算。
    local ext = path:lower():match("%.([a-z]+)$")
    if not path:match("^%a:[/\\][^:%c]+$") or (ext ~= "png" and ext ~= "jpg" and ext ~= "jpeg") then
        return
    end
    local ok, image = pcall(island.ui.image_source, path)
    if ok then return image end
end

local applied, center, file_failed
local function configure(s, reload)
    local default = pairs_by_scene[s.scene]
    local name = s.portrait == "auto" and default or s.portrait
    local key = s.scene .. ":" .. name .. ":" .. (name == "custom" and s.file or "")
    local power = strength[s.effects]
    local animated = power > 0 and s.transparency < 100
    local changed = reload or key ~= applied
    if changed then
        local image = name == "custom" and local_image(s.file)
        file_failed = name == "custom" and not image
        if file_failed then name = default end
        center = focus[name]
        -- 样式来自固定选项。只编译当前一款特效，避免把六套分支都带进常驻着色器。
        theme.material = "#define FX_" .. s.scene:upper() .. " 1\n" .. material
        theme.appearance = s.scene == "moon" and "dark" or "light"
        theme.textures = { store .. s.scene .. ".jpg", image or store .. name .. ".png" }
    end
    theme.uniforms = {
        { s.clarity / 100, s.sharpness / 100, s.scale / 100, s.opacity / 100 },
        { s.x / 100, s.y / 100, center[1], center[2] },
        { s.transparency / 100, power, 0, 0 },
    }
    -- 轻量与完整共用时钟。关闭特效或全透时须重新提交 animated，停止请求空帧。
    if not changed and theme.animated == animated and island.theme.update(theme.uniforms) then return end
    theme.animated, theme.pointer = animated, animated
    applied = nil
    if island.theme.apply(theme) then
        applied = key
        return
    end
    -- 编译超时后宿主拒绝同一批回调的提交。下一批只重试一次，期间有新设置就作废。
    local rows = theme.uniforms
    island.after(250, function()
        if rows ~= theme.uniforms then return end
        assert(island.theme.apply(theme), "宿主未接受玻璃主题，请稍后重载插件")
        applied = key
    end)
end

configure(island.settings)
island.on("settings", configure)

local p = island.prefs
island.preferences {
    mount = function(ctx)
        return {
            actions = {
                choose = function(path, session)
                    -- 原地修复或替换图片后，重选同一路径不会触发 settings，需主动重读并刷新提示。
                    if path == ctx.settings.file then
                        configure(ctx.settings, true)
                        session:set {}
                    else
                        ctx.config.set("file", path)
                    end
                end,
            },
            view = function()
                local custom = ctx.settings.portrait == "custom"
                return p.page { tabs = { { id = "glass", title = "外观", children = {
                    p.settings_section { title = "玻璃", keys = { "scene", "effects", "transparency", "clarity" } },
                    p.section { id = "art", title = "立绘", children = {
                        p.setting { key = "portrait" },
                        p.file_picker { id = "file", label = "立绘文件", visible = custom,
                            value = ctx.settings.file, placeholder = "建议选择透明背景的 PNG", on_change = "choose" },
                        p.callout { visible = custom and file_failed and ctx.settings.file ~= "",
                            tone = "warning", title = "无法读取立绘，已使用当前样式的默认图片",
                            message = "请选择本地 PNG 或 JPEG 图片，最大 32 MiB、16,777,216 像素，单边不超过 16,384 像素。" },
                        p.setting { key = "sharpness" }, p.setting { key = "opacity" }, p.setting { key = "scale" },
                    } },
                    p.settings_section { title = "展开时的立绘位置", keys = { "x", "y" } },
                } } } }
            end,
        }
    end,
}
