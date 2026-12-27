//! 真实插件线程、XML 解析和隔离的本机记录。HTTP 使用本地回放或回环服务，不启动浏览器。
#[allow(dead_code, reason = "只使用实际的控件和设置动作")]
#[path = "common/activity.rs"]
mod activity;
#[path = "common/appdata.rs"]
mod appdata;
#[path = "common/cdylib.rs"]
mod cdylib;
#[path = "common/forms.rs"]
mod forms;
#[allow(dead_code, reason = "复用消息插件夹具，不需要图片")]
#[path = "common/inbox.rs"]
mod inbox;
#[path = "common/prefs.rs"]
mod prefs;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code, reason = "复用隔离夹具、HTTP 注入和有界等待")]
#[path = "runtime/support.rs"]
mod support;

use activity::{button, click};
use forms::{change, collection, notice, press, rows};
use inbox::{activity, compact, expanded, labels, step};
use island_core::{
    activity::{ActivityId, AlertEndReason, AlertSnapshot, HostCommand},
    arbiter::Owner,
    layout::{self, Identity, Layout, Monospace, NodeId, Paint, Slot, ViewPath},
    prefs::{
        ActionId, PrefsInput, PrefsNode, PrefsPage, SelectStyle, SelectValue, SettingType,
        SettingValue,
    },
    stage::{PageChange, StageEvent},
    view::ViewKind,
};
use island_script::{PluginHost, PreferenceDraft, PrefsSession, UnloadResult};
use prefs::page;
use std::{
    env, fs,
    path::PathBuf,
    sync::{Arc, mpsc::Receiver},
    time::Duration,
};
use support::Fixture;

const ONE: &str = "feeds = [{ id='a', url='https://example.org/a' }]";
const EMPTY: &str = "<rss><channel><title>林间周报</title></channel></rss>";
const OLD: &str = "<rss><channel><title>林间周报</title><item><guid>1</guid><title>旧闻</title></item></channel></rss>";
const NEWS: &str = r#"<rss><channel><title>林间周报</title>
    <item><guid>3</guid><title>雪后漫步</title><link>/walk</link><description><![CDATA[<p>看见了<b>松鼠</b></p>]]></description></item>
    <item><guid>2</guid><title>观鸟笔记</title></item>
    <item><guid>1</guid><title>更正旧标题</title></item></channel></rss>"#;

fn activity_id() -> ActivityId {
    ActivityId::new("rss", "inbox")
}

fn history() -> PathBuf {
    PathBuf::from(env::var_os("LOCALAPPDATA").unwrap()).join("Island/state/rss-seen")
}

fn install(settings: &str) -> Option<Fixture> {
    let f = Fixture::shadow();
    if !appdata::isolated(&f.dir).unwrap() {
        return None;
    }
    let dir = f.dir.join("plugins/rss");
    fs::create_dir_all(dir.join("island")).unwrap();
    fs::create_dir(dir.join("rss.store")).unwrap();
    fs::copy(
        "../../plugins/rss/assets/icon.png",
        dir.join("rss.store/icon.png"),
    )
    .unwrap();
    let dll = cdylib::build(&["rss"], false);
    fs::copy(dll.join("island_rss.dll"), dir.join("island/rss.dll")).unwrap();
    for file in ["model.lua", "view.lua", "fetch.lua", "prefs.lua"] {
        fs::copy(format!("../../plugins/rss/{file}"), dir.join(file)).unwrap();
    }
    fs::write(
        f.dir.join("config.toml"),
        format!("[plugins.rss.settings]\n{settings}"),
    )
    .unwrap();
    Some(f)
}

fn fixture(settings: &str) -> Option<Fixture> {
    let f = install(settings)?;
    f.install_with_http("rss", include_str!("../../../plugins/rss/tests/http.lua"));
    fs::rename(
        f.dir.join("plugins/rss.lua"),
        f.dir.join("plugins/rss/init.lua"),
    )
    .unwrap();
    Some(f)
}

