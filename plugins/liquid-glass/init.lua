--[[
==IslandPlugin==
@id          liquid-glass
@name        液态玻璃
@description 带弧面折光和细腻磨砂的悬浮玻璃。清透与深色可选，流体壁纸随岛开合，不采集桌面。
@version     0.5.1
@author      NodeLane
@api         1
@min_host    0.4.16
@icon        liquid-glass.store/icon.png
@tags        系统 主题
==/IslandPlugin==

==Settings==
[mode]
type = "select"
label = "玻璃外观"
description = "浅色背景适合清透配深字，深色背景适合深色配白字。"
default = "clear"
options = [
    { value = "clear", label = "清透" },
    { value = "dark", label = "深色" },
]

[wallpaper]
type = "select"
style = "dropdown"
label = "壁纸"
description = "流体色带只随岛开合和按压变化，静止时不刷新。"
default = "none"
options = [
    { value = "none", label = "无" },
    { value = "flow", label = "流体" },
]

[transmission]
type = "slider"
label = "背景透明度"
description = "0% 不透，100% 隐去玻璃、壁纸和阴影。文字、图标和点击范围不变。"
default = 30
min = 0
max = 100
step = 1
unit = "%"

[blur]
type = "slider"
label = "磨砂"
description = "从光洁到雾面，增加细微颗粒，柔化反光和流体色带。不会模糊背后的窗口。"
default = 10
min = 0
max = 100
step = 1
unit = "%"

[refraction]
type = "slider"
label = "边缘折射"
description = "调节玻璃边缘的厚度、明暗变化和流体色带的弯曲程度。"
default = 70
min = 0
max = 200
step = 1
unit = "%"

[highlight]
type = "slider"
label = "高光"
default = 90
min = 0
max = 200
step = 1
unit = "%"

[dispersion]
type = "slider"
label = "边缘色散"
description = "调节岛外沿的彩色折光。设为 0% 保留无色亮边。"
default = 75
min = 0
max = 200
step = 1
unit = "%"

[shadow]
type = "slider"
label = "投影"
default = 55
min = 0
max = 200
step = 1
unit = "%"
==/Settings==
]]

