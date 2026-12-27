#[allow(dead_code)]
#[path = "common/theme.rs"]
mod theme;

use island_core::{
    Stage,
    activity::Presentation,
    geometry::{Point, Viewport},
    layout::{Monospace, Paint},
    prefs::{Number, PreviewResponse, SelectStyle, SelectValue, SettingType},
    stage::{Gesture, Input, StageEvent, preview},
    theme::{
        Theme,
        controls::{States, Surface},
        palette::{Appearance, Role, SurfaceId, Usage},
    },
    view::{CanvasOp, Color, Rect, SegmentedOption, View, ViewKind},
};
use island_script::{PluginRouter, discover};
use island_win::preferences::{Apartment, PreviewRenderer};
use std::{fs, sync::Arc, time::Duration};

// 宿主在不透明底色上按 sRGB 字节叠加反馈层，每层合成后取整。
fn overlay(track: Color, layer: Color) -> Color {
    let a = u32::from(layer.a);
    let mix = |x, y| ((u32::from(x) * (255 - a) + u32::from(y) * a + 127) / 255) as u8;
    Color {
        r: mix(track.r, layer.r),
        g: mix(track.g, layer.g),
        b: mix(track.b, layer.b),
        ..track
    }
}

// GPU 返回预乘 BGRA，叠到纯白桌面时只补未覆盖的部分。
fn on_desktop([b, g, r, a]: [u8; 4], white: bool) -> Color {
    assert!(r.max(g).max(b) <= a);
    let behind = if white { 255 - a } else { 0 };
    Color {
        r: r + behind,
        g: g + behind,
        b: b + behind,
        ..Color::TEXT_PRIMARY
    }
}

fn check_readability<const PX: usize>(
    theme: &Arc<Theme>,
    samples: &[(Color, f32)],
) -> windows::core::Result<()> {
    let mut response = PreviewResponse {
        views: Default::default(),
        accent: None,
    };
    // 用相同间距分别绘制宽、窄笔画，检查正文和两侧透出的玻璃。
    let bars: Vec<_> = samples
        .iter()
        .enumerate()
        .map(|(i, &(ink, _))| CanvasOp::Rect {
            rect: Rect::new(i as f32 * 8., 0., PX as f32 / 2., 18.),
            corner: 0.,
            color: ink.into(),
        })
        .collect();
    response.views.compact_leading = Some(View::canvas(bars.len() as f32 * 8., 18., bars));
    let mut renderer = PreviewRenderer::with_theme(theme.clone(), None)?;
    let frame = renderer.pixels(&response, Presentation::Compact, None, 2., f32::MAX)?;
    let width = frame.width as usize;
    let mut row = &frame.bgra.as_chunks::<4>().0[frame.height as usize / 2 * width..][..width];
    // 默认玻璃检查最不利的黑白桌面；可选流体按设置页建议搭配同明暗的桌面。
    let white = if theme.uniforms[1][1] > 0. {
        theme.is_light()
    } else {
        !theme.is_light()
    };
    for &(ink, minimum) in samples {
        theme::contrast(ink, theme.base(), 4.5);
        let fg = [ink.b, ink.g, ink.r, 255];
        let x = row
            .windows(PX + 2)
            .position(|p| p[0] != fg && p[1..=PX] == [fg; PX] && p[PX + 1] != fg)
            .unwrap_or_else(|| panic!("未找到 {PX}px 前景 {ink:?}"));
        for pixel in [row[x], row[x + PX + 1]] {
            theme::contrast(ink, on_desktop(pixel, white), minimum);
        }
        row = &row[x + PX + 1..];
    }
    Ok(())
}

fn color(part: &Option<Surface>) -> Color {
    match part {
        Some(Surface::Color(c)) => *c,
        _ => panic!("控件应显式配置纯色：{part:?}"),
    }
}

