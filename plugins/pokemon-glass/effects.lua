return [[
// 流动只改变底图的取样位置。潮汐的两组波交错传播，热浪则从下往上升。
float2 drift(float2 uv, float t) {
#if defined(FX_TIDE)
    return .026 * sin(uv.yx * 8 + float2(1.1, -.8) * t)
         + .011 * cos(uv * 15 + uv.yx * 7 + t);
#elif defined(FX_DEX)
    return float2(.012, .019) * sin(uv.x * float2(29, 16) + uv.y * 9 + t * 2.2);
#else
    return float2(.023, .038) * sin(uv.yx * 5 + float2(.68, -.85) * t);
#endif
}

float glow(float d, float width) {
    d /= width;
    return exp2(-d * d);
}

// 沿风向按 DIP 分格，每格只求一颗粒子。相邻行错开速度和起点，避免在宽岛上排成阵列。
float3 particles(float3 glass, float2 p, float t, float3 tint, float pulse) {
#if defined(FX_TIDE)
    float2 wind = float2(1, -14);
#elif defined(FX_DEX)
    float2 wind = float2(7, -24);
#elif defined(FX_GARDEN)
    float2 wind = float2(10, 6);
#elif defined(FX_MOON)
    float2 wind = float2(3, -1);
#else
    float2 wind = float2(12, -4);
#endif
    float2 dir = normalize(wind);
    float2 grid = float2(dot(p, dir), dot(p, float2(-dir.y, dir.x))) * (1 - .17 * pulse) / 36 + .5;
    float row = frac((floor(grid.y) + .5) * .618);
    grid.x += 7 * row - length(wind) * (.64 + .72 * row) * t / 36;
    float2 cell = floor(grid);
    float3 seed = frac(cell.xyx * float3(.1031, .1137, .1379) + .37);
    seed += dot(seed, seed.yzx + 19.19);
    seed = frac((seed.xxy + seed.yzz) * seed.zyx);
    float phase = t * (1.1 + seed.z) + 6.283 * seed.x;
    float2 q = 36 * (frac(grid) - .5) - 18 * (seed.xy - .5) - 2 * float2(sin(phase), cos(phase));
    float d = length(q);
    float flicker = .66 + .34 * sin(phase);
    float size = .73 + 1.55 * seed.z * seed.z;
    float3 color = glass;
#if defined(FX_TIDE)
    // 气泡的暗边和偏心亮点在明暗两端都可见。
    float radius = .65 + 3.8 * seed.z * seed.z;
    float facing = saturate(.5 + .42 * (q.x - q.y) / radius);
    color = lerp(glass, tint, (.41 - .24 * facing) * glow(d - radius - .5, .9));
    float shine = glow(length(q - float2(.5, -.42) * radius), .94) + (.36 + .58 * facing) * glow(d - radius, .66);
#elif defined(FX_GARDEN)
    // 叶尖随风转动，较小的点保留为花粉。
    float angle = .7 * sin(phase) + 4 * seed.y;
    float2 axis = float2(cos(angle), sin(angle));
    float2 leaf = float2(dot(q, axis), dot(q, float2(-axis.y, axis.x))) / size;
    float mask = 1 - smoothstep(.85, 1.25, .14 * leaf.x * leaf.x + abs(leaf.y));
    color = lerp(glass, tint, mask * (.42 + .32 * smoothstep(-.2, .25, leaf.y)));
    float shine = seed.z < .36 ? glow(d, 1.4) : .43 * mask * glow(leaf.y, .18);
#elif defined(FX_DEX)
    float ember = length(q * float2(.55 + .46 * seed.x, 1.25));
    color = lerp(glass, tint, (.32 + .53 * flicker) * glow(ember, size * 1.6));
    float shine = glow(ember, size * .76);
#else
    float star = min(abs(q.x), abs(q.y));
    float shine = glow(d, size * .64) + .84 * glow(star, .46) * glow(d, size * 1.5);
    color = lerp(glass, tint, .72 * glow(d, size * 1.65) * flicker);
#endif
    // 最偏的粒子距格边仍有 7 DIP，光晕在此之前淡出。
    color = lerp(color, 1, saturate(shine * (flicker + .5 * pulse)));
    return lerp(color, glass, smoothstep(5, 7, d));
}

float3 illuminate(float3 glass, IslandSurface s, float2 origin, float unfold,
                  float pulse, float crest, float power) {
    float t = theme_time;
    float2 p = (s.uv - .5) * s.size;
    // 横贯整个连通面；超宽卡片增加波峰数，窄胶囊仍然能看到一次完整的明暗交替。
    float x = (s.uv.x - .5) * max(1, s.size.x / 440);
    float y = s.uv.y;
    float phase = 6.283 * x - 1.35 * t;
    float flow = .5 + .5 * cos(phase + 1.9 * y);
    float height = clamp(s.size.y, 24, 170);
#if defined(FX_SKY)
    // 金色电弧：折线沿长边游走，液桥展开时从连接处点亮。
    float3 tint = float3(1, .69, .035);
    float zig = abs(frac(4.7 * x - .45 * t + .15 * sin(10 * x + .51 * t)) - .5)
              + .34 * abs(frac(12.3 * x + .63 * t) - .5)
              + .13 * abs(frac(24.7 * x - .83 * t) - .5);
    float bolt = height * (y - .49 - .19 * sin(phase) - .34 * (zig - .37));
    float energy = .14 + .63 * flow * flow + .48 * crest;
    glass = lerp(glass, float3(.28, .68, 1), .24 * (1 - flow));
    glass = lerp(glass, tint, saturate(.18 * flow + energy * (.54 * glow(bolt, 6) + .68 * glow(bolt, 1.9))));
    float fork = bolt + .14 * height * sin(phase + 2.2 * zig + .75);
    glass = lerp(glass, tint, .62 * energy * glow(fork, .93));
    glass = lerp(glass, 1, saturate(energy * 1.6) * glow(bolt, .78));
#elif defined(FX_TIDE)
    float3 tint = float3(.02, .52, .81);
    float2 water = p / 16 + float2(-.78, .59) * t;
    water += .84 * sin(water.yx * 1.42 + t);
    float lace = sin(water.x) + sin(water.y) + .52 * cos(water.x - water.y + .64 * t);
    glass = lerp(glass, tint, .20 * (1 - flow) + .13 * saturate(lace));
    glass = lerp(glass, 1, .40 * glow(lace, .17) + .17 * glow(lace, .44));
#elif defined(FX_RIBBON)
    float fold = y - .51 - .24 * sin(4.6 * x - t) + .07 * cos(phase + t * .4);
    float3 tint = .67 + .33 * cos(phase + 5 * fold + float3(0, 2.1, 4.2));
    glass = lerp(glass, tint, .16 + .32 * glow(fold, .19) + .25 * crest);
    float hem = abs(fold) - .12 - .06 * cos(phase);
    glass = lerp(glass, 1, .50 * glow(hem * height, 1.2) + .21 * glow(hem, .07));
#elif defined(FX_MOON)
    // 星轨的短尾随亮点一同绕过弧顶，跨周期时平滑衔接。
    float3 tint = float3(1, .79, .39);
    float arc = height * (y - .31 - 1.23 * (s.uv.x - .5) * (s.uv.x - .5) - .12 * sin(.55 * t + 4 * x));
    float star = frac(x - .138 * t + .5) - .5;
    float tail = glow(star, star < 0 ? .15 : .023);
    glass += float3(.055, .14, .26) * flow * glow(arc, .32 * height);
    glass += tint * (.11 + .67 * tail + .22 * crest) * glow(arc, .77);
    glass += tint * glow(arc, 2) * glow(star * min(440, s.size.x), 3);
#elif defined(FX_DEX)
    float3 tint = float3(1, .36, .025);
    float fire = y - .76 + .14 * sin(phase + y * 3) + .093 * sin(21 * x + y * 8 + 2 * t);
    fire += .047 * sin(32 * x + 5 * fire - 2.5 * t);
    glass = lerp(glass, tint, .18 * flow + .40 * glow(fire, .18) + .31 * crest);
    glass = lerp(glass, float3(1, .94, .53), .44 * glow(fire, .046) + .18 * flow * flow);
#elif defined(FX_GARDEN)
    float3 tint = float3(.16, .61, .18);
    float sun = 12 * x + 3.5 * y - .85 * t;
    float shade = sin(sun + .65 * cos(phase)) + .47 * sin(2.7 * sun + t)
                + .43 * cos(p.y * .12 + sin(2 * sun) + .71 * t);
    glass = lerp(glass, tint, .21 * saturate(-shade) + .14 * (1 - flow));
    glass = lerp(glass, float3(1, 1, .81), .42 * saturate(shade) + .32 * crest);
#endif
#if defined(FX_MOON) || defined(FX_TIDE)
    // 涟漪以胶囊为圆心，半径取自几何进度，反向时沿原路收回。
    float ring = length((s.position - origin) / s.size) - unfold;
    glass = lerp(glass, 1, pulse * (.46 * glow(ring, .029) + .20 * glow(ring + .13, .018)));
#endif
    [branch] if (power == 1) {
        glass = particles(glass, p, t, tint, pulse);
        if (pointer_present) {
            float d = distance(theme_pointer, s.position);
            float halo = .29 * glow(d, 34) + (pressed_mask ? .36 * glow(d - 17, 2.5) : 0);
            glass = lerp(glass, lerp(tint, 1, .72), halo);
        }
    }
    return glass;
}
]]