local theme = {
    -- 单槽容纳图标和约 14 个汉字，短内容仍按实宽排版。
    layout = { slot_max_width = 200 },
    palette = {
        light = {
            surface = { fill = "#FAFAFC", on_fill = "#151518" },
            neutral = { fill = "#DFE6F0", on_fill = "#101827" },
            accent = { fill = "#005AC2", on_fill = "#FFFFFF" },
            positive = { fill = "#006849", on_fill = "#FFFFFF" },
            warning = { fill = "#934600", on_fill = "#FFFFFF" },
            destructive = { fill = "#B32748", on_fill = "#FFFFFF" },
            text = { secondary = "#1B2538", tertiary = "#29344A", disabled = "#324057" },
            icon = "#18181B", divider = "#21253238", focus = "#0054BD",
        },
        dark = {
            surface = { fill = "#090F1E", on_fill = "#FFFFFF" },
            neutral = { fill = "#26344A", on_fill = "#FFFFFF" },
            accent = { fill = "#99D4FF", on_fill = "#081C31" },
            positive = { fill = "#68EBBE", on_fill = "#05251F" },
            warning = { fill = "#FFD087", on_fill = "#301C04" },
            destructive = { fill = "#FFB0B1", on_fill = "#380B17" },
            text = { secondary = "#F0F5FF", tertiary = "#DFE8F8", disabled = "#D0DDEF" },
            icon = "#FFFFFF", divider = "#DBEBFF42", focus = "#D4F6FF",
        },
    },
    adapt = function(ctx)
        -- 只校正前景色。根底会透光，局部徽标则使用自己的底色配对。
        local glass, light = ctx.surface == "surface", ctx.mode == "light"
        local contrast
        if ctx.usage == "text" then
            contrast = glass and (light and 10.5 or 13.5) or 4.5
        elseif ctx.usage == "icon" or ctx.usage == "series" or ctx.usage == "stroke" then
            contrast = glass and (light and 7 or 9) or 3
        end
        -- 浅底上的自适应色会向黑色混合，先提高饱和度以保留图标和曲线的色相差异。
        if contrast then return { opaque = true, min_contrast = contrast, saturation = light and 1.55 or 1 } end
    end,
    expanded_radius = 34, expanded_exponent = 2.6,
    press_scale = 0.96,
    -- 轮廓撑开后再淡入控件，收起时提前淡出，减少两端被裁掉的画面。
    transitions = { expanded_delay_ms = 115, expand_tail_start = 0.5 },
    springs = {
        morph_expand = { response = 0.39, damping = 0.85 },
        morph_collapse = { response = 0.30, damping = 0.94 },
        expand_fadeout = { response = 0.09, damping = 1 },
        micro = { response = 0.22, damping = 0.76 },
    },
    material = [[
        // 直接展宽曲线的过渡区模拟散射，无需纹理或多遍模糊。
        float3 flow_wall(float2 p, float frost, float pull) {
            float x = p.x + 0.28 * p.y - 0.16 * pull;
            float ice = x + 0.60 - 0.26 * p.y * p.y;
            float violet = x + 0.21 * p.x * p.y + 0.10;
            float peach = x - 0.56 + 0.36 * p.x * p.x;
            float w = 0.018 + 0.72 * frost;
            float3 wall = lerp(float3(0.30, 0.88, 1), float3(0.12, 0.31, 0.92), smoothstep(-w, w, ice));
            wall = lerp(wall, float3(0.66, 0.37, 1), smoothstep(-w, w, violet));
            wall = lerp(wall, float3(1, 0.46, 0.24), smoothstep(-w, w, peach));
            float ridge = min(abs(ice), min(abs(violet), abs(peach)));
            return lerp(wall, 1, (1 - smoothstep(0, w + 0.06, ridge)) * (1 - frost));
        }

        float4 material(IslandSurface s) {
            if (theme_high_contrast || theme_reduce_transparency) return s.base * s.mask;
            float4 settings = theme_uniforms[0];
            float opacity = 1 - settings.x;
            [branch] if (opacity == 0) return 0;
            float shadow = saturate(s.shadow * theme_uniforms[1].x) * (1 - s.mask);
            float4 shade = float4(0.015, 0.025, 0.06, 1) * shadow;
            [branch] if (s.mask <= 0) return opacity * shade;

            float frost = settings.y, bend = settings.z, gloss = settings.w;
            // 雾面随磨砂加深。颗粒锁在物理像素上，不随帧号闪烁。
            float3 glass = theme_light ? lerp(1, float3(0.72, 0.80, 0.90), frost)
                                       : lerp(s.base.rgb, float3(0.32, 0.38, 0.47), frost);
            uint2 px = asuint(int2(floor(s.position * theme_scale + theme_origin_px)));
            uint grain = (px.x * 1597334677u) ^ (px.y * 3812015801u);
            grain = (grain ^ (grain >> 16)) * 2246822519u;
            glass += 0.13 * frost * ((grain >> 24) / 255.0 - 0.5);

            float depth = max(0, -s.distance_dip);
            float width = 3 + 6 * bend + 3 * frost;
            // 无壁纸时大部分像素不必计算液桥坐标、弹簧速度和镜边。
            bool flow = theme_uniforms[1].y > 0;
            [branch] if (!flow && depth >= width)
                return opacity * (shade + s.mask * float4(glass, 1));

            // 液桥两端共用展开卡片的坐标与弹簧，避免色带在最近槽位的分界线处断开。
            // 未展开时以首个槽位为准，独立图层仍使用自身几何。
            uint card = firstbithigh(expanded_shape_mask | 1u);
            if (blobs[card].layer != blobs[s.slot].layer) card = s.slot;
            float speed = theme_velocity[card].z + theme_velocity[card].w;
            float pull = reduced_motion ? 0 : speed / (1600 + abs(speed));
            float press = reduced_motion ? 0 : 1 - theme_motion[card].x;
            float4 frame = float4(s.position * theme_scale - blobs[card].center, blobs[card].half_size) / theme_scale;
            float2 span = max(frame.zw, 1);
            float bevel = saturate(1 - depth / width);
            float lens = bevel * bevel * bend;
            [branch] if (flow) {
                float2 uv = (frame.xy - s.normal * lens * (9 + 3 * pull)) / span;
                float3 wall = flow_wall(uv * (1 - press - 0.08 * pull), frost, pull);
                glass = lerp(glass, wall, (theme_light ? 0.44 : 0.32) * (1 - 0.6 * frost));
            }

            // 法线来自融合后的轮廓。外沿迎光，内侧先压出弧面暗带，再聚成一道柔和的回光。
            [branch] if (bevel > 0) {
                float facing = dot(s.normal, float2(-0.6, -0.8));
                float2 p = frame.xy / span;
                float across = p.x + 0.18 * p.y - 0.52 * pull;
                float key = saturate(0.56 + facing * (0.16 - 0.52 * across) - 3 * press);
                float rim = saturate(0.5 + (0.95 - depth) * theme_scale);
                float band = (depth - 0.40 * width) / (0.65 + 2.5 * frost);
                float caustic = exp2(-band * band) * bevel * bend;
                glass *= 1 - lens * (0.48 - 0.22 * key) * (1 - 0.82 * rim);
                glass += caustic * (1 - 0.65 * frost) * (0.14 + 0.30 * key);
                float arc = facing * facing;
                float shine = rim * (0.19 + key * (0.61 + 0.42 * arc * arc))
                            + bevel * bevel * (0.29 + 0.14 * abs(pull)) * key;
                glass = lerp(glass, 1, saturate(gloss * shine));
                // 清透白底上的细边只占一个物理像素；弯曲处错开三色光带，模拟棱镜色散。
                if (theme_light) glass *= 1 - saturate(1.5 - depth * theme_scale) * bend * (0.37 - 0.23 * key);
                float curve = abs(s.normal.x * s.normal.y);
                float3 ray = (depth - 1.9 - bend + 0.65 * facing) + float3(-1, 0, 1);
                float3 rgb = saturate(1 - ray * ray * 0.66);
                glass += (rgb - (rgb.gbr + rgb.brg) * 0.5) * (0.02 + 1.90 * curve * curve)
                       * bevel * (1 - frost) * theme_uniforms[1].z;
            }
            // 整层预乘后线性淡出，投影和高光不补回不透明度。正文由宿主最后合成。
            return opacity * (shade + s.mask * float4(saturate(glass), 1));
        }
    ]],
}

