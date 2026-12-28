//! 真实宿主、JSON 模块和隔离的本机记录，回放赛程、提醒和比分。
#[path = "common/appdata.rs"]
mod appdata;
#[path = "common/cdylib.rs"]
mod cdylib;
#[path = "common/prefs.rs"]
mod prefs;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code, reason = "复用隔离的插件目录")]
#[path = "runtime/support.rs"]
mod support;

use island_core::{
    DockPosition, Stage,
    activity::{ActivitySnapshot, ActivityViews, HostCommand, Presentation},
    geometry::Viewport,
    layout::{self, CompactKind, Identity, Layout, Monospace, NodeId, Paint, TextMeasurer},
    prefs::{PrefsInput, PrefsNode, SettingValue},
    stage::{Gesture, Input, NavigationKey, StageEvent},
    theme::palette::{Role, Usage},
    view::{CanvasBrush, CanvasOp, Color, Rect, TextStyle},
};
use island_script::{PluginEvent, PluginHost, PluginRouter, UnloadResult, discover};
use std::{
    collections::{HashMap, HashSet},
    fs,
    sync::mpsc,
    time::Duration,
};
use support::Fixture;

fn setup(settings: &str) -> Option<Fixture> {
    let f = Fixture::shadow();
    if !appdata::isolated(&f.dir).unwrap() {
        return None;
    }
    let dir = f.dir.join("plugins/football");
    fs::create_dir_all(dir.join("island")).unwrap();
    fs::create_dir_all(dir.join("football.store")).unwrap();
    fs::copy(
        "../../plugins/football/assets/icon.png",
        dir.join("football.store/icon.png"),
    )
    .unwrap();
    fs::copy(
        cdylib::build(&["json"], false).join("island_json.dll"),
        dir.join("island/json.dll"),
    )
    .unwrap();
    for file in fs::read_dir("../../plugins/football").unwrap() {
        let file = file.unwrap();
        if file.path().extension().is_some_and(|ext| ext == "lua") {
            fs::copy(file.path(), dir.join(file.file_name())).unwrap();
        }
    }
    let path = dir.join("init.lua");
    let mut entry = fs::read_to_string(&path).unwrap();
    let start = entry.find("]]").unwrap() + 2;
    let replay = include_str!("../../../plugins/football/tests/replay.lua");
    entry.insert_str(start, &format!("\ndo\n{replay}\nend\n"));
    fs::write(path, entry).unwrap();
    fs::write(
        f.dir.join("config.toml"),
        format!("[plugins.football.settings]\n{settings}"),
    )
    .unwrap();
    Some(f)
}