// 按下保留悬停层。两次反馈的绿通道差都应超过探针的 8 级阈值。
fn check_feedback(states: &States, base: Color) -> [Color; 3] {
    let hover = color(&states.hover);
    let press = color(&states.pressed);
    assert!((1..255).contains(&hover.a) && (1..255).contains(&press.a));
    let hovered = overlay(base, hover);
    let pressed = overlay(hovered, press);
    assert!(hovered.g.abs_diff(base.g) > 8);
    assert!(hovered.g.abs_diff(pressed.g) > 8);
    [base, hovered, pressed]
}

fn check_palette(theme: &Arc<Theme>) -> windows::core::Result<()> {
    let mut samples = Vec::new();
    let primary = Color::semantic(Role::Primary).resolve(Some(theme), Usage::Text);
    assert_eq!(primary.g < 32, theme.is_light());
    for role in [
        Role::Primary,
        Role::Secondary,
        Role::Tertiary,
        Role::Disabled,
        Role::Accent,
        Role::Positive,
        Role::Warning,
        Role::Destructive,
    ] {
        let ink = Color::semantic(role).resolve(Some(theme), Usage::Text);
        assert_eq!(ink.a, 255);
        samples.push((ink, 4.5));
    }
    let seed = Color {
        role: Role::Adaptive,
        ..Color::rgba(0x62E0BE80)
    };
    for (usage, minimum) in [(Usage::Text, 4.5), (Usage::Icon, 3.), (Usage::Series, 3.)] {
        let ink = seed.resolve(Some(theme), usage);
        assert_eq!(ink.a, 255);
        assert!(ink.g > ink.b && ink.b > ink.r);
        samples.push((ink, minimum));
    }
    // 徽标按局部底色配对。
    let fill = Color::surface(SurfaceId::Destructive).themed(Some(theme));
    let label = Color::on_surface(SurfaceId::Destructive).themed(Some(theme));
    theme::contrast(label, fill, 4.5);

    let button = &theme.controls.button.normal;
    let normal = overlay(theme.base(), color(&button.states.background));
    for bg in check_feedback(&button.states, normal) {
        theme::contrast(button.foreground.unwrap(), bg, 4.5);
    }
    // 选中按钮仍叠加悬停、按下两层，蓝字在三种状态下都应可读。
    for bg in check_feedback(&button.states, color(&button.selected)) {
        theme::contrast(button.selected_foreground.unwrap(), bg, 4.5);
    }
    let toggle = &theme.controls.toggle;
    let off = color(&toggle.states.background);
    let on = color(&toggle.fill);
    let thumb = color(&toggle.thumb);
    assert!(off.r < off.g && off.g < off.b);
    assert!(on.g > on.r && on.g > on.b);
    for track in [off, on] {
        for state in check_feedback(&toggle.states, track) {
            samples.push((state, 3.));
            theme::contrast(state, thumb, 4.5);
        }
    }
    check_readability::<8>(theme, &samples)?;
    check_readability::<1>(theme, &samples)
}

#[test]
fn glass_defaults_to_clear_without_desktop_sampling() {
    let (root, _) = theme::install("liquid-glass");
    let [spec] = discover(&root.dir).unwrap().plugins.try_into().unwrap();
    assert_eq!(spec.id, "liquid-glass");
    assert_eq!(spec.version, "0.5.1");
    assert_eq!(spec.min_host.as_deref(), Some("0.4.16"));
    for (key, choices) in [
        ("mode", [("clear", "清透"), ("dark", "深色")]),
        ("wallpaper", [("none", "无"), ("flow", "流体")]),
    ] {
        let SettingType::Select { options, style } = &spec.schema.get(key).unwrap().kind else {
            panic!("{key} 须为选择项");
        };
        if key == "wallpaper" {
            assert_eq!(*style, SelectStyle::Dropdown);
        }
        assert_eq!(spec.settings[key].as_str(), Some(choices[0].0));
        assert_eq!(options.len(), choices.len());
        for (option, (value, label)) in options.iter().zip(choices) {
            assert_eq!(option.value, SelectValue::String(value.into()));
            assert_eq!(option.label, label);
        }
    }
    assert!(spec.schema.get("backdrop").is_none());
    for (key, max) in [
        ("transmission", 100),
        ("blur", 100),
        ("refraction", 200),
        ("highlight", 200),
        ("dispersion", 200),
        ("shadow", 200),
    ] {
        let SettingType::Slider(bounds) = &spec.schema.get(key).unwrap().kind else {
            panic!("{key} 须为滑块");
        };
        assert_eq!(
            (bounds.min, bounds.max),
            (Number::Integer(0), Number::Integer(max)),
            "{key}"
        );
    }
}