fn has(view: &Layout, text: &str) -> bool {
    labels(view).iter().any(|s| s.contains(text))
}

fn screen(host: &PluginHost, input: &str) -> Layout {
    expanded(&activity(&step(host, input)).views)
}

fn select(host: &PluginHost, view: &Layout, label: &str) {
    let choice = view
        .buttons()
        .find(|p| matches!(&p.paint, Paint::Choice(c) if &*c.label == label))
        .unwrap();
    assert!(host.route(StageEvent::Click {
        serial: 1,
        owner: Owner::Activity(activity_id()),
        node: choice.id.clone(),
        path: choice.path.clone(),
        toggle: None,
    }));
}

fn alerts(commands: &[HostCommand]) -> Vec<&AlertSnapshot> {
    commands
        .iter()
        .filter_map(|cmd| match cmd {
            HostCommand::Alert(a) => Some(a.as_ref()),
            _ => None,
        })
        .collect()
}

fn activate(host: &PluginHost, alert: &AlertSnapshot) {
    assert!(alert.clickable);
    assert!(host.route(StageEvent::AlertEnded(
        alert.id.clone(),
        alert.revision,
        AlertEndReason::Activated(1)
    )));
}

fn saved(writes: &Receiver<PreferenceDraft>) -> toml::Table {
    writes
        .recv_timeout(Duration::from_secs(2))
        .unwrap()
        .settings
}

fn card(p: &PrefsPage) -> &[PrefsNode] {
    let PrefsNode::Card { children, .. } = rows(p)[0].content() else {
        panic!("缺少快速添加卡片")
    };
    children
}

fn subscribe(session: &PrefsSession, p: &PrefsPage, url: &str) -> Arc<PrefsPage> {
    let PrefsNode::Stack { children, .. } = card(p)[0].content() else {
        panic!("缺少地址输入框")
    };
    let PrefsNode::Action(add) = children[1].content() else {
        panic!("缺少添加按钮")
    };
    assert_eq!(add.label, "添加订阅");
    assert!(matches!(add.on_click, ActionId::Named(_)));
    // 鼠标按下先提交失焦的文字，随后点击仍来自旧页面。
    change(
        session,
        children,
        "订阅地址或网站首页",
        SettingValue::String(url.into()),
    );
    assert!(session.action(add.on_click.clone(), None));
    page(session)
}

#[test]
fn preference_dropdowns_keep_existing_selections() {
    let Some(f) = fixture(
        r#"
        alert_content = "summary"
        alert_click = "original"
        compact = "headline"
        start_tab = "sources"
        feeds = [{id="a", url="https://example.org/a", mode="priority"}]"#,
    ) else {
        return;
    };
    let mut host = f.start();
    let spec = &host.plugins()[0];
    assert!(spec.settings_diagnostics.is_empty());
    for (key, value) in [
        ("alert_content", "summary"),
        ("alert_click", "original"),
        ("compact", "headline"),
        ("start_tab", "sources"),
    ] {
        assert!(
            matches!(
                spec.schema.get(key).unwrap().kind,
                SettingType::Select {
                    style: SelectStyle::Dropdown,
                    ..
                }
            ),
            "{key}"
        );
        assert_eq!(spec.settings[key].as_str(), Some(value));
    }
    let session = host.router().open_preferences("rss").unwrap().unwrap();
    let edit = collection(&page(&session)).0[0].on_edit.clone().unwrap();
    assert!(session.action(edit, None));
    let draft = page(&session);
    let (mode, _) = forms::input(rows(&draft), "新文章").unwrap();
    assert!(matches!(
        mode.content(),
        PrefsNode::Input {
            field: PrefsInput::SearchSelect {
                value: Some(SelectValue::String(value)), searchable: false, options,
            }, ..
        } if value == "priority" && options.len() == 3
    ));
    drop(session);
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
}