-- 宿主缓存画刷并随选中框缩放。用嵌套圆角留出彩边和底影，避免半圆与直边接缝。
local function selection(light)
    return island.ui.canvas(84, 36, function(g)
        local shine = light and "#FFFFFF" or "#A6B8D0"
        local edge = light and "#67738B60" or "#030D1CDB"
        g:rect(0, 0, 84, 36, { color = g:linear_gradient(0, 0, 0, 36, {
            {0, shine}, {0.2, light and "#FFFFFF" or "#72849EBD"}, {0.82, edge}, {1, edge},
        }) })
        g:rect(1, 0.5, 82, 34.5, { corner = 17.25, color = g:linear_gradient(0, 0, 0, 35, {
            {0, shine}, {0.13, "#8AE3FF7D"}, {0.29, "#2485FFAD"}, {0.50, "#CCBDFF32"},
            {0.63, "#FF8F5E98"}, {0.77, "#FFE591AF"}, {0.86, shine}, {1, shine},
        }) })
        local face = light and "#FFFFFFE8" or "#333F50F7"
        g:rect(3, 1.6, 78, 31.8, { corner = 15.9, color = g:linear_gradient(0, 1.6, 0, 33.4, {
            {0, light and "#D7E3EF" or "#4C5C76"}, {0.14, face}, {0.78, face},
            {0.94, light and "#DCE2EE" or "#1D293B"}, {1, shine},
        }) })
    end)
