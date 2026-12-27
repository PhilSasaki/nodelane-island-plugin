return [[
// 最近轮廓会在液桥中途切换。用同一连通面的外接框铺一张底图，两端共用一次取景。
float framing(inout IslandSurface s, out float4 capsule, out float4 card, out float pull) {
    float2 lo = 1e20, hi = -1e20;
    uint slots = 0;
    [loop] for (uint i = 0; i < count; ++i) {
        Blob b = blobs[i];
        if (b.layer != blobs[s.slot].layer) continue;
        slots |= 1u << i;
        lo = min(lo, b.center - b.half_size);
        hi = max(hi, b.center + b.half_size);
    }
    s.size = max((hi - lo) / theme_scale, .001);
    s.uv = (s.position - lo / theme_scale) / s.size;
    uint cards = slots & expanded_shape_mask, caps = slots & ~expanded_shape_mask;
    uint top = firstbithigh(cards ? cards : slots);
    Blob a = blobs[firstbitlow(caps ? caps : slots)], b = blobs[top];
    capsule = float4(a.center, 2 * a.half_size) / theme_scale;
    card = float4(b.center, 2 * b.half_size) / theme_scale;
    float speed = theme_velocity[top].z + theme_velocity[top].w;
    pull = cards ? speed / (1500 + abs(speed)) : 0;
    if (!cards) return 0;
    if (!caps) return 1;

    // 单元被吸收时跟随胶囊淡出；保留胶囊时按两端沿分离轴的实际重叠量交接。
    // 收起和中途反向沿用当前几何，不假设展开、收起等时。
    float2 overlap = (a.half_size + b.half_size - abs(a.center - b.center))
                   / max(2 * min(a.half_size, b.half_size), .001);
    return 1 - a.opacity * smoothstep(0, 1, min(overlap.x, overlap.y));
}

float4 portrait(float2 position, float4 settings, float4 capsule, float4 card, float unfold) {
    float4 anchor = theme_uniforms[1];
    uint w, h;
    theme_texture1.GetDimensions(w, h);
    float aspect = (float)w / max(h, 1u);
    // 水平取景兼顾脸和全身，收起时再对准脸部高度。窄框按原图比例裁切。
    float2 box = lerp(capsule.zw * float2(1.35, 1.52), card.zw * float2(.46, .90), unfold);
    float2 size = max(.001, float2(aspect, 1) * min(box.x / aspect, box.y) * settings.z);
    float2 pivot = float2(lerp(.5, anchor.z, .5), lerp(anchor.w, .5, unfold));
    float2 center = lerp(capsule.xy, card.xy + (anchor.xy - .5) * card.zw, unfold);
    float2 uv = pivot + (position - center) / size;
    float2 edge = (.5 - abs(uv - .5)) * size;
    [branch] if (min(edge.x, edge.y) <= 0 || settings.w == 0) return 0;

    // 默认只做像素内抗锯齿。柔焦时按黄金角加密圆盘采样，预乘颜色与透明度一起滤波。
    // 保持循环，避免每次换图都编译两段展开的采样代码。
    float2 radius = (.5 / theme_scale + min(2, size.y * .04) * (1 - settings.y)) / size;
    int taps = settings.y == 1 ? 12 : 40;
    float4 art = 0;
    [loop] for (int i = 0; i < taps; ++i) {
        float angle = (i + .5) * 2.4;
        float2 offset = float2(cos(angle), sin(angle)) * sqrt((i + .5) / taps);
        art += theme_texture1.SampleLevel(theme_sampler, uv + radius * offset, 0);
    }
    return art / taps * settings.w * saturate(min(edge.x, edge.y) * theme_scale);
}

float3 under_content(IslandSurface s, float3 glass) {
    float2 p = s.position * theme_scale;
    uint layer = blobs[s.slot].layer;
    float alpha = content.Load(int4(p, layer, 0)).a;
    float ink = 0, fringe = 0;
    float2 slope = 0;
    // 对角线双线性采样覆盖 3×3 像素；上下左右四点兼顾字边过渡和半透明底面的明暗方向。
    float span = min(theme_scale, 2);
    [unroll] for (int y = -1; y <= 1; y += 2)
        [unroll] for (int x = -1; x <= 1; x += 2) {
            float2 uv = (p + .5 * float2(x, y)) / theme_size_px;
            ink = max(ink, content.SampleLevel(theme_sampler, float3(uv, layer), 0).a);
            float2 axis = .5 * float2(x + y, y - x);
            float side = content.SampleLevel(theme_sampler, float3((p + span * axis) / theme_size_px, layer), 0).a;
            fringe += side;
            slope += min(.10, side) * axis;
        }
    // 在半透明控件下淡化图案、加上沿反光和下沿暗线。避开笔画，保留前景原色。
    float face = smoothstep(0, .135, alpha);
    float edge = dot(slope, float2(4, 7)) * face * (1 - smoothstep(.25, .44, ink));
    glass = lerp(glass, s.base.rgb, .38 * face);
    glass = lerp(glass, 1, saturate(edge * (theme_light ? 1.2 : .66)));
    glass *= 1 + .24 * min(0, edge);

    // 笔画周围只调颜色，给默认透光留出对比度余量，不在高透明度下补回实色底。
    float3 delta = theme_light ? s.base.rgb - glass : glass - s.base.rgb;
    float loss = theme_light ? dot(delta, float3(.2126, .7152, .0722)) : max(delta.r, max(delta.g, delta.b));
    float guard = max(smoothstep(.035, .235, ink), .68 * saturate(fringe * .84));
    return lerp(glass, s.base.rgb, guard * (1 - .06 / max(.06, loss)));
}

float4 material(IslandSurface s) {
    if (theme_high_contrast || theme_reduce_transparency) return s.base * s.mask;
    float alpha = 1 - theme_uniforms[2].x;
    [branch] if (alpha <= 0) return 0;
    float4 shadow = float4(.03, .07, .16, 1) * s.shadow * (1 - s.mask);
    [branch] if (s.mask <= 0) return alpha * shadow;
    float4 settings = theme_uniforms[0];
    float4 capsule, card;
    float pull;
    float unfold = framing(s, capsule, card, pull);
    float power = reduced_motion ? 0 : theme_uniforms[2].y;
    pull *= power;
    float depth = max(0, -s.distance_dip);
    float bevel = saturate(1 - depth / min(10, max(1, s.size.y * .18)));
    float lens = bevel * bevel;

    // 光弧从连接处扫向展开体，收起时原路退回。速度只牵引底图，立绘和正文不参与折射。
    float2 axis = card.xy - capsule.xy;
    axis /= max(1, length(axis));
    float2 q = s.uv - .5;
    float across = dot(q, float2(axis.y, -axis.x));
    float wave = dot(q, axis) + .92 * across * across + .16 * across - lerp(-.56, .86, unfold);
    float pulse = power * 4 * unfold * (1 - unfold);
    float swell = pulse * dot(axis, axis) * exp2(-40 * wave * wave);
    float crest = swell * (.3 + .7 * exp2(-440 * wave * wave));
    float bend = lens * min(25, s.size.y * .35) * (1 + .35 * abs(pull));
    float2 uv = .5 + q * (float2(.99, .86) - .10 * pull) - s.normal * bend / s.size;
    // 位移随波峰平滑衰减，幅度小于底图缩放系数，避免直线和星点在波峰处翻折。
    uv -= axis * (.085 * pull * pulse + .54 * wave * swell);
    // 环境折射只移动底图，立绘始终按原比例取景。
    [branch] if (power > 0) uv += drift(s.uv, theme_time) * power;
    // 上下半幅分别是清透和磨砂，约束取样范围，避免跨半幅串色。
    uv = clamp(uv, .002, .998) * float2(1, .5);
    float3 clear = theme_texture0.SampleLevel(theme_sampler, uv, 0).rgb;
    float3 frost = theme_texture0.SampleLevel(theme_sampler, uv + float2(0, .5), 0).rgb;
    float clarity = lerp(settings.x, 1, lens);
    float3 glass = lerp(s.base.rgb, lerp(frost, clear, clarity), .20 + .60 * clarity);
    glass *= 1 - .13 * swell * saturate(-8 * wave);
    glass = lerp(glass, 1, (theme_light ? .57 : .23) * crest);
    float4 art = portrait(s.position, settings, capsule, card, unfold);
    glass = art.rgb + glass * (1 - art.a);
    [branch] if (power > 0) {
        // 整块连通玻璃共用一组坐标，光线穿过立绘上方时减弱，仍延伸至岛的另一端。
        float3 lit = illuminate(glass, s, capsule.xy, unfold, pulse, crest, power);
        glass = lerp(glass, saturate(lit), power * (.68 + .32 * clarity) * (1 - .78 * art.a));
    }

    // 顺着融合轮廓形成外沿、折射暗带和内侧反光。正文由宿主最后合成一次。
    float facing = dot(s.normal, float2(-.62, -.78));
    float rim = saturate(.5 + (1.1 - depth) * theme_scale);
    float band = (depth - 3.3) / 1.05;
    float shine = (rim + .46 * exp2(-band * band)) * (.40 + .56 * abs(facing));
    glass *= 1 - .34 * lens;
    float3 light = lerp(float3(1, .91, .79), float3(.84, .96, 1), .5 + .5 * facing);
    glass = lerp(glass, light, saturate(shine + lens * (.24 + .56 * crest)));
    // 统一衰减整层预乘背景，文字、图标、半透明控件由宿主在这之后合成。
    return alpha * (shadow + s.mask * float4(under_content(s, glass), 1));
}
]]