#[test]
fn quick_add_discovers_validates_reuses_and_edits_a_subscription() {
    let Some(f) = fixture("") else { return };
    let (mut host, writes) = f.start_with_drafts();
    assert!(has(&screen(&host, "idle"), "添加第一份订阅"));
    for id in ["inbox", "updates", "priority"] {
        preview::check(&host, "rss", id, "山野周刊");
    }
    step(&host, "idle");
    let session = host.router().open_preferences("rss").unwrap().unwrap();
    let p = page(&session);
    assert_eq!(p.tabs.len(), 3);
    let invalid = subscribe(&session, &p, "https://user:pass@example.org/a");
    assert!(notice(card(&invalid), "不含账号密码"));
    subscribe(&session, &invalid, " example.org/site  ");
    step(
        &host,
        r#"200 site <html><link rel="alternate" type="application/rss+xml" title="随笔" href="/a"></html>"#,
    );
    let options = page(&session);
    step(&host, "idle");
    let PrefsNode::Row {
        title,
        trailing: Some(t),
        ..
    } = card(&options)[2].content()
    else {
        panic!("缺少网站候选")
    };
    assert_eq!(title, "随笔");
    let PrefsNode::Action(add) = t.content() else {
        panic!("无法选择")
    };
    assert!(session.action(add.on_click.clone(), None));
    step(&host, &format!("200 a {OLD}"));
    let settings = saved(&writes);
    assert_eq!(
        settings["feeds"][0]["url"].as_str(),
        Some("https://example.org/a")
    );
    assert!(!settings.to_string().contains("旧闻"));
    activity::change(&mut host, settings);
    let view = screen(&host, "absent a");
    assert!(has(&view, "旧闻"), "{:?}", labels(&view));
    let current = page(&session);
    assert_eq!(collection(&current).0[0].title, "林间周报");
    let duplicate = subscribe(&session, &current, "https://EXAMPLE.org:443/a#xml");
    assert!(notice(card(&duplicate), "已在订阅"));
    let item = &collection(&duplicate).0[0];
    assert!(session.action(item.on_edit.clone().unwrap(), None));
    let mut draft = page(&session);
    for (label, value) in [
        ("自定义名称", SettingValue::String("每周随笔".into())),
        ("单独设置来源颜色", SettingValue::Bool(true)),
        ("来源颜色", SettingValue::String("#44C7AC".into())),
        ("刷新间隔（0 跟随默认）", SettingValue::Integer(15)),
        (
            "仅提醒含任一关键词的文章",
            SettingValue::Array(vec![SettingValue::String("树".into())]),
        ),
    ] {
        draft = change(&session, rows(&draft), label, value);
    }
    press(&session, &draft, "保存");
    let edit = saved(&writes);
    assert_eq!(edit["feeds"][0]["name"].as_str(), Some("每周随笔"));
    assert_eq!(edit["feeds"][0]["color"].as_str(), Some("#44C7AC"));
    assert_eq!(edit["feeds"][0]["interval"].as_integer(), Some(15));
    assert_eq!(edit["feeds"][0]["include"][0].as_str(), Some("树"));
    drop(session);
    activity::change(&mut host, edit);
    assert!(has(&screen(&host, "absent a"), "每周随笔"));
    step(&host, "tick 14");
    step(&host, "absent a");
    step(&host, "tick 1");
    step(&host, "cached a");
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
}