fn check_idle(theme: &Arc<Theme>) {
    assert!(!theme.backdrop && !theme.animated && !theme.pointer && !theme.ignore_reduced_motion);
    assert!(theme.shader.is_some() && theme.passes.is_empty() && theme.textures.is_empty());
    // 静态预览会冻结时钟；用桌面舞台验证鼠标在岛内外移动都不会一直请求新帧。
    let area = Rect::new(0., 0., 1280., 720.);
    let mut stage = Stage::new(
        Viewport {
            monitor: area,
            work: area,
        },
        false,
        Monospace,
    );
    let mut now = Duration::ZERO;
    stage.handle(Input::Theme(Some(theme.clone())), now);
    let dt = Duration::from_secs_f32(1. / 60.);
    for y in [None, Some(500.), Some(20.)] {
        for i in 0..720 {
            now += dt;
            if let Some(y) = y {
                stage.sample_pointer(Some(Point::new(640. + (i % 6) as f32, y)), now);
            }
            let draw = stage.advance(dt.as_secs_f32(), now);
            if i >= 120 {
                assert!(!draw && stage.is_settled());
            }
        }
        assert!(!stage.frame().blobs.is_empty());
    }
}

fn check_selection(theme: &Arc<Theme>, transparent: Arc<Theme>) -> windows::core::Result<()> {
    let mut response = PreviewResponse {
        views: Default::default(),
        accent: None,
    };
    response.views.expanded.bottom = Some(
        View::new(ViewKind::Segmented {
            value: "收藏".into(),
            options: ["收藏", "下载"]
                .map(|s| SegmentedOption {
                    key: s.into(),
                    label: s.into(),
                    disabled: false,
                })
                .into(),
            color: None,
            generation: 1,
        })
        .key("tabs")
        .frame(Some(160.), Some(36.)),
    );
    let mode = Presentation::Expanded;
    let mut renderer = PreviewRenderer::with_theme(theme.clone(), None)?;
    let frame = renderer.pixels(&response, mode, None, 2., f32::MAX)?;
    let pixels = frame.bgra.as_chunks::<4>().0;
    let style = &theme.controls.segmented;
    assert!(matches!(style.fill, Some(Surface::Canvas(_))));
    let selected = style.selected_foreground.unwrap();
    assert!(selected.b > selected.g && selected.g > selected.r);
    // 在最左笔画外侧避开抗锯齿，逐行检查镜片和底托。选中后宿主会淡出反馈层。
    for ink in [selected, style.foreground.unwrap()] {
        let fg = [ink.b, ink.g, ink.r, 255];
        let rows = pixels.chunks_exact(frame.width as usize);
        let left = rows
            .clone()
            .filter_map(|row| row.iter().position(|&p| p == fg))
            .min()
            .expect("未绘制分段标签");
        for row in rows.filter(|row| row.contains(&fg)) {
            let bg = on_desktop(row[left - 6], !theme.is_light());
            if ink == selected {
                theme::contrast(ink, bg, 4.5);
            } else {
                for state in check_feedback(&style.states, bg) {
                    theme::contrast(ink, state, 4.5);
                }
            }
        }
    }

    // 按下未选中的选项后调到全透，松手时原选项仍须响应一次。
    let mut stage =
        preview::settled_with_theme(&response, mode, None, Monospace, Some(theme.clone())).unwrap();
    let mut point = None;
    stage.draw_commands(|c| {
        if c.interactive && matches!(c.paint, Paint::Choice(choice) if !choice.selected) {
            point = Some(c.rect.midpoint());
        }
    });
    let p = point.expect("未找到可点击的分段选项");
    let now = Duration::from_secs(1);
    stage.handle(Input::Down(p, Gesture::Left), now);
    stage.handle(Input::Theme(Some(transparent)), now);
    stage.handle(Input::Up(p), now);
    assert_eq!(
        stage
            .drain_events()
            .filter(|e| matches!(e, StageEvent::Click { .. }))
            .count(),
        1
    );
    Ok(())
}

