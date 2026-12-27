#[allow(dead_code)]
#[path = "common/forms.rs"]
mod forms;
#[path = "common/prefs.rs"]
mod prefs;
#[allow(dead_code)]
#[path = "common/theme.rs"]
mod theme;

use island_core::{
    Stage,
    activity::Presentation,
    geometry::Viewport,
    layout::{Monospace, Paint},
    prefs::{Number, PrefsInput, PrefsNode, PreviewResponse, SettingType, SettingValue},
    stage::{Gesture, Input, StageEvent, preview},
    theme::{
        Theme,
        palette::{Role, Usage},
    },
    view::{CanvasOp, Color, Rect, TextStyle, View},
};
use island_script::{PluginRouter, discover};
use island_win::preferences::{Apartment, PreviewRenderer};
use std::{error::Error, fs, path::Path, sync::Arc, time::Duration};

const ID: &str = "pokemon-glass";

#[test]
fn a_rejected_theme_retries_only_the_latest_settings() -> mlua::Result<()> {
    // 模拟宿主拒绝超时批次，手动交错新设置与延后回调，无需靠机器负载触发看门狗。
    mlua::Lua::new()
        .load(
            r#"
            package.path = '../../plugins/pokemon-glass/?.lua'
            local s = { scene='sky', portrait='auto', effects='full', transparency=10,
                        clarity=82, sharpness=100, opacity=94, scale=100, x=70, y=46 }
            local pending, count, change = {}, 0
            island = {
                settings=s, preferences=function() end,
                on=function(event, f) if event=='settings' then change=f end end,
                after=function(_, f) table.insert(pending, f) end,
                theme={apply=function(t)
                    count = count + 1
                    return count == 3 and t.appearance == 'dark'
                end},
            }
            require 'init'
            s.scene = 'moon'
            change(s)
            assert(count == 2 and #pending == 2)
            pending[1]()
            assert(count == 2)
            pending[2]()
            assert(count == 3 and #pending == 2)
            "#,
        )
        .exec()
}

#[test]
fn glass_keeps_the_activity_and_recovers_from_bad_portraits() -> Result<(), Box<dyn Error>> {
    let root = theme::Files::shadow();
    let dir = root.dir.join("plugins").join(ID);
    let src = Path::new("../../plugins").join(ID);
    let store = dir.join("pokemon-glass.store");
    fs::create_dir_all(&store)?;
    for file in ["init.lua", "glass.lua", "effects.lua"] {
        fs::copy(src.join(file), dir.join(file))?;
    }
    for file in fs::read_dir(src.join("assets"))? {
        let file = file?;
        fs::copy(file.path(), store.join(file.file_name()))?;
    }
    let [spec] = discover(&root.dir)?.plugins.try_into().unwrap();
    assert_eq!(spec.id, ID);
    assert_eq!(spec.min_host.as_deref(), Some("0.4.16"));
    assert_eq!(spec.settings["portrait"].as_str(), Some("auto"));
    assert_eq!(spec.settings["effects"].as_str(), Some("full"));
    assert_eq!(spec.settings["transparency"].as_integer(), Some(10));
    let SettingType::Slider(bounds) = &spec.schema.get("transparency").unwrap().kind else {
        panic!("背景透明度须为滑块");
    };
    assert_eq!(
        (bounds.min, bounds.max),
        (Number::Integer(0), Number::Integer(100))
    );
    let config = root.dir.join("config.toml");
    // 让文件选择器走真实的 Header 校验、配置监听和 settings 回调。
    let router = PluginRouter::with_config_writer(move |spec, key, value| {
        assert_eq!(key, "file");
        let mut settings = spec.settings.clone();
        settings.insert(key.into(), value.unwrap());
        let valid = spec.validate_settings(&settings).unwrap();
        let body = toml::to_string(&valid).unwrap();
        fs::write(&config, format!("[plugins.{ID}.settings]\n{body}")).unwrap();
        Ok(valid[key].clone())
    });
    let (host, next) = theme::start_with_router(&root, router.clone());
    let sky = next().unwrap();
    assert!(sky.is_light() && sky.shader.is_some());
    assert!(sky.animated && sky.pointer && !sky.ignore_reduced_motion);
    assert!(!sky.backdrop && sky.passes.is_empty());
    assert!(!sky.has_custom_shape() && sky.typography.is_empty());
    assert_eq!(sky.uniforms[0], [0.82, 1., 1., 0.94]);
    assert_eq!(sky.uniforms[1][..2], [0.70, 0.46]);
    assert_eq!(sky.uniforms[2][..2], [0.10, 1.]);
    assert_eq!(sky.textures.len(), 2);
    assert_eq!(sky.textures[1].natural, (784, 640));
    assert!(!sky.textures[1].opaque);
    // 滑块走偏好页的实时校验和投递路径，避免反复截断配置文件触发额外重扫。
    let set = |settings: &str| {
        router
            .update_live_settings(ID, &settings.parse().unwrap(), &[])
            .unwrap();
        next().unwrap_or_else(|| {
            let view = host.diagnostics();
            let status = view.plugin(ID).map(|p| (&p.health, &p.recent_log));
            panic!("更新 {settings} 时宿主撤回了主题：{status:?}")
        })
    };
    let tuned = set("clarity=33\nsharpness=12\nscale=150\nopacity=0\nx=25\ny=68");
    assert!(sky.same_program(&tuned) && Arc::ptr_eq(&sky.textures, &tuned.textures));
    assert_eq!(tuned.uniforms[0], [0.33, 0.12, 1.5, 0.]);
    assert_eq!(tuned.uniforms[1][..2], [0.25, 0.68]);
    let light = set("effects='light'");
    assert!(sky.same_program(&light) && Arc::ptr_eq(&sky.textures, &light.textures));
    assert!(light.animated && light.uniforms[2][1] > 0. && light.uniforms[2][1] < 1.);
    let backgrounds = [0, 50, 100].map(|value| {
        let t = set(&format!("transparency={value}\nopacity=100\nclarity=100"));
        if value < 100 {
            assert!(sky.same_program(&t) && Arc::ptr_eq(&sky.textures, &t.textures));
        }
        assert_eq!(t.animated, value < 100);
        assert_eq!(t.pointer, value < 100);
        assert_eq!(t.uniforms[2][0], value as f32 / 100.);
        t
    });
    let off = set("effects='off'");
    assert!(!off.animated && !off.pointer && off.uniforms[2][1] == 0.);
    let resumed = set("transparency=99");
    assert!(resumed.animated && resumed.pointer);
    check_clock(&sky, &light, &backgrounds[2], &off, &resumed);

    let mut scenes = vec![sky.clone()];
    for scene in ["tide", "ribbon", "dex", "garden", "moon"] {
        let t = set(&format!("scene='{scene}'"));
        assert_eq!(t.is_light(), scene != "moon");
        assert!(t.animated && t.pointer);
        for prior in &scenes {
            for i in 0..2 {
                assert_ne!(prior.textures[i].source_hash, t.textures[i].source_hash);
            }
        }
        scenes.push(t);
    }
    let moon = scenes.last().unwrap();
    let mixed = set("scene='moon'\nportrait='pikachu'");
    assert_eq!(mixed.textures[0].source_hash, moon.textures[0].source_hash);
    assert_eq!(mixed.textures[1].source_hash, sky.textures[1].source_hash);

    let custom = root.dir.join("本地 立绘.JPG");
    fs::write(&custom, b"not an image")?;
    let bad = set(&format!("portrait='custom'\nfile='{}'", custom.display()));
    assert_eq!(bad.textures[1].source_hash, sky.textures[1].source_hash);
    let session = router.open_preferences(ID)?.unwrap();
    let page = prefs::page(&session);
    assert!(forms::rows(&page).iter().any(|node| matches!(
        node.content(),
        PrefsNode::ManagedSettingsSection { keys: Some(keys), .. }
            if ["effects", "transparency", "clarity"].iter().all(|k| keys.iter().any(|v| v == k))
    )));
    let art = forms::section(&page);
    assert!(forms::notice(art, "无法读取立绘"));
    let (picker, action) = forms::input(art, "立绘文件").unwrap();
    assert!(matches!(
        picker.content(),
        PrefsNode::Input {
            field: PrefsInput::FilePicker {
                directory: false,
                ..
            },
            ..
        }
    ));
    // 修复原文件后路径不变，宿主不会再投递 settings。
    fs::copy(src.join("assets/sky.jpg"), &custom)?;
    assert!(session.action(
        action.clone(),
        Some(SettingValue::String(custom.display().to_string()))
    ));
    let repaired = next().unwrap();
    assert_eq!(
        repaired.textures[1].source_hash,
        sky.textures[0].source_hash
    );
    let page = prefs::page(&session);
    let art = forms::section(&page);
    assert!(!forms::notice(art, "无法读取立绘"));
    let local = root.dir.join("替换 立绘.png");
    image::RgbaImage::from_pixel(96, 64, image::Rgba([1, 2, 3, 255])).save(&local)?;
    forms::change(
        &session,
        art,
        "立绘文件",
        SettingValue::String(local.display().to_string()),
    );
    let chosen = next().unwrap();
    assert_eq!(chosen.textures[1].natural, (96, 64));
    assert_eq!(&chosen.textures[1].bgra[..4], &[3, 2, 1, 255]);
    drop(session);
    fs::remove_file(&local)?;
    let missing = set(&format!(
        "scene='moon'\nportrait='custom'\nfile='{}'",
        local.display()
    ));
    assert_eq!(
        missing.textures[1].source_hash,
        moon.textures[1].source_hash
    );
    fs::remove_dir_all(dir)?;
    assert!(next().is_none());
    host.shutdown()?;

    let _apartment = Apartment::init()?;
    check_transparency(backgrounds)?;
    for scene in &scenes {
        check_width(scene, light.uniforms[2][1])?;
    }
    for theme in [&sky, moon] {
        check_render(theme)?;
    }
    Ok(())
}

fn check_clock(
    full: &Arc<Theme>,
    light: &Arc<Theme>,
    clear: &Arc<Theme>,
    off: &Arc<Theme>,
    resumed: &Arc<Theme>,
) {
    // 使用桌面舞台检查真实刷新请求；偏好页静态预览会冻结 theme_time。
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
    for (theme, reduced, moving) in [
        (full, false, true),
        (light, false, true),
        (clear, false, false),
        (off, false, false),
        (resumed, false, true),
        (resumed, true, false),
    ] {
        let before = stage.theme_inputs().0;
        stage.handle(Input::Theme(Some(theme.clone())), now);
        if Arc::ptr_eq(theme, light) {
            assert_eq!(stage.theme_inputs().0, before, "切换强度不应重置时钟");
        }
        stage.handle(Input::ReducedMotion(reduced), now);
        for _ in 0..90 {
            now += Duration::from_millis(16);
            stage.advance(0.016, now);
        }
        assert!(stage.is_settled());
        let time = stage.theme_inputs().0;
        now += Duration::from_millis(16);
        assert_eq!(stage.advance(0.016, now), moving);
        assert_eq!(stage.theme_inputs().0 > time, moving);
    }
    stage.handle(Input::ReducedMotion(false), now);
    assert!(stage.theme_animated());
    stage.handle(Input::Hidden(true), now);
    assert!(!stage.theme_animated());
}

fn check_width(theme: &Theme, light: f32) -> windows::core::Result<()> {
    // 隐藏立绘和业务内容，按岛内实色像素划分横向十二段，阴影不计入覆盖。
    let mut sample = PreviewResponse {
        views: Default::default(),
        accent: None,
    };
    for (mode, card_width) in [
        (Presentation::Compact, None),
        (Presentation::Expanded, None),
        (Presentation::Expanded, Some(1120.)),
    ] {
        sample.views.expanded.width = card_width;
        let render = |power| {
            let mut look = theme.clone();
            let params = Arc::make_mut(&mut look.uniforms);
            params[0][3] = 0.;
            params[2][..2].copy_from_slice(&[0., power]);
            PreviewRenderer::with_theme(Arc::new(look), None)?.pixels(
                &sample,
                mode,
                None,
                1.,
                f32::MAX,
            )
        };
        let base = render(0.)?;
        let width = base.width as usize;
        let pixels = base.bgra.as_chunks::<4>().0;
        let xs = pixels
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (p[3] == 255).then_some(i % width));
        let left = xs.clone().min().unwrap();
        let span = xs.max().unwrap() + 1 - left;
        if let Some(expected) = card_width {
            assert_eq!(span, expected as usize, "超宽样例应按指定宽度展开");
        }
        for power in [light, 1.] {
            let fx = render(power)?;
            assert_eq!((fx.width, fx.height), (base.width, base.height));
            let mut changed = [0; 12];
            for (i, (a, b)) in pixels.iter().zip(fx.bgra.as_chunks::<4>().0).enumerate() {
                assert_eq!(a[3], b[3], "特效不能改变透明度");
                if a[3] == 255 && (0..3).any(|c| a[c].abs_diff(b[c]) > 3) {
                    let band = (i % width - left) * changed.len() / span;
                    changed[band] += 1;
                }
            }
            assert!(
                changed.iter().all(|&n| n > 5),
                "{mode:?} {span} DIP {power}: {changed:?}"
            );
        }
    }
    Ok(())
}

fn check_transparency([opaque, half, clear]: [Arc<Theme>; 3]) -> windows::core::Result<()> {
    // 业务装饰铺满绿色，前景用实色和半透明红色。全透后有绿底、投影或笔画增厚都应检出。
    let mut sample = PreviewResponse {
        views: Default::default(),
        accent: None,
    };
    sample.views.background = Some(View::canvas(
        1.,
        1.,
        [CanvasOp::Rect {
            rect: Rect::new(0., 0., 1., 1.),
            corner: 0.,
            color: Color::rgb(0x00ff00).into(),
        }],
    ));
    sample.views.compact_leading = Some(View::canvas(
        64.,
        16.,
        [(4., 0xFF0000FF), (28., 0xFF000080)].map(|(x, rgba)| CanvasOp::Rect {
            rect: Rect::new(x, 2., 12., 12.),
            corner: 0.,
            color: Color {
                role: Role::Fixed,
                ..Color::rgba(rgba)
            }
            .into(),
        }),
    ));
    let render = |look| {
        PreviewRenderer::with_theme(look, None)?.pixels(
            &sample,
            Presentation::Compact,
            None,
            2.,
            f32::MAX,
        )
    };
    let solid = render(opaque)?;
    let mid = render(half.clone())?;
    // 同一透明度下，清晰度和立绘不透明度只改变材质的颜色。
    let mut frosted = half;
    Arc::make_mut(&mut Arc::make_mut(&mut frosted).uniforms)[0] = [0., 0., 1., 0.];
    let bare = render(frosted)?;
    assert!(mid.bgra != bare.bgra);
    assert_eq!(mid.bgra.len(), bare.bgra.len());
    for i in (3..mid.bgra.len()).step_by(4) {
        assert_eq!(mid.bgra[i], bare.bgra[i], "像素 {} 的透明度", i / 4);
    }
    let ink = render(clear)?;
    let pixels = ink.bgra.as_chunks::<4>().0;
    assert!(pixels.contains(&[0, 0, 255, 255]));
    assert!(pixels.contains(&[0, 0, 128, 128]));
    assert!(
        pixels
            .iter()
            .all(|&[b, g, r, a]| b == 0 && g == 0 && r == a)
    );
    assert!(
        solid
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count()
            > 5000
    );
    // 预乘 BGRA 的每个通道都应落在两端的中点，允许 GPU 量化有一级误差。
    for (i, &value) in mid.bgra.iter().enumerate() {
        assert!(
            value.abs_diff(solid.bgra[i].midpoint(ink.bgra[i])) <= 1,
            "通道 {i}"
        );
    }
    Ok(())
}

fn check_render(theme: &Arc<Theme>) -> windows::core::Result<()> {
    let mut sample = PreviewResponse {
        views: Default::default(),
        accent: None,
    };
    sample.views.expanded.bottom =
        Some(View::button(View::text("查看", TextStyle::Label)).key("open"));
    let mut button = None;
    for look in [None, Some(theme.clone())] {
        let themed = look.is_some();
        let mut stage =
            preview::settled_with_theme(&sample, Presentation::Expanded, None, Monospace, look)
                .unwrap();
        assert!(stage.is_settled());
        let mut rect = None;
        stage.draw_commands(|c| {
            if c.interactive && matches!(c.paint, Paint::Button(_)) {
                rect = Some(c.rect);
            }
        });
        let rect = rect.expect("按钮不可操作");
        assert_eq!(*button.get_or_insert(rect), rect);
        let p = rect.midpoint();
        stage.handle(Input::Down(p, Gesture::Left), Duration::from_secs(1));
        if themed {
            // 按住期间把背景拉到全透，松手仍应命中原按钮。
            let mut clear = (**theme).clone();
            Arc::make_mut(&mut clear.uniforms)[2][0] = 1.;
            stage.handle(Input::Theme(Some(Arc::new(clear))), Duration::from_secs(1));
        }
        stage.handle(Input::Up(p), Duration::from_secs(1));
        let clicks = stage
            .drain_events()
            .filter(|event| matches!(event, StageEvent::Click { .. }))
            .count();
        assert_eq!(clicks, 1);
    }

    // 在立绘上画相互隔开的窄笔画，按透出全黑或全白桌面的最坏情况检查邻接像素。
    let bars = [
        Role::Primary,
        Role::Secondary,
        Role::Tertiary,
        Role::Disabled,
        Role::Accent,
        Role::Positive,
        Role::Warning,
        Role::Destructive,
    ]
    .map(|role| Color::semantic(role).resolve(Some(theme), Usage::Text));
    sample.views.compact_leading = Some(View::canvas(
        64.,
        16.,
        bars.iter()
            .enumerate()
            .map(|(i, &ink)| CanvasOp::Rect {
                rect: Rect::new(4. + i as f32 * 8., 0., 1., 16.),
                corner: 0.,
                color: ink.into(),
            })
            .collect::<Vec<_>>(),
    ));
    let render = |look, scale| {
        PreviewRenderer::with_theme(look, None)?.pixels(
            &sample,
            Presentation::Compact,
            None,
            scale,
            f32::MAX,
        )
    };
    let mut hidden = theme.clone();
    Arc::make_mut(&mut Arc::make_mut(&mut hidden).uniforms)[0][3] = 0.;
    for px in [1, 2] {
        let frame = render(theme.clone(), px as f32)?;
        let w = frame.width as usize;
        let mut row = &frame.bgra.as_chunks::<4>().0[frame.height as usize / 2 * w..][..w];
        for ink in bars {
            let fg = [ink.b, ink.g, ink.r, 255];
            // 顺序匹配整条笔画，避免不同语义色校正到同色后重复采到第一条。
            let x = row
                .windows(px + 2)
                .position(|v| v[1..=px].iter().all(|&p| p == fg))
                .unwrap_or_else(|| panic!("未找到 {px}px 前景 {ink:?}"));
            for [b, g, r, a] in [row[x], row[x + px + 1]] {
                assert!(r.max(g).max(b) <= a);
                let behind = if theme.is_light() { 0 } else { 255 - a };
                theme::contrast(
                    ink,
                    Color {
                        r: r + behind,
                        g: g + behind,
                        b: b + behind,
                        ..Color::TEXT_PRIMARY
                    },
                    4.5,
                );
            }
            row = &row[x + px + 1..];
        }
        assert!(
            frame.bgra != render(hidden.clone(), px as f32)?.bgra,
            "收起时缺少立绘"
        );
    }
    // 即使拉到全透，系统的辅助功能选项仍优先。
    for high_contrast in [false, true] {
        let mut solid = (**theme).clone();
        solid.high_contrast = high_contrast;
        solid.reduce_transparency = !high_contrast;
        Arc::make_mut(&mut solid.uniforms)[2][0] = 1.;
        let bg = solid.base();
        let plain = render(Arc::new(solid), 2.)?;
        assert!(
            plain
                .bgra
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|&&p| p == [bg.b, bg.g, bg.r, 255])
                .count()
                > 1000
        );
    }
    Ok(())
}