#[test]
fn manual_add_tests_before_saving_and_can_pause_a_request() {
    let Some(f) = fixture("") else { return };
    let (mut host, writes) = f.start_with_drafts();
    let session = host.router().open_preferences("rss").unwrap().unwrap();
    press(&session, &page(&session), "手动配置");
    let draft = change(
        &session,
        rows(&page(&session)),
        "订阅地址",
        SettingValue::String("https://example.org/a".into()),
    );
    let draft = change(
        &session,
        rows(&draft),
        "新文章",
        SettingValue::String("mute".into()),
    );
    assert!(forms::input(rows(&draft), "仅提醒含任一关键词的文章").is_none());
    press(&session, &draft, "测试连接");
    page(&session);
    step(&host, &format!("200 a {OLD}"));
    let tested = page(&session);
    assert!(notice(rows(&tested), "连接成功") && writes.try_recv().is_err());
    press(&session, &tested, "保存");
    let settings = saved(&writes);
    assert_eq!(settings["feeds"][0]["mode"].as_str(), Some("mute"));
    activity::change(&mut host, settings);
    step(&host, "waiting a");
    let toggle = collection(&page(&session)).0[0].on_toggle.clone().unwrap();
    assert!(session.action(toggle, Some(SettingValue::Bool(false))));
    activity::change(&mut host, saved(&writes));
    assert!(has(&screen(&host, "idle"), "订阅已暂停"));
    assert!(!history().exists());
    let remove = collection(&page(&session)).0[0].on_delete.clone().unwrap();
    assert!(session.action(remove, None));
    let deleted = saved(&writes);
    assert_eq!(deleted["feeds"].as_array().unwrap().len(), 0);
    activity::change(&mut host, deleted);
    assert!(has(&screen(&host, "idle"), "添加第一份订阅"));
    let empty = page(&session);
    assert!(collection(&empty).0.is_empty());
    // 关闭偏好页也会撤销快速添加，不写入未验证的地址。
    subscribe(&session, &empty, "https://example.org/a");
    step(&host, "waiting a");
    drop(session);
    step(&host, "idle");
    assert!(writes.try_recv().is_err());
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
}

#[test]
fn background_updates_merge_open_and_remember_only_local_ids() {
    let Some(f) = fixture(ONE) else { return };
    let mut host = f.start();
    let old = step(&host, &format!("200 a {OLD}"));
    assert!(!activity(&old).active && alerts(&old).is_empty());
    assert!(alerts(&step(&host, "tick 60")).is_empty());
    step(&host, "cached a");
    let unchanged = screen(&host, "304 a");
    assert!(has(&unchanged, "旧闻"));
    click(&host, &unchanged, "刷新全部订阅");
    let new = step(&host, &format!("200 a {NEWS}"));
    assert!(activity(&new).active);
    assert!(has(&compact(&activity(&new).views, None), "2"));
    let batch = step(&host, "tick 1");
    let [alert] = alerts(&batch)[..] else {
        panic!("同源新文章应合并提醒")
    };
    assert_eq!(&*alert.channel, "updates");
    let banner = expanded(&alert.views);
    assert!(has(&banner, "2 篇更新") && has(&banner, "雪后漫步"));
    activate(&host, alert);
    let article = screen(&host, "absent a");
    assert!(
        article
            .primitives
            .iter()
            .any(|p| matches!(&p.paint, Paint::ScrollText(t) if t.content.contains("看见了松鼠")))
    );
    click(&host, &article, "打开原文");
    let opened = screen(&host, "opened https://example.org/walk");
    click(&host, &opened, "返回文章列表");
    let list = screen(&host, "absent a");
    button(&list, "未读，林间周报，观鸟笔记");
    button(&list, "林间周报，雪后漫步");
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
    let raw = fs::read_to_string(history()).unwrap();
    assert!(!raw.contains("雪后漫步") && !raw.contains("example.org"));
    let mut host = f.start();
    let restored = step(&host, &format!("200 a {NEWS}"));
    assert!(activity(&restored).active);
    assert!(alerts(&step(&host, "tick 1")).is_empty());
    let list = expanded(&activity(&restored).views);
    button(&list, "未读，林间周报，观鸟笔记");
    click(&host, &list, "全部已读");
    assert!(!activity(&step(&host, "absent a")).active);
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
}