end

local function controls(light)
    local palette = theme.palette[theme.appearance]
    local ink, muted = palette.surface.on_fill, palette.text.disabled
    -- 选中按钮按下时会保留悬停层，两层叠加后仍需看清蓝字。
    local hover, pressed = light and "#15223C0E" or "#E0EEFF24", light and "#0F23440F" or "#02081A70"
    local disabled = light and "#DBDFE69C" or "#101722CC"
    -- 底托只沿高度做明暗过渡，圆角由宿主裁剪，选项数量变化时两端不会被拉长。
    local tray = island.ui.canvas(240, 36, function(g)
        local face = light and "#E7EAF09C" or "#162035B8"
        g:rect(0, 0, 240, 36, { color = g:linear_gradient(0, 0, 0, 36, {
            {0, light and "#FFFFFFEC" or "#8196AFB2"}, {0.07, light and "#DBE0EC99" or "#36485A8C"},
            {0.25, face}, {0.72, face},
            {0.95, light and "#D0D7E08F" or "#101822CE"}, {1, light and "#FFFFFFD0" or "#56678170"},
        }) })
    end)
    local blue = light and "#0061D9" or "#A6DBFF"
    local track = { background = light and "#B5C2D5" or "#38455B" }
    return {
        button = {
            background = light and "#CCD2DF66" or "#293446D9", foreground = ink,
            selected = light and "#FFFFFF" or "#354253", selected_foreground = blue,
            disabled = disabled, disabled_foreground = muted,
            loading = disabled, border = blue, border_width = 1, hover = hover, pressed = pressed,
        },
        segmented = {
            background = tray, fill = selection(light), foreground = ink, selected_foreground = blue,
            disabled_foreground = muted, disabled = disabled, hover = hover, pressed = pressed,
        },
        toggle = {
            -- 浅底向暗处反馈，深底向亮处反馈，悬停后仍能看清拨钮。
            background = light and "#45546A" or "#B2C5DD", fill = light and "#006446" or "#32DFA7",
            thumb = light and "#FFFFFF" or "#090F1E",
            hover = light and "#111D3730" or "#FFFFFF50", pressed = light and "#06132240" or "#06132220",
        },
        slider = { background = track.background, thumb = ink, hover = hover, pressed = pressed },
        progress = track, ring = track, gauge = track, spinner = track,
        menu = {
            background = palette.surface.fill, foreground = ink, border = "#748BA6",
            hover = light and "#DFE9F9" or "#294264", pressed = light and "#C8D8EF" or "#1E3351", radius = 14,
        },
        editor = { foreground = ink, placeholder = muted, background = palette.surface.fill },
        focus = { color = palette.focus },
    }
end

local function configure(settings)
    local light = settings.mode == "clear"
    local appearance = light and "light" or "dark"
    theme.uniforms = {
        { settings.transmission / 100, settings.blur / 100, settings.refraction / 100, settings.highlight / 100 },
        { settings.shadow / 100, settings.wallpaper == "flow" and 1 or 0, settings.dispersion / 100, 0 },
    }
    -- 滑块和壁纸只上传参数。切换明暗要同步更换文字与控件配色。
    if theme.appearance == appearance and island.theme.update(theme.uniforms) then return end
    theme.appearance = appearance
    theme.controls = controls(light)
    assert(island.theme.apply(theme))
end

configure(island.settings)
island.on("settings", configure)