#[test]
fn glass_reuses_the_shader_stops_redrawing_and_withdraws_on_unload() -> windows::core::Result<()> {
    let (root, file) = theme::install("liquid-glass");
    // 从旧版本升级，即使持久化了已删除的开关也不能再采集桌面。
    fs::write(
        root.dir.join("config.toml"),
        "[plugins.liquid-glass.settings]\nbackdrop=true",
    )
    .unwrap();
    let router = PluginRouter::default();
    let (host, next) = theme::start_with_router(&root, router.clone());
    let initial = next().unwrap();
    assert_eq!(initial.appearance, Appearance::Light);
    assert_eq!(initial.layout.capsule.slot_max_width, 200.);
    assert_eq!(initial.base().a, 255);
    let set = |settings: &str| {
        router
            .update_live_settings("liquid-glass", &settings.parse().unwrap(), &[])
            .unwrap();
        next().unwrap()
    };
    // 只有切换明暗外观才需要同时更换色板和控件。
    let updated = |prev: &Theme, theme: &Theme| {
        assert!(prev.same_program(theme));
        assert!(Arc::ptr_eq(
            prev.palette.as_ref().unwrap(),
            theme.palette.as_ref().unwrap()
        ));
        assert!(Arc::ptr_eq(&prev.controls, &theme.controls));
        assert!(!theme.backdrop && !theme.animated && !theme.pointer);
    };
    assert_eq!(
        &*initial.uniforms,
        &[[0.30, 0.10, 0.70, 0.90], [0.55, 0., 0.75, 0.]]
    );
    let zero = set("transmission=0\nblur=0\nrefraction=0\nhighlight=0\nshadow=0\ndispersion=0");
    updated(&initial, &zero);
    assert_eq!(&*zero.uniforms, &[[0.; 4]; 2]);
    let full = set(
        "transmission=100\nblur=100\nrefraction=200\nhighlight=200\nshadow=200\ndispersion=200",
    );
    updated(&zero, &full);
    assert_eq!(&*full.uniforms, &[[1., 1., 2., 2.], [2., 0., 2., 0.]]);
    let flow = set("wallpaper='flow'");
    updated(&initial, &flow);
    assert_eq!(flow.uniforms[0], initial.uniforms[0]);
    assert_eq!(flow.uniforms[1], [0.55, 1., 0.75, 0.]);
    let dark = set("mode='dark'");
    assert_eq!(dark.appearance, Appearance::Dark);
    assert_eq!(dark.uniforms, initial.uniforms);
    let dark_clear = set("mode='dark'\ntransmission=100");
    updated(&dark, &dark_clear);
    let dark_flow = set("mode='dark'\nwallpaper='flow'");
    updated(&dark, &dark_flow);
    assert_eq!(dark_flow.uniforms, flow.uniforms);
    fs::remove_file(file).unwrap();
    assert!(next().is_none());
    host.shutdown().unwrap();
    let _apartment = Apartment::init()?;
    check_selection(&initial, full)?;
    check_selection(&dark, dark_clear)?;
    for theme in [&initial, &flow, &dark, &dark_flow] {
        check_idle(theme);
        check_palette(theme)?;
    }
    Ok(())
}