#[test]
fn list_and_alert_open_the_exact_article_or_keep_a_readable_fallback() {
    let Some(f) = fixture(&format!("{ONE}\nalert_click = 'original'")) else {
        return;
    };
    let mut host = f.start();
    step(&host, &format!("200 a {EMPTY}"));
    step(&host, "tick 60");
    let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom" xml:base="blog/"><title>随笔</title>
        <entry><id>1</id><title>新文章</title><link rel="self" href="/api"/>
        <link href="story?a=1&amp;b=2#start"/><summary>第一段</summary></entry></feed>"#;
    let list = screen(&host, &format!("200 a {atom}"));
    step(&host, "unopened");
    let click_alert = || {
        let batch = step(&host, "tick 1");
        let [alert] = alerts(&batch)[..] else {
            panic!("缺少提醒")
        };
        activate(&host, alert);
    };
    click_alert();
    let target = "opened https://example.org/blog/story?a=1&b=2#start";
    let seen = step(&host, target);
    assert!(!activity(&seen).active);
    let read = expanded(&activity(&seen).views);
    button(&read, "随笔，新文章");
    assert!(
        button(&list, "打开原文，新文章").rect.x
            >= button(&list, "未读，随笔，新文章").rect.right()
    );
    step(&host, "fail-open");
    click(&host, &read, "打开原文，新文章");
    let detail = screen(&host, "unopened");
    assert!(has(&detail, "未能打开浏览器"));
    click(&host, &detail, "打开原文");
    let retry = screen(&host, target);
    assert!(!has(&retry, "未能打开浏览器"));
    click(&host, &retry, "返回文章列表");
    let list = screen(&host, "unopened");
    click(&host, &list, "打开原文，新文章");
    let list = screen(&host, target);
    click(&host, &list, "刷新全部订阅");
    step(
        &host,
        "200 a <feed><entry><id>2</id><title>无外链</title><link href='file:///c:/file'/></entry></feed>",
    );
    click_alert();
    let detail = screen(&host, "unopened");
    assert!(detail.primitives.iter().any(|p| matches!(&p.paint, Paint::ScrollText(t) if t.content.contains("无外链") && t.content.contains("未提供"))));
    assert!(!has(&detail, "打开原文"));
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
}

#[test]
fn pager_handles_long_titles_source_filters_and_returning_from_an_article() {
    let Some(f) = fixture(ONE) else { return };
    let mut host = f.start();
    let baseline = step(&host, &format!("200 a {EMPTY}"));
    let original_accent = activity(&baseline).accent;
    activity::change(
        &mut host,
        toml::toml! { accent = "#44C7AC" compact = "headline" },
    );
    let changed = step(&host, "absent a");
    assert_ne!(original_accent, activity(&changed).accent);
    step(&host, "tick 60");
    let items: String = (1..=140)
        .map(|n| {
            format!("<item><guid>{n}</guid><title>第{n}篇</title><link>/post/{n}</link></item>")
        })
        .collect();
    let data = format!("200 a <rss><channel><title>周报</title>{items}</channel></rss>");
    let list = screen(&host, &data);
    let batch = step(&host, "tick 1");
    assert!(has(&expanded(&alerts(&batch)[0].views), "140 篇更新"));
    assert_eq!(button(&list, "下一组").page, Some(7));
    assert_eq!(button(&list, "未读，周报，第21篇").page, Some(6));
    click(&host, &list, "下一组");
    let group = step(&host, "absent a");
    let last = activity(&group);
    let view = expanded(&last.views);
    assert_eq!(button(&view, "未读，周报，第32篇").page, Some(3));
    assert_eq!(button(&view, "未读，周报，第35篇").page, Some(4));
    let pager = last.views.expanded.bottom.as_ref().unwrap();
    let ViewKind::Pager {
        generation, pages, ..
    } = &pager.kind
    else {
        panic!("缺少文章分页")
    };
    assert!(host.route(StageEvent::PageChanged(PageChange {
        id: activity_id(),
        node: NodeId::Stable(Identity::Key(pager.common.key.clone().unwrap())),
        path: ViewPath {
            slot: Slot::Bottom,
            children: [].into(),
            generation: *generation
        },
        index: 3,
        key: pages[3].common.key.clone(),
    })));
    click(&host, &view, "未读，周报，第32篇");
    let detail = screen(&host, "absent a");
    click(&host, &detail, "标为未读");
    let detail = screen(&host, "absent a");
    button(&detail, "标为已读");
    click(&host, &detail, "返回文章列表");
    let back = step(&host, "absent a");
    let current = activity(&back);
    assert!(matches!(
        current.views.expanded.bottom.as_ref().unwrap().kind,
        ViewKind::Pager {
            initial_page: 3,
            ..
        }
    ));
    select(&host, &expanded(&current.views), "来源");
    let feeds = screen(&host, "absent a");
    click(&host, &feeds, "查看 周报");
    let feed = screen(&host, "absent a");
    // 这次响应只剩一篇；全部已读也应覆盖暂时滚出订阅源的旧文章。
    click(&host, &feed, "刷新当前订阅");
    let feed = screen(&host, &format!("200 a {OLD}"));
    click(&host, &feed, "本源全部已读");
    let feed = screen(&host, "absent a");
    click(&host, &feed, "返回来源");
    let feeds = screen(&host, "absent a");
    select(&host, &feeds, "未读");
    let empty = screen(&host, "absent a");
    assert!(has(&empty, "没有未读文章"));
    click(&host, &empty, "刷新全部订阅");
    let title = "这是很长的标题".repeat(30);
    let long = step(
        &host,
        &format!(
            "200 a <feed><title>{title}</title><entry><title>{title}</title><link href='/long'/></entry></feed>"
        ),
    );
    let v = &activity(&long).views;
    let narrow = layout::expanded(v, v.expanded.size, 320., &Monospace);
    assert!(button(&narrow, "全部已读").rect.width >= 24.);
    assert!(button(&narrow, "管理订阅").rect.width >= 24.);
    // 预留两字标签和默认左右各 6 DIP 的内边距，避免三项都只显示省略号。
    assert_eq!(
        narrow
            .buttons()
            .filter(|p| matches!(p.paint, Paint::Choice(_)) && p.rect.width >= 38.)
            .count(),
        3
    );
    let outside = button(&narrow, &format!("打开原文，{title}"));
    assert!(outside.rect.width >= 50. && outside.rect.height >= 28.);
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
    let mut host = f.start();
    assert!(!activity(&step(&host, &data)).active);
    assert!(alerts(&step(&host, "tick 1")).is_empty());
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
}