fn text(view: Layout) -> String {
    view.primitives
        .iter()
        .filter_map(|p| match &p.paint {
            Paint::Text(t) => Some(t.text.content.as_ref()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn expanded(views: &ActivityViews) -> String {
    text(layout::expanded(
        views,
        views.expanded.size,
        1280.,
        &Monospace,
    ))
}

fn compact(s: &ActivitySnapshot) -> String {
    text(layout::compact(
        &s.views,
        1280.,
        CompactKind::Single,
        None,
        &Monospace,
    ))
}

fn stage(
    host: &PluginHost,
    s: &ActivitySnapshot,
    dock: DockPosition,
    height: f32,
) -> Stage<Monospace> {
    let screen = Rect::new(0., 0., 1280., height);
    let mut stage = Stage::new(
        Viewport {
            monitor: screen,
            work: screen,
        },
        false,
        Monospace,
    );
    let now = Duration::ZERO;
    stage.handle(Input::DockPosition(dock), now);
    stage.handle(
        Input::Configure("football".into(), host.plugins()[0].policy.clone()),
        now,
    );
    stage.handle(
        Input::Command(HostCommand::Upsert(Box::new(s.clone()))),
        now,
    );
    stage
}

fn check_motion(host: &PluginHost, s: &ActivitySnapshot) {
    let v = &s.views;
    let full = layout::expanded(v, v.expanded.size, 1280., &Monospace);
    assert!(!layout::minimal(v, Some(&full), &Monospace).has_elements());
    assert!(
        !layout::compact(v, 1280., CompactKind::Single, Some(&full), &Monospace).has_elements()
    );
    for dock in [DockPosition::TopCenter, DockPosition::LeftCenter] {
        // 先让常驻胶囊落稳，再真实点击。只检查展开终态无法区分移动和淡入。
        let mut stage = stage(host, s, dock, 720.);
        for frame in 1..=20 {
            stage.advance(0.05, Duration::from_millis(frame * 50));
        }
        let mut start = HashMap::new();
        stage.draw_commands(|c| {
            if c.opacity > 0. {
                start.insert(c.node.clone(), c.rect.midpoint());
            }
        });
        assert!(start.len() >= 4, "{dock:?} 未显示对阵：{start:?}");
        let point = stage.frame().blobs[0].contour.center;
        stage.handle(Input::Down(point, Gesture::Left), Duration::from_secs(1));
        stage.handle(Input::Up(point), Duration::from_secs(1));
        stage.advance(0.05, Duration::from_millis(1050));
        stage.draw_commands(|c| {
            if c.migrating && c.opacity > 0. && start.get(c.node) != Some(&c.rect.midpoint()) {
                start.remove(c.node);
            }
        });
        assert!(start.is_empty(), "{dock:?} 未随展开移动：{start:?}");
    }
}

fn open(host: &PluginHost, s: &ActivitySnapshot, height: f32) -> (Stage<Monospace>, Duration) {
    let mut stage = stage(host, s, DockPosition::TopCenter, height);
    let mut now = Duration::ZERO;
    stage.handle(Input::OpenActivity(s.id.clone(), false), now);
    settle(&mut stage, &mut now);
    (stage, now)
}

fn settle(stage: &mut Stage<Monospace>, now: &mut Duration) {
    for _ in 0..20 {
        *now += Duration::from_millis(50);
        stage.advance(0.05, *now);
    }
}

#[track_caller]
fn click(host: &PluginHost, s: &ActivitySnapshot, label: &str) {
    let (mut stage, now) = open(host, s, 720.);
    tap(host, &mut stage, now, label);
}

// 预排布局包含隐藏页；在宿主展开后的实际可见页上命中控件。
#[track_caller]
fn tap(host: &PluginHost, stage: &mut Stage<Monospace>, now: Duration, label: &str) {
    let mut point = None;
    stage.draw_commands(|c| {
        if c.interactive
            && matches!(c.paint, Paint::Button(b) if b.accessible_name.as_deref() == Some(label))
        {
            point = Some(c.rect.midpoint());
        }
    });
    let point = point.unwrap_or_else(|| panic!("当前页无法点击 {label}"));
    stage.handle(Input::Down(point, Gesture::Left), now);
    stage.handle(Input::Up(point), now);
    let event = stage
        .drain_events()
        .find(|e| matches!(e, StageEvent::Click { .. }))
        .unwrap();
    assert!(host.route(event));
}

fn step(host: &PluginHost, input: &str) -> Vec<HostCommand> {
    assert!(host.send(
        "football",
        PluginEvent::Custom {
            name: "step".into(),
            payload: Some(input.as_bytes().to_vec()),
        }
    ));
    let mut cmds = vec![];
    loop {
        match support::next(host) {
            HostCommand::Upsert(s) if &*s.id.id == "receipt" => return cmds,
            HostCommand::Alert(a) if &*a.id.plugin == "host" => {
                panic!("回调失败：{input} {}", expanded(&a.views))
            }
            cmd => cmds.push(cmd),
        }
    }
}

#[track_caller]
fn snapshot(cmds: &[HostCommand], channels: &[&str]) -> Box<ActivitySnapshot> {
    let mut alerts = vec![];
    let mut last = None;
    for cmd in cmds {
        match cmd {
            HostCommand::Upsert(s) if &*s.id.id == "main" => last = Some(s),
            HostCommand::Alert(a) => alerts.push(a.channel.as_ref()),
            c => panic!("意外的命令 {c:?}"),
        }
    }
    assert_eq!(alerts, channels);
    last.expect("缺少赛况快照").clone()
}

#[test]
fn booking_spoiler_mask_and_dedup_survive_reload() {
    let Some(f) = setup("") else { return };
    let mut host = f.start();
    let pre = snapshot(&step(&host, "feed pre"), &[]);
    assert!(!pre.active);
    let v = expanded(&pre.views);
    assert!(!v.contains("3 – 1") && v.contains("待定"), "{v}");
    click(&host, &pre, "提醒皇家马德里对巴塞罗那");
    let booked = snapshot(&step(&host, "read"), &[]);
    assert!(expanded(&booked.views).contains("已约"));
    click(&host, &booked, "加星皇家马德里对巴塞罗那");
    let starred = snapshot(&step(&host, "read"), &[]);
    click(&host, &starred, "隐藏本场比分");
    let hidden = snapshot(&step(&host, "read"), &[]);
    assert!(expanded(&hidden.views).contains("揭晓本场"));
    let sent = step(&host, "tick 30");
    let kickoff = snapshot(&sent, &["kickoff"]);
    assert!(kickoff.active);
    assert!(!expanded(&kickoff.views).contains("通知"));
    let default_duration = Some(Duration::from_secs(8));
    assert!(matches!(sent.last(), Some(HostCommand::Alert(a)) if a.duration == default_duration));
    assert_eq!(host.unload("football"), UnloadResult::Exited);

    let mut host = f.start();
    snapshot(&step(&host, "feed pre"), &[]);
    assert!(snapshot(&step(&host, "tick 30"), &[]).active);
    step(&host, "tick 1000");
    let live = snapshot(&step(&host, "feed live"), &[]);
    check_motion(&host, &live);
    let masked = compact(&live);
    assert!(masked.contains("比分已隐藏") && !masked.contains("3 – 1"));
    click(&host, &live, "揭晓皇家马德里对巴塞罗那");
    let shown = snapshot(&step(&host, "read"), &[]);
    check_motion(&host, &shown);
    let score = compact(&shown);
    assert!(
        score.contains("3 – 1") && score.contains("90+3′"),
        "{score}"
    );
    step(&host, "tick 30");
    snapshot(&step(&host, "malformed"), &[]);
    step(&host, "tick 60");
    snapshot(&step(&host, "fail"), &[]);
    let stale = snapshot(&step(&host, "tick 30"), &[]);
    let old = compact(&stale);
    assert!(old.contains("分钟前") && !old.contains("90+3′"));
    click(&host, &stale, "刷新赛程");
    let final_score = snapshot(&step(&host, "feed final"), &[]);
    assert!(expanded(&final_score.views).contains("完场"));
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn resident_match_moves_and_custom_lead_replaces_default() {
    let Some(f) = setup(
        "teams=['86']\nauto='all'\nlead=14\n[plugins.football.channels.scores]\nresident='always'",
    ) else {
        return;
    };
    let mut host = f.start();
    let pre = snapshot(&step(&host, "feed pre"), &[]);
    assert!(!pre.active);
    preview::check(&host, "football", "kickoff", "还剩 14 分钟");
    // 还剩 15 分钟时胶囊按需激活，预约按自定义的 14 分钟提醒。
    let active = snapshot(&step(&host, "tick 30"), &[]);
    assert!(active.active);
    check_motion(&host, &active);
    step(&host, "tick 30");
    snapshot(&step(&host, "feed pre"), &[]);
    snapshot(&step(&host, "tick 30"), &["kickoff"]);
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn time_picker_reschedules_the_previous_day_across_new_year() {
    let Some(f) = setup("auto='all'\nevening=true") else {
        return;
    };
    let spec = discover(&f.dir).unwrap().plugins.remove(0);
    let (send, saved) = mpsc::channel();
    // 通过偏好页回调和 Header 校验写回，再把生效值交给运行中的插件。
    let router = PluginRouter::with_config_writer(move |spec, key, value| {
        let mut settings = spec.settings.clone();
        settings.insert(key.into(), value.unwrap());
        let valid = spec.validate_settings(&settings).unwrap();
        send.send(valid.clone()).unwrap();
        Ok(valid[key].clone())
    });
    let mut host = PluginHost::with_router(router).unwrap();
    // SAFETY: 仅加载隔离目录中的本仓库插件及 JSON 模块。
    unsafe { host.load(spec, None) }.unwrap();
    let booked = snapshot(&step(&host, "evening"), &[]);
    assert!(expanded(&booked.views).contains("12/31 21:00 通知"));
    let session = host.router().open_preferences("football").unwrap().unwrap();
    let page = prefs::page(&session);
    let PrefsNode::Section { children, .. } = page.tabs[0].children[2].content() else {
        panic!("缺少提醒设置")
    };
    assert!(children.iter().any(
        |n| matches!(n.content(), PrefsNode::ManagedSetting { key } if key == "alert_duration")
    ));
    let picker = children
        .iter()
        .find(|n| n.id() == Some("evening_time"))
        .unwrap();
    let PrefsNode::Input {
        field: PrefsInput::TimePicker { value, .. },
        on_change,
        ..
    } = picker.content()
    else {
        panic!("缺少时间选择器")
    };
    assert!(!picker.disabled() && value == "21:00");
    assert!(session.action(
        on_change.clone(),
        Some(SettingValue::String("22:37".into()))
    ));
    let settings = saved.recv_timeout(Duration::from_secs(5)).unwrap();
    // SAFETY: 只应用上面通过该插件 Header 校验的配置。
    unsafe { host.update_settings("football", settings, None) }.unwrap();
    let updated = snapshot(&step(&host, "evening custom"), &[]);
    assert!(expanded(&updated.views).contains("12/31 22:37 通知"));
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn grouped_kickoff_changes_previews_and_settings() {
    let Some(f) = setup("teams=['83','86','1068']\nauto='teams'\nalert_duration=17") else {
        return;
    };
    let mut host = f.start();
    let first = snapshot(&step(&host, "feed many"), &[]);
    // 288 DIP 工作区会把 XL 行距压至 4 DIP，最容易暴露翻页盖住按钮的问题。
    let (mut stage, mut now) = open(&host, &first, 288.);
    let mut before = HashMap::new();
    stage.draw_commands(|c| {
        if c.interactive {
            before.insert(c.node.clone(), c.rect);
        }
    });
    // 在两页同时滑动的中间帧检查位置和点击，翻页落稳后两份重复的操作栏也会重合。
    let point = stage.frame().blobs.last().unwrap().contour.center;
    stage.handle(Input::Wheel { point, delta: -120 }, now);
    now += Duration::from_millis(50);
    stage.advance(0.05, now);
    let mut page_top = None;
    let mut toolbar_bottom = 0f32;
    let mut fixed = 0;
    stage.draw_commands(|c| {
        if matches!(c.paint, Paint::Button(_) | Paint::Choice(_)) {
            if let Some(clip) = c.page_clip {
                page_top = Some(clip.y);
            } else {
                assert!(c.interactive);
                assert_eq!(before.get(c.node), Some(&c.rect));
                toolbar_bottom = toolbar_bottom.max(c.rect.bottom());
                fixed += 1;
            }
        }
    });
    assert!(
        page_top.expect("赛程未翻页") >= toolbar_bottom,
        "翻页盖住操作栏"
    );
    assert_eq!(fixed, 8, "五个导航入口、刷新、防剧透和设置应固定");
    let v = &first.views;
    let full = layout::expanded(v, v.expanded.size, 1280., &Monospace);
    // 每行的主客队徽分列在比分两侧，顶部另有两枚固定队徽。
    assert_eq!(
        full.primitives
            .iter()
            .filter(|p| p.page.is_none() && matches!(p.paint, Paint::Image(..)))
            .count(),
        2
    );
    let rows: Vec<_> = full
        .buttons()
        .filter(|p| p.page == Some(1) && p.rect.width > 270.)
        .map(|p| p.rect)
        .collect();
    assert_eq!(rows.len(), 10);
    for row in &rows {
        assert!(row.height >= 30.);
        let badges: Vec<_> = full
            .primitives
            .iter()
            .filter(|p| {
                p.page == Some(1)
                    && matches!(p.paint, Paint::Image(..))
                    && (p.rect.midpoint().y - row.midpoint().y).abs() < 1.
            })
            .map(|p| p.rect.midpoint().x)
            .collect();
        assert_eq!(badges.len(), 2);
        assert!(badges[0] < row.midpoint().x && badges[1] > row.midpoint().x);
    }
    assert!(rows.windows(2).all(|r| r[0].bottom() <= r[1].y));
    let fixed: Vec<_> = full.buttons().filter(|p| p.page.is_none()).collect();
    assert_eq!(fixed.len(), 8);
    for p in fixed {
        assert!(p.rect.bottom() < rows[0].y, "操作栏必须在赛程上方");
        assert!(p.rect.width >= 30. && p.rect.height >= 30., "{p:?}");
        if let Paint::Button(b) = &p.paint
            && let Some(label) = b.accessible_name.as_deref()
            && label.chars().count() == 2
        {
            let size = Monospace.measure(label, TextStyle::Label, f32::MAX, 1);
            assert!(p.rect.width >= size.width + 12., "{label} 被截断");
        }
    }
    let short = full
        .buttons()
        .find(|p| p.page == Some(0) && p.rect.width > 270.)
        .unwrap();
    assert!(short.rect.y <= rows[0].y, "短列表首行不应下移");
    let board = text(full);
    assert!(board.contains("桑坦德") && board.contains("已约"));
    let session = host.router().open_preferences("football").unwrap().unwrap();
    let page = prefs::page(&session);
    let PrefsNode::Section { children, .. } = page.tabs[0].children[0].content() else {
        panic!("缺少关注管理")
    };
    let PrefsNode::Input {
        field: PrefsInput::MultiSelect { options, .. },
        ..
    } = children[0].content()
    else {
        panic!("缺少赛事多选")
    };
    assert_eq!(options.len(), 29);
    assert!(options.iter().any(|o| o.label == "中国 · 中超"));
    let PrefsNode::Input {
        field: PrefsInput::MultiSelect { options, .. },
        ..
    } = children[1].content()
    else {
        panic!("缺少球队多选")
    };
    assert!(options.len() >= 751);
    assert_eq!(
        options
            .iter()
            .filter(|o| o.label.contains("阿森纳"))
            .count(),
        1
    );
    assert!(options.iter().any(|o| o.label.contains("上海申花")));
    drop(session);
    for (channel, label) in [
        ("scores", "皇家马德里"),
        ("kickoff", "即将开球"),
        ("change", "开球改期"),
        ("goal", "进球"),
        ("half", "中场休息"),
        ("final", "完场"),
    ] {
        preview::check(&host, "football", channel, label);
    }
    let cmds = step(&host, "tick 30");
    let mut screen = snapshot(&cmds, &["kickoff"]);
    let HostCommand::Alert(a) = cmds.last().unwrap() else {
        panic!()
    };
    assert!(expanded(&a.views).contains("等 2 场"));
    assert_eq!(a.duration, Some(Duration::from_secs(17)));
    for (arg, expected) in [("move", 1), ("off", 2), ("off", 0), ("cancel", 2)] {
        click(&host, &screen, "刷新赛程");
        let changes = step(&host, &format!("feed {arg}"));
        screen = snapshot(&changes, &vec!["change"; expected]);
        for cmd in changes {
            if let HostCommand::Alert(a) = cmd {
                assert_eq!(a.duration, Some(Duration::from_secs(17)));
            }
        }
    }
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn pending_kickoff_and_manual_opt_out_override_team_rules() {
    let Some(f) = setup("teams=['83','86','1068']\nauto='teams'\nhide=true") else {
        return;
    };
    let mut host = f.start();
    let error = snapshot(&step(&host, "fail"), &[]);
    assert!(expanded(&error.views).contains("赛程获取失败"));
    click(&host, &error, "刷新赛程");
    let pending = snapshot(&step(&host, "feed tbd"), &[]);
    click(&host, &pending, "取消预约维戈塞尔塔对马德里竞技");
    let opt_out = snapshot(&step(&host, "read"), &[]);
    let layout = layout::expanded(
        &opt_out.views,
        opt_out.views.expanded.size,
        1280.,
        &Monospace,
    );
    assert!(layout.buttons().any(|p| matches!(&p.paint, Paint::Button(b)
        if b.accessible_name.as_deref() == Some("提醒维戈塞尔塔对马德里竞技"))));
    // 待定场次的占位时间进入窗口，已取消的另一场也不能报。
    let due = snapshot(&step(&host, "tick 30"), &[]);
    click(&host, &due, "刷新赛程");
    let confirmed = snapshot(&step(&host, "feed pre"), &["change"]);
    click(&host, &confirmed, "刷新赛程");
    let live = snapshot(&step(&host, "feed live"), &[]);
    assert!(!expanded(&live.views).contains("3 – 1"));
    click(&host, &live, "揭晓皇家马德里对巴塞罗那");
    let revealed = snapshot(&step(&host, "read"), &[]);
    let screen = expanded(&revealed.views);
    assert!(screen.contains("3 – 1") && screen.contains("塞尔塔 已隐藏 马德里竞技"));
    // 带未完成的 HTTP 请求卸载。
    click(&host, &revealed, "刷新赛程");
    step(&host, "read");
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

fn expand(host: &PluginHost) {
    assert!(host.send(
        "football",
        PluginEvent::Presentation("main".into(), Some(Presentation::Expanded))
    ));
}

#[test]
fn crests_download_on_expansion_and_survive_reload() {
    let Some(f) = setup("league='eng.1'") else {
        return;
    };
    let cache = std::path::PathBuf::from(std::env::var_os("ISLAND_TEST_APPDATA").unwrap())
        .join("Island/state/football/crests");
    let mut host = f.start();
    snapshot(&step(&host, "eng pre"), &[]);
    assert!(step(&host, "crests").is_empty());
    expand(&host);
    assert!(step(&host, "crests 359 367").is_empty());
    assert!(step(&host, "crest 359").is_empty());
    assert!(!cache.join("359.png").exists());
    let loaded = snapshot(&step(&host, "crest 367"), &[]);
    let png = fs::read(cache.join("367.png")).unwrap();
    let spurs = island_script::decode_image(&png, None).unwrap();
    assert_eq!(spurs.natural, (1, 1));
    assert_eq!(host.unload("football"), UnloadResult::Exited);

    let mut host = f.start();
    snapshot(&step(&host, "eng pre"), &[]);
    expand(&host);
    let cached = snapshot(&step(&host, "crests 359"), &[]);
    // 赛程行和顶栏都复用热刺的队徽，固定深色衬底在图下方。
    for state in [loaded, cached] {
        let layout = layout::expanded(&state.views, state.views.expanded.size, 1280., &Monospace);
        for size in [23., 46.] {
            assert!(layout.primitives.array_windows().any(|[base, crest]| {
                let (Paint::Canvas(c), Paint::Image(i, _)) = (&base.paint, &crest.paint) else {
                    return false;
                };
                i.source_hash == spurs.source_hash
                    && (base.rect.width, base.rect.height) == (size, size)
                    && base.rect.center() == crest.rect.center()
                    && matches!(&*c.ops, [CanvasOp::Rect { color: CanvasBrush::Solid(ink), corner, .. }]
                        if *corner > 0. && ink.role == Role::Fixed && ink.themed(None) == Color::rgb(0x25364A))
            }));
        }
    }
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn arsenal_follows_across_leagues_and_stats_respect_spoiler_mask() {
    let Some(f) = setup("teams=['359','83']\ncompetitions=['eng.1','esp.1']\nauto='teams'") else {
        return;
    };
    let mut host = f.start();
    let eng = snapshot(&step(&host, "eng pre"), &[]);
    let board = expanded(&eng.views);
    assert!(
        board.contains("阿森纳") && board.contains("已约"),
        "{board}"
    );
    assert!(
        board.contains("28 联赛积分 10") && board.contains("Test Stadium"),
        "{board}"
    );
    assert!(board.contains("9 胜场 2") && board.contains("近五场"));
    assert!(!board.contains("控球"));
    let layout = layout::expanded(&eng.views, eng.views.expanded.size, 1280., &Monospace);
    assert!(layout.primitives.iter().any(|p| matches!(&p.paint, Paint::Text(t)
        if &*t.text.content == "负" && t.text.spans.iter().any(|span| span.highlight
            && span.color.is_some_and(|c| c.role == Role::Adaptive && c.themed(None) == Color::rgb(0xFF9099))))));
    // 主客队数据和条形图沿用同一原色，切换防剧透后不得残留图表。
    fn bars(view: &Layout) -> Option<&[CanvasOp]> {
        view.primitives.iter().find_map(|p| match &p.paint {
            Paint::Canvas(c) if (c.width, c.height) == (270., 4.) => Some(c.ops.as_ref()),
            _ => None,
        })
    }
    let Some([_, home, away]) = bars(&layout) else {
        panic!("缺少双方联赛积分条");
    };
    for (label, rgb, bar) in [("28", 0x65EAC4, home), ("10", 0xC4A6FF, away)] {
        let ink = Color {
            role: Role::Adaptive,
            ..Color::rgb(rgb)
        };
        let line = Color {
            usage: Usage::Series,
            ..ink
        };
        assert!(matches!(bar, CanvasOp::Rect { color: CanvasBrush::Solid(c), .. } if *c == line));
        assert!(
            layout
                .primitives
                .iter()
                .any(|p| matches!(&p.paint, Paint::Text(t)
            if &*t.text.content == label && t.text.color == Some(ink)))
        );
    }
    let name = layout
        .buttons()
        .find_map(|p| match &p.paint {
            Paint::Button(b) if b.plain => b
                .accessible_name
                .as_deref()
                .filter(|s| s.contains("英超") && s.contains("曼联")),
            _ => None,
        })
        .unwrap();
    click(&host, &eng, name);
    let picked = snapshot(&step(&host, "read"), &[]);
    assert!(!compact(&picked).contains("曼联"));
    let updated = layout::expanded(&picked.views, picked.views.expanded.size, 1280., &Monospace);
    assert!(
        updated.primitives.iter().any(|p| p.page.is_none()
            && matches!(&p.paint, Paint::Text(t) if &*t.text.content == "曼联"))
    );
    let rows = |v: &Layout| {
        v.buttons()
            .filter(|p| p.page.is_some())
            .map(|p| p.rect)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rows(&layout),
        rows(&updated),
        "切换盯场只应更新顶栏和选中样式"
    );
    click(&host, &picked, "英超");
    // 西甲请求晚到，既不覆盖英超，也不切回默认联赛。
    let current = snapshot(&step(&host, "feed pre"), &[]);
    assert!(expanded(&current.views).contains("阿森纳"));
    click(&host, &current, "我的关注");
    let mine = snapshot(&step(&host, "read"), &[]);
    let board = expanded(&mine.views);
    assert!(board.contains("阿森纳") && board.contains("皇家马德里"));
    assert!(!board.contains("曼联") && !board.contains("塞尔塔"));
    click(&host, &mine, "英超");
    let pre = snapshot(&step(&host, "read"), &[]);
    click(&host, &pre, "刷新赛程");
    let live = snapshot(&step(&host, "eng live"), &[]);
    let board = expanded(&live.views);
    assert!(
        board.contains("60.2% 控球率 39.8%") && board.contains("17 射门 8"),
        "{board}"
    );
    assert!(!board.contains("射正"));
    assert!(board.contains("B. Saka 45+2′"));
    click(&host, &live, "隐藏本场比分");
    let masked = snapshot(&step(&host, "read"), &[]);
    let board = expanded(&masked.views);
    assert!(!board.contains("Saka"));
    assert!(!board.contains("60.2%") && !board.contains("射门") && !board.contains("3 – 1"));
    assert!(
        bars(&layout::expanded(
            &masked.views,
            masked.views.expanded.size,
            1280.,
            &Monospace
        ))
        .is_none()
    );
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn league_switch_keeps_the_tab_under_the_pointer() {
    let Some(f) = setup("") else { return };
    let mut host = f.start();
    let first = snapshot(&step(&host, "feed many"), &[]);
    let bounds = |s: &ActivitySnapshot| {
        let v = &s.views;
        let layout = layout::expanded(v, v.expanded.size, 1280., &Monospace);
        let tab = layout
            .buttons()
            .find(|p| match &p.paint {
                Paint::Button(b) => b.accessible_name.as_deref() == Some("英超"),
                _ => false,
            })
            .unwrap();
        (layout.size, tab.rect)
    };
    let original = bounds(&first);
    click(&host, &first, "我的关注");
    let loading = snapshot(&step(&host, "read"), &[]);
    assert_eq!(bounds(&loading), original);
    assert!(!expanded(&loading.views).contains("皇家马德里"));
    click(&host, &loading, "英超");
    let switched = snapshot(&step(&host, "read"), &[]);
    assert_eq!(bounds(&switched), original);
    let failed = snapshot(&step(&host, "fail"), &[]);
    assert!(expanded(&failed.views).contains("赛程获取失败"));
    assert_eq!(bounds(&failed), original);
    click(&host, &failed, "刷新赛程");
    let loaded = snapshot(&step(&host, "eng pre"), &[]);
    assert!(expanded(&loaded.views).contains("阿森纳"));
    assert_eq!(bounds(&loaded), original);
    // 临时浏览后收起，单独预约不改变默认浏览范围，不触发赛况。
    click(&host, &loaded, "提醒阿森纳对托特纳姆热刺");
    assert!(host.send("football", PluginEvent::Presentation("main".into(), None)));
    let reopened = snapshot(&step(&host, "read"), &[]);
    assert!(!reopened.active && !compact(&reopened).contains("阿森纳"));
    assert!(expanded(&reopened.views).contains("皇家马德里"));
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn visiting_another_league_preserves_default_and_single_bookings() {
    let Some(f) = setup("auto='all'") else {
        return;
    };
    let mut host = f.start();
    let esp = snapshot(&step(&host, "feed pre"), &[]);
    click(&host, &esp, "英超");
    let loading = snapshot(&step(&host, "read"), &[]);
    assert!(expanded(&loading.views).contains("正在同步赛程"));
    let eng = snapshot(&step(&host, "eng pre"), &[]);
    assert!(!expanded(&eng.views).contains("已约"));
    click(&host, &eng, "提醒阿森纳对托特纳姆热刺");
    let booked = snapshot(&step(&host, "read"), &[]);
    click(&host, &booked, "西甲");
    let back = snapshot(&step(&host, "read"), &[]);
    assert!(expanded(&back.views).contains("皇家马德里"));
    assert_eq!(host.unload("football"), UnloadResult::Exited);
    let mut host = f.start();
    snapshot(&step(&host, "feed pre"), &[]);
    snapshot(&step(&host, "eng pre"), &[]);
    let cmds = step(&host, "tick 30");
    assert!(!snapshot(&cmds, &["kickoff"]).active);
    assert!(
        matches!(cmds.last(), Some(HostCommand::Alert(a)) if expanded(&a.views).contains("等 3 场"))
    );
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn competitions_browse_all_but_only_stars_and_teams_broadcast() {
    let Some(f) = setup("competitions=['chn.1','eng.1']\nteams=['977','15515']\nhalf=true") else {
        return;
    };
    let mut host = f.start();
    snapshot(&step(&host, "eng live"), &[]);
    let all = snapshot(&step(&host, "chn live"), &[]);
    let board = expanded(&all.views);
    assert!(board.contains("阿森纳") && board.contains("北京国安") && board.contains("跟队"));
    assert!(all.active && compact(&all).contains("申花"));
    click(&host, &all, "加星上海申花对上海海港（已跟队）");
    let star = snapshot(&step(&host, "read"), &[]);
    click(&host, &star, "刷新赛程");
    // 同时关注双方又加星只报一次，未关注场次的进球不推送。
    let cmds = step(&host, "chn goal");
    let scored = snapshot(&cmds, &["goal"]);
    assert!(
        matches!(cmds.last(),Some(HostCommand::Alert(a)) if expanded(&a.views).contains("4 – 1"))
    );
    click(&host, &scored, "取消加星上海申花对上海海港（已跟队）");
    let followed = snapshot(&step(&host, "read"), &[]);
    assert!(followed.active);
    click(&host, &followed, "加星北京国安对山东泰山");
    let two = snapshot(&step(&host, "read"), &[]);
    assert!(compact(&two).contains("+1"));
    let layout = layout::expanded(&two.views, two.views.expanded.size, 1280., &Monospace);
    let select = layout
        .buttons()
        .find_map(|p| match &p.paint {
            Paint::Button(b) if b.plain => b
                .accessible_name
                .as_deref()
                .filter(|s| s.starts_with("中超") && s.contains("北京国安")),
            _ => None,
        })
        .unwrap();
    click(&host, &two, select);
    let picked = snapshot(&step(&host, "read"), &[]);
    assert!(compact(&picked).contains("国安"));
    click(&host, &picked, "我的关注");
    let mine = snapshot(&step(&host, "read"), &[]);
    assert!(!expanded(&mine.views).contains("阿森纳"));
    click(&host, &mine, "隐藏本场比分");
    let masked = snapshot(&step(&host, "read"), &[]);
    click(&host, &masked, "刷新赛程");
    let half = snapshot(&step(&host, "chn half"), &["half"]);
    assert!(compact(&half).contains("比分已隐藏"));
    click(&host, &half, "刷新赛程");
    let end = snapshot(&step(&host, "chn final"), &["final"]);
    assert!(expanded(&end.views).contains("揭晓本场") && !compact(&end).contains("3 – 1"));
    let cross = snapshot(&step(&host, "cup asia"), &[]);
    assert!(expanded(&cross.views).contains("亚冠精英"));
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn cup_results_and_stars_are_independent_of_default_league() {
    let Some(f) = setup("teams=['359']") else {
        return;
    };
    let mut host = f.start();
    let cup = snapshot(&step(&host, "cup pens"), &[]);
    let board = expanded(&cup.views);
    for expected in [
        "欧冠",
        "1/8 决赛",
        "次回合",
        "3 – 1",
        "总比分 4 – 4",
        "点球 3 – 5",
        "皇马晋级",
    ] {
        assert!(board.contains(expected), "{expected}: {board}");
    }
    click(&host, &cup, "隐藏本场比分");
    let masked = snapshot(&step(&host, "read"), &[]);
    let board = expanded(&masked.views);
    for hidden in ["总比分", "3 – 1", "3 – 5", "晋级"] {
        assert!(!board.contains(hidden), "{board}");
    }
    let other = snapshot(&step(&host, "cup eng"), &[]);
    assert!(!expanded(&other.views).contains("联赛积分"));
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn catalog_manual_browse_and_stars_survive_reload() {
    let Some(f) = setup("") else { return };
    let mut host = f.start();
    let initial = snapshot(&step(&host, "feed live"), &[]);
    assert!(!initial.active && !compact(&initial).contains("3 – 1"));
    click(&host, &initial, "更多赛事");
    let menu = snapshot(&step(&host, "read"), &[]);
    let board = expanded(&menu.views);
    for title in ["英冠", "中超", "欧冠", "意大利杯", "联赛杯", "解放者杯"] {
        assert!(board.contains(title), "{board}");
    }
    click(&host, &menu, "联赛杯");
    let cup = snapshot(&step(&host, "cup eng"), &[]);
    assert!(!cup.active);
    click(&host, &cup, "加星阿森纳对皇家马德里");
    let starred = snapshot(&step(&host, "tick 30"), &[]);
    assert!(starred.active && !expanded(&starred.views).contains("已约"));
    click(&host, &starred, "全部比赛");
    let all = snapshot(&step(&host, "read"), &[]);
    check_motion(&host, &all);
    click(&host, &all, "西甲");
    let visiting = snapshot(&step(&host, "read"), &[]);
    assert!(expanded(&visiting.views).contains("3 – 1") && compact(&visiting).contains("阿森纳"));
    assert_eq!(host.unload("football"), UnloadResult::Exited);
    let mut host = f.start();
    let restored = snapshot(&step(&host, "cup eng"), &[]);
    assert!(expanded(&restored.views).contains('★'));
    click(&host, &restored, "取消加星阿森纳对皇家马德里");
    let unstarred = snapshot(&step(&host, "read"), &[]);
    assert!(!unstarred.active && !expanded(&unstarred.views).contains("阿森纳"));
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn wheel_reaches_all_500_matches_in_both_directions() {
    let Some(f) = setup("") else { return };
    let mut host = f.start();
    let board = snapshot(&step(&host, "feed limit"), &[]);
    let (mut stage, mut now) = open(&host, &board, 720.);
    expand(&host);
    assert!(step(&host, "crests").is_empty(), "预排页不应下载队徽");
    let point = stage.frame().blobs.last().unwrap().contour.center;
    for delta in [-120, 120] {
        // 预排页有重叠，只统计实际可点击的比赛，验证补页后不跳场、不重复。
        let mut seen = HashSet::new();
        loop {
            stage.draw_commands(|c| {
                if c.interactive
                    && let NodeId::Stable(Identity::Key(key)) = c.node
                    && key.0.starts_with("match:")
                {
                    assert!(seen.insert(key.clone()), "滚动时重复显示 {key:?}");
                }
            });
            stage.handle(Input::Wheel { point, delta }, now);
            let Some(event) = stage
                .drain_events()
                .find(|e| matches!(e, StageEvent::PageChanged(_)))
            else {
                settle(&mut stage, &mut now);
                break;
            };
            assert!(host.route(event));
            for cmd in step(&host, "read") {
                stage.handle(Input::Command(cmd), now);
            }
            settle(&mut stage, &mut now);
        }
        assert_eq!(seen.len(), 500, "滚轮方向 {delta}");
        assert!(step(&host, "crests 90").is_empty());
    }
    stage.handle(Input::BeginNavigation, now);
    for key in [NavigationKey::PageDown, NavigationKey::PageUp] {
        stage.handle(Input::Key(key), now);
        assert!(
            stage
                .drain_events()
                .any(|e| matches!(e, StageEvent::PageChanged(_)))
        );
    }
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}

#[test]
fn legacy_booking_is_not_a_star() {
    let Some(f) = setup("") else { return };
    let state = std::path::PathBuf::from(std::env::var_os("ISLAND_TEST_APPDATA").unwrap())
        .join("Island/state");
    fs::create_dir_all(&state).unwrap();
    fs::write(
        state.join("football.tsv"),
        "esp.1:1\t1797796800\ty\ty\t1797796800\t0\n",
    )
    .unwrap();
    let mut host = f.start();
    let pre = snapshot(&step(&host, "feed pre"), &[]);
    let board = expanded(&pre.views);
    assert!(board.contains("已约") && board.contains("揭晓本场") && !board.contains('★'));
    assert!(!snapshot(&step(&host, "tick 30"), &["kickoff"]).active);
    assert_eq!(host.unload("football"), UnloadResult::Exited);
}