#[test]
fn filtered_priority_quiet_hours_and_disabled_feeds_keep_independent_schedules() {
    let Some(f) = fixture(
        r#"
        quiet = true
        alert_content = "private"
        feeds = [
            { id="a", url="https://example.org/a", interval=30, mode="priority", include=["[AI]"], exclude=["广告"], in_summary=true },
            { id="b", url="https://example.org/b", interval=30, mode="mute" },
            { id="c", url="https://example.org/c", enabled=false }
        ]"#,
    ) else {
        return;
    };
    let mut host = f.start();
    step(&host, "absent c");
    for key in ["a", "b"] {
        step(&host, &format!("200 {key} {EMPTY}"));
    }
    step(&host, "tick 30");
    step(
        &host,
        r#"200 a <feed xmlns="http://www.w3.org/2005/Atom"><title>技术</title>
        <entry><id>1</id><title>播报</title><summary>研究 [ai]</summary></entry>
        <entry><id>2</id><title>[AI] 广告</title></entry>
        <entry><id>3</id><title>AI</title></entry></feed>"#,
    );
    let muted = step(&host, &format!("200 b {NEWS}"));
    assert!(has(&compact(&activity(&muted).views, None), "6"));
    let batch = step(&host, "tick 1");
    let [alert] = alerts(&batch)[..] else {
        panic!("应仅有一条特别关注")
    };
    assert_eq!(&*alert.channel, "priority");
    let view = expanded(&alert.views);
    assert!(has(&view, "1 篇更新") && !has(&view, "技术") && !has(&view, "播报"));
    step(&host, "tick 29");
    // 每轮都换新 ID 并命中关键词，确保静默和总开关分别生效，而非被文章去重挡住。
    let update = |id: u8| {
        format!(
            "200 a <feed><title>技术</title><entry><id>{id}</id><title>[AI] 消息{id}</title></entry></feed>"
        )
    };
    let night = screen(&host, &update(4));
    button(&night, "未读，技术，[AI] 消息4");
    assert!(alerts(&step(&host, "tick 1")).is_empty());
    // 从 23:00:01 推进到次日 08:00，静默结束时不补发，下一条应正常提醒。
    assert!(alerts(&step(&host, "tick 32399")).is_empty());
    step(&host, &update(5));
    assert_eq!(alerts(&step(&host, "tick 1")).len(), 1);
    activity::change(&mut host, toml::toml! { notify = false });
    step(&host, "tick 29");
    let disabled = screen(&host, &update(6));
    button(&disabled, "未读，技术，[AI] 消息6");
    assert!(alerts(&step(&host, "tick 1")).is_empty());
    activity::change(&mut host, toml::toml! { feeds = [] });
    step(&host, "idle");
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
}

#[test]
fn bad_responses_keep_content_and_back_off_until_retry() {
    let Some(f) = fixture(ONE) else { return };
    let mut host = f.start();
    step(&host, "302 a /real");
    step(&host, &format!("200 real {OLD}"));
    step(&host, "tick 60");
    step(&host, "clean a");
    step(&host, "302 a /real");
    step(&host, "cached real");
    let bad = screen(&host, "200 real <rss>");
    assert!(has(&bad, "旧闻") && has(&bad, "失败"));
    step(&host, "tick 60");
    let limited = screen(&host, "429 a 180");
    click(&host, &limited, "刷新全部订阅");
    step(&host, "tick 179");
    step(&host, "absent a");
    step(&host, "tick 1");
    let timeout = screen(&host, "timeout a");
    assert!(has(&timeout, "旧闻"));
    step(&host, "fail-start a");
    click(&host, &timeout, "刷新全部订阅");
    let failed = screen(&host, "absent a");
    click(&host, &failed, "刷新全部订阅");
    let good = screen(&host, &format!("200 a {NEWS}"));
    assert!(has(&good, "雪后漫步") && !has(&good, "失败"));
    assert_eq!(alerts(&step(&host, "tick 1")).len(), 1);
    step(&host, "tick 60");
    step(&host, "429 a 86401");
    step(&host, "tick 86400");
    step(&host, "absent a");
    step(&host, "tick 1");
    step(&host, "302 a /redirect");
    let cycle = screen(&host, "302 redirect /a");
    assert!(has(&cycle, "失败"));
    step(&host, "absent a");
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
}

#[test]
fn updates_merge_across_source_groups_without_dropping_feeds() {
    let feeds = (1..=35)
        .map(|i| format!("{{id='{i}', name='来源{i}', url='https://example.org/{i}'}}"))
        .collect::<Vec<_>>()
        .join(",");
    let Some(f) = fixture(&format!("feeds = [{feeds}]")) else {
        return;
    };
    let mut host = f.start();
    let round = |body: &str| {
        step(&host, "pending 35");
        for i in 1..=35 {
            step(&host, &format!("200 {i} {body}"));
        }
    };
    round(EMPTY);
    assert!(alerts(&step(&host, "tick 60")).is_empty());
    // 不同来源可以使用相同 GUID，不能互相覆盖未读和提醒。
    round(NEWS);
    let batch = step(&host, "tick 1");
    let [alert] = alerts(&batch)[..] else {
        panic!("跨源更新应合并")
    };
    let banner = expanded(&alert.views);
    assert!(has(&banner, "105 篇更新") && has(&banner, "RSS 订阅"));
    let list = step(&host, "tick 59");
    assert!(has(&compact(&activity(&list).views, None), "99+"));
    select(&host, &expanded(&activity(&list).views), "来源");
    let grid = screen(&host, "pending 35");
    assert!(button(&grid, "下一组").page > Some(0));
    click(&host, &grid, "下一组");
    let last = screen(&host, "pending 35");
    click(&host, &last, "查看 来源35");
    let feed = screen(&host, "pending 35");
    button(&feed, "未读，来源35，雪后漫步");
    click(&host, &feed, "返回来源");
    let grid = screen(&host, "pending 35");
    button(&grid, "查看 来源35");
    click(&host, &grid, "全部已读");
    assert!(!activity(&step(&host, "pending 35")).active);
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
}

#[test]
fn malformed_settings_and_damaged_history_never_erase_read_state() {
    let Some(f) = fixture(ONE) else { return };
    let mut host = f.start();
    step(&host, &format!("200 a {OLD}"));
    step(&host, "tick 60");
    step(&host, &format!("200 a {NEWS}"));
    step(&host, "tick 1");
    let saved = fs::read(history()).unwrap();
    activity::change(
        &mut host,
        toml::toml! { feeds = [{ id = "a", url = "broken" }] },
    );
    assert!(has(&screen(&host, "idle"), "请检查订阅配置"));
    let session = host.router().open_preferences("rss").unwrap().unwrap();
    let invalid = page(&session);
    assert!(notice(rows(&invalid), "地址无效或重复"));
    assert!(collection(&invalid).0[0].on_edit.is_some());
    drop(session);
    for invalid in [
        "feeds = {}",
        "feeds = 'bad'",
        "feeds = [{id='a', url='https://example.org/a', include=[7]}]",
        "feeds = [{id='a', url='https://example.org/a', interval=-1}]",
    ] {
        activity::change(&mut host, invalid.parse().unwrap());
        assert!(has(&screen(&host, "idle"), "请检查订阅配置"));
        let session = host.router().open_preferences("rss").unwrap().unwrap();
        assert!(notice(rows(&page(&session)), "订阅列表格式错误"));
        assert_eq!(fs::read(history()).unwrap(), saved);
    }
    activity::change(&mut host, ONE.parse().unwrap());
    let restored = screen(&host, &format!("200 a {NEWS}"));
    button(&restored, "未读，林间周报，雪后漫步");
    assert!(alerts(&step(&host, "tick 1")).is_empty());
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
    fs::write(history(), "v1\ntruncated").unwrap();
    let mut host = f.start();
    step(&host, &format!("200 a {OLD}"));
    let session = host.router().open_preferences("rss").unwrap().unwrap();
    assert!(notice(rows(&page(&session)), "无法读取本机记录"));
    drop(session);
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
    assert_eq!(fs::read_to_string(history()).unwrap(), "v1\ntruncated");
}

#[test]
fn host_http_reuses_etag_and_alerts_after_a_local_update() {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    let Some(f) = install(&format!(
        "feeds = [{{ id='a', url='http://{address}/feed' }}]"
    )) else {
        return;
    };
    fs::copy(
        "../../plugins/rss/init.lua",
        f.dir.join("plugins/rss/init.lua"),
    )
    .unwrap();
    // 收到全部回执才回收服务端；宿主收不到响应时由 next 的五秒超时终止隔离测试。
    let peer = std::thread::spawn(move || {
        for (n, body) in [OLD, NEWS].iter().enumerate() {
            let (mut stream, _) = server.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let req = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(req.starts_with("GET /feed ") && req.contains("application/rss+xml"));
            assert_eq!(
                req.to_lowercase().contains("if-none-match: \"old\""),
                n == 1
            );
            write!(stream, "HTTP/1.1 200 OK\r\nETag: \"old\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let mut host = f.start();
    let wait = |text: &str| loop {
        let HostCommand::Upsert(s) = support::next(&host) else {
            panic!("缺少订阅快照")
        };
        let view = expanded(&s.views);
        assert!(!has(&view, "失败"), "{:?}", labels(&view));
        if has(&view, text) {
            break view;
        }
    };
    let first = wait("旧闻");
    click(&host, &first, "刷新全部订阅");
    let second = wait("雪后漫步");
    button(&second, "打开原文，雪后漫步");
    let HostCommand::Alert(alert) = support::next(&host) else {
        panic!("未收到真实计时器提醒")
    };
    assert!(has(&expanded(&alert.views), "2 篇更新"));
    peer.join().unwrap();
    assert_eq!(host.unload("rss"), UnloadResult::Exited);
}
