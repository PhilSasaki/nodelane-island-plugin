//! 设备电量插件从 Header 发现到宿主放置快照的联测。
#[path = "common/cdylib.rs"]
mod cdylib;
#[allow(dead_code, reason = "复用设备偏好页的集合与提示断言")]
#[path = "common/forms.rs"]
mod forms;
#[path = "common/prefs.rs"]
mod prefs;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code)]
#[path = "runtime/support.rs"]
mod support;

use island_core::{
    DockPosition, Stage,
    activity::{
        ActivityId, ActivitySnapshot, AlertId, AlertSnapshot, BANNER_DURATION, ChannelPolicy,
        DEFAULT_ALERT_TTL, HostCommand, InterruptionLevel, PEEK_DURATION, PROMINENT_MAX_DURATION,
        Residency,
    },
    arbiter::{Arbiter, ChannelOverride, Owner},
    geometry::Viewport,
    layout::{
        self, CompactKind, Identity, Layout, Monospace, NodeId, Paint, Primitive, Slot,
        TextMeasurer,
    },
    prefs::{PrefsNode, PrefsPage, SelectValue, SettingType, SettingValue},
    scene::Anchor,
    stage::Input,
    theme::palette::{Role, SurfaceId, Usage},
    view::{Align, CanvasBrush, CanvasOp, Color, Rect, Size, SymbolId, TextStyle, ViewKind},
};
use island_script::{PluginEvent, PluginHost, SettingsUpdate, UnloadResult, discover};
use std::{
    collections::HashMap,
    fs,
    sync::Arc,
    time::{Duration, Instant},
};
use support::{Fixture, Gate};
use windows::{Win32::System::LibraryLoader::GetModuleHandleW, core::HSTRING};

fn installation() -> Fixture {
    let files = Fixture::new();
    // 每个宿主独占含中文的测试目录，禁止访问真实 LOCALAPPDATA 或修改进程环境。
    let root = files.dir.join("本地数据");
    fs::create_dir(&root).unwrap();
    let source = fs::read_to_string("../../plugins/devices/init.lua").unwrap();
    let lookup = "local base = case_root()";
    assert_eq!(source.matches(lookup).count(), 1);
    let local = format!("local base = wide([=[{}]=])", root.display());
    fs::write(
        files.dir.join("plugins/devices.lua"),
        source.replace(lookup, &local),
    )
    .unwrap();
    files
}

fn configure(files: &Fixture, settings: &str) {
    fs::write(
        files.dir.join("config.toml"),
        format!("[plugins.devices.settings]\n{settings}\n"),
    )
    .unwrap();
}

#[test]
fn distributed_plugin_declares_device_channels_and_starts_silently() {
    let files = installation();
    let plugins = discover(&files.dir).unwrap().plugins;
    let [spec] = &plugins[..] else {
        panic!("expected just the devices Plugin")
    };
    assert_eq!(spec.id, "devices");
    assert_eq!(spec.policy.channels.len(), 4);
    assert_eq!(
        spec.policy.channels["battery"],
        ChannelPolicy::Activity {
            resident: Residency::Always,
        }
    );
    for (name, level) in [
        ("connected", InterruptionLevel::Banner),
        ("disconnected", InterruptionLevel::Peek),
        ("battery_low", InterruptionLevel::Banner),
    ] {
        assert_eq!(
            spec.policy.channels[name],
            ChannelPolicy::Alert {
                level,
                enabled: true
            }
        );
    }
    let modules = ["devices"];
    files.install_modules(&cdylib::build(&modules, false), &modules);
    let dll = files
        .dir
        .join("plugins/island/devices.dll")
        .canonicalize()
        .unwrap();
    let dll = HSTRING::from(dll.as_path());
    let mut host = files.start();

    // A hidden Presentation leaves no entry in the router. The pump drops the last strong
    // reference after dispatch, so a slow native enumeration cannot masquerade as silence.
    let id: Arc<str> = "startup-probe".into();
    let pending = Arc::downgrade(&id);
    assert!(host.send("devices", PluginEvent::Presentation(id, None)));
    let deadline = Instant::now() + Duration::from_secs(15);
    while pending.strong_count() != 0 {
        if let Some(command) = host.recv_timeout(Duration::from_millis(10)) {
            assert!(battery_command(&command), "unexpected {command:?}");
        }
        assert!(
            Instant::now() < deadline,
            "devices never returned to its message pump"
        );
    }
    while let Some(command) = host.recv_timeout(Duration::from_millis(10)) {
        assert!(battery_command(&command), "unexpected {command:?}");
    }
    assert!(host.generation("devices").unwrap().is_active());
    // SAFETY: Query the exact installed module without taking a second loader reference.
    unsafe { GetModuleHandleW(&dll) }.unwrap();
    update_settings(&mut host, "#FFD60A", false);
    // Recounting an existing battery panel with the new accent is allowed; alerts are not.
    let idle = Instant::now() + Duration::from_millis(300);
    while Instant::now() < idle {
        if let Some(command) = host.recv_timeout(Duration::from_millis(10)) {
            assert!(battery_command(&command), "unexpected {command:?}");
        }
    }
    assert_eq!(host.unload("devices"), UnloadResult::Exited);
}

fn update_settings(host: &mut PluginHost, accent: &str, show_disconnected: bool) {
    let mut settings = host.plugins()[0].settings.clone();
    settings.insert("accent".into(), accent.into());
    settings.insert("show_disconnected".into(), show_disconnected.into());
    // SAFETY: Only the copied workspace Plugin and the modules installed by this test are reachable.
    let result = unsafe { host.update_settings("devices", settings, None) }.unwrap();
    assert_eq!(
        result,
        SettingsUpdate::Applied,
        "Settings must apply in the running VM"
    );
}

// Only require("island.devices") is substituted. Keep the real inbox, timer handles,
// publication registry and layout. The call trace survives retirement of the host outbox.
const MODULE: &str = r#"
local ffi = require "ffi"
ffi.cdef [[ int SetEvent(void*); unsigned long WaitForSingleObject(void*, unsigned long); ]]
local function signal() assert(ffi.C.SetEvent(ffi.cast("void*", ready)) ~= 0) end
local after = island.after
island.on("fixture.settled", function() after(251, signal) end)
island.on("fixture.hold", function()
  signal()
  assert(ffi.C.WaitForSingleObject(ffi.cast("void*", resume), 5000) == 0)
end)

local trace = island.native("calls.txt")
local function record(line)
  -- UCRT's N flag keeps a concurrent DLL build from inheriting the trace handle.
  local file = assert(io.open(trace, "abN"))
  assert(file:write(line, "\n"))
  assert(file:close())
end
local on, alert = island.on, island.alert
island.on = function(event, fn)
  if event == "island.devices" then record("on " .. event) end
  return on(event, fn)
end
island.alert = function(spec)
  assert(spec.duration == nil and spec.ttl == nil, "expected host Alert timing")
  return alert(spec)
end
local function row(id, online, kind)
  kind = kind or id
  return { id="endpoint/" .. id, kind=kind, name=kind .. " wireless peripheral with a long display name",
           bluetooth=true, connected=online }
end
local data = { rows={row("known", true, "phone"), row("headphones", false)}, events={} }
if list_error then data.rows = nil end
island.on("fixture.data", function(code)
  assert(loadstring("local s, row = ...\n" .. code, "@fixture.data"))(data, row)
end)

island.after = function(ms, fn)
  record("after " .. ms)
  local pending = true
  local timer = after(ms, function() pending = false; record("fire"); fn() end)
  local cancel = timer.cancel
  function timer:cancel()
    if pending then pending = false; record("cancel timer") end
    cancel(self)
  end
  return timer
end
local every, warn = island.every, island.log.warn
island.every = function(ms, fn)
  record("every " .. ms)
  data.tick = fn
  return every(ms, fn)
end
island.log.warn = function(...) record(table.concat({...}, " ")); warn(...) end
return {
  list = function(refresh, priority, monitor_case)
    if priority then assert(refresh); record("priority") end
    record(refresh and "list" or "cached")
    if refresh then
      assert(type(monitor_case) == "boolean")
      data.monitor_case = monitor_case
      if data.track_monitor then record("monitor " .. tostring(monitor_case)) end
    end
    if not data.rows then return nil, "fixture list failure" end
    return data.rows
  end,
  poll_cases = function()
    local cases = data.cases
    data.cases = nil
    return cases or {}
  end,
  watch = function(event)
    record("watch " .. (event or "island.devices"))
    if watch_error then return nil, "fixture watch failure" end
    return { cancel = function() record("cancel watch") end }
  end,
  poll = function()
    record("poll")
    local events = data.events
    data.events = {}
    for _, e in ipairs(events) do e.action = e.connected and "connected" or "disconnected" end
    return events
  end,
}
"#;

struct Devices {
    host: PluginHost,
    files: Fixture,
    ready: Gate,
    resume: Gate,
}

enum Startup {
    Ready,
    WatchError,
    ListError,
}

impl Devices {
    fn new(startup: Startup) -> Self {
        Self::from_installation(installation(), startup)
    }

    fn configured(settings: &str) -> Self {
        let files = installation();
        configure(&files, settings);
        Self::from_installation(files, Startup::Ready)
    }

    fn from_installation(files: Fixture, startup: Startup) -> Self {
        let (ready, resume) = (Gate::new(), Gate::new());
        let module = files.dir.join("plugins/island");
        fs::create_dir(&module).unwrap();
        fs::write(
            module.join("devices.lua"),
            format!(
                "local ready, resume, watch_error, list_error = {}, {}, {}, {}\n{MODULE}",
                ready.raw(),
                resume.raw(),
                matches!(startup, Startup::WatchError),
                matches!(startup, Startup::ListError),
            ),
        )
        .unwrap();
        Self {
            host: files.start(),
            files,
            ready,
            resume,
        }
    }

    fn post(&self, name: &str, payload: Option<&str>) {
        assert!(self.host.send(
            "devices",
            PluginEvent::Custom {
                name: name.into(),
                payload: payload.map(|s| s.as_bytes().to_vec()),
            }
        ));
    }

    fn data(&self, lua: &str) {
        self.post("fixture.data", Some(lua));
    }

    fn changed(&self, lua: &str) {
        self.data(lua);
        self.post("island.devices", None);
    }

    // Deliver the burst in one inbox batch, then hold the pump before any due timers.
    fn hold_after_events(&self, enqueue: impl FnOnce()) {
        self.post("fixture.hold", None);
        self.ready.wait();
        enqueue();
        self.post("fixture.hold", None);
        self.resume.open();
        self.ready.wait();
        assert_eq!(
            self.host.drain(),
            [],
            "published before the debounce timer fired"
        );
    }

    fn settled(&self) -> Vec<HostCommand> {
        self.post("fixture.settled", None);
        self.ready.wait();
        self.host.drain()
    }

    fn battery_received(&self) -> Vec<HostCommand> {
        self.post("island.devices.battery", None);
        self.settled()
    }

    fn trace(&self) -> String {
        fs::read_to_string(self.files.dir.join("plugins/calls.txt")).unwrap()
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        // Release a held callback on assertion failure before its borrowed HANDLEs go away.
        self.resume.open();
        self.host.unload("devices");
    }
}

const KINDS: [(&str, &str, &str); 7] = [
    ("headphones", "Headphones", "耳机"),
    ("speaker", "Volume", "音频输出"),
    ("microphone", "Mic", "音频输入"),
    ("phone", "Phone", "手机音频"),
    ("camera", "Video", "视频设备"),
    ("bluetooth", "Bluetooth", "蓝牙设备"),
    ("unrecognized", "Bluetooth", "蓝牙设备"),
];

#[derive(Clone, Copy)]
enum Change {
    Connected,
    Disconnected,
}

use Change::{Connected, Disconnected};

impl Change {
    fn id(self, device: &str) -> AlertId {
        let direction = match self {
            Connected => "on",
            Disconnected => "off",
        };
        AlertId::new("devices", &format!("device:{direction}:endpoint/{device}"))
    }
}

fn alert<'a>(commands: &'a [HostCommand], device: &str, change: Change) -> &'a AlertSnapshot {
    find_alert(commands, change.id(device), change)
}

fn find_alert(commands: &[HostCommand], id: AlertId, change: Change) -> &AlertSnapshot {
    let snapshot = commands
        .iter()
        .find_map(|cmd| match cmd {
            HostCommand::Alert(a) if a.id == id => Some(a.as_ref()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {id:?} in {commands:?}"));
    let channel = match change {
        Connected => "connected",
        Disconnected => "disconnected",
    };
    assert_eq!(snapshot.channel.as_ref(), channel);
    assert_eq!(snapshot.duration, None);
    assert_eq!(snapshot.ttl, DEFAULT_ALERT_TTL);
    snapshot
}

fn battery_command(command: &HostCommand) -> bool {
    matches!(
        command,
        HostCommand::Upsert(snapshot) if snapshot.id == ActivityId::new("devices", "battery")
    )
}

fn next_battery(host: &PluginHost) -> Box<ActivitySnapshot> {
    let HostCommand::Upsert(snapshot) = support::next(host) else {
        panic!("缺少设备电量卡片")
    };
    assert_eq!(snapshot.id, ActivityId::new("devices", "battery"));
    snapshot
}

fn alerts_only(commands: Vec<HostCommand>) -> Vec<HostCommand> {
    commands
        .into_iter()
        .filter(|command| matches!(command, HostCommand::Alert(_) | HostCommand::Dismiss(_)))
        .collect()
}

fn placed(layout: &Layout, slot: Slot) -> impl Iterator<Item = &Primitive> {
    layout
        .primitives
        .iter()
        .filter(move |p| p.path.slot == slot)
}

fn check_motion(host: &PluginHost, s: &ActivitySnapshot) {
    let full = layout::expanded(&s.views, s.views.expanded.size, 1280., &Monospace);
    assert!(!layout::minimal(&s.views, Some(&full), &Monospace).has_elements());
    let screen = Rect::new(0., 0., 1280., 720.);
    for dock in [DockPosition::TopCenter, DockPosition::LeftCenter] {
        let mut stage = Stage::new(
            Viewport {
                monitor: screen,
                work: screen,
            },
            false,
            Monospace,
        );
        stage.handle(Input::DockPosition(dock), Duration::ZERO);
        stage.handle(
            Input::Configure("devices".into(), host.plugins()[0].policy.clone()),
            Duration::ZERO,
        );
        stage.handle(
            Input::Command(HostCommand::Upsert(Box::new(s.clone()))),
            Duration::ZERO,
        );
        for frame in 1..=20 {
            stage.advance(0.05, Duration::from_millis(frame * 50));
        }
        // 在过渡中采样，只有沿用原图元并真正移动才算迁移，单纯隐藏胶囊不算。
        let mut start = HashMap::new();
        stage.draw_commands(|c| {
            if c.opacity > 0. {
                start.insert(c.node.clone(), c.rect.midpoint());
            }
        });
        assert!(!start.is_empty());
        stage.handle(
            Input::OpenActivity(s.id.clone(), false),
            Duration::from_secs(1),
        );
        stage.advance(0.05, Duration::from_millis(1050));
        stage.draw_commands(|c| {
            if c.migrating && c.opacity > 0. && start.get(c.node) != Some(&c.rect.midpoint()) {
                start.remove(c.node);
            }
        });
        assert!(start.is_empty(), "{dock:?} 未随展开移动：{start:?}");
    }
}

fn adaptive(seed: Color) -> Color {
    Color {
        role: Role::Adaptive,
        ..seed
    }
}

fn check_text(layout: &Layout, slot: Slot, expected: &str, style: TextStyle, color: Color) -> Rect {
    let (text, rect) = placed(layout, slot)
        .find_map(|p| match &p.paint {
            Paint::Text(run) if run.text.content.as_ref() == expected => Some((&run.text, p.rect)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {expected:?} in {slot:?}: {layout:?}"));
    assert_eq!(
        (text.style, text.style.color(text.color)),
        (style, color),
        "{expected}"
    );
    rect
}

fn symbol(layout: &Layout, slot: Slot, name: &str) -> Option<Color> {
    placed(layout, slot)
        .find_map(|p| match &p.paint {
            Paint::Symbol(s) if Some(s.id) == SymbolId::parse(name) => Some(s.color),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing symbol {name} in {slot:?}: {layout:?}"))
}

fn layouts(a: &AlertSnapshot) -> (Layout, Layout) {
    let v = &a.views;
    let compact = layout::compact(v, 320., CompactKind::Single, None, &Monospace);
    let expanded = layout::expanded(v, v.expanded.size, 1920., &Monospace);
    assert_eq!(expanded.size, Size::new(380., 84.));
    for l in [&compact, &expanded] {
        for p in &l.primitives {
            let r = p.rect;
            assert!(
                r.x >= 0.
                    && r.y >= 0.
                    && r.width > 0.
                    && r.height > 0.
                    && r.right() <= l.size.width + 0.001
                    && r.bottom() <= l.size.height + 0.001,
                "{p:?}"
            );
        }
    }
    let span = |slot| {
        let mut rects = placed(&compact, slot).map(|p| p.rect);
        let first = rects
            .next()
            .expect("both Compact Slots have visible content");
        let (left, right) = rects.fold((first.x, first.right()), |(l, r), p| {
            (l.min(p.x), r.max(p.right()))
        });
        assert!(
            right - left <= 132.001,
            "{slot:?} spans {left}..{right} DIP"
        );
        (left, right)
    };
    assert!(span(Slot::CompactTrailing).0 - span(Slot::CompactLeading).1 >= 19.999);
    (compact, expanded)
}

fn check_alert_identity(alert: &AlertSnapshot, title: &str, icon: &str) {
    let (compact, expanded) = layouts(alert);
    symbol(&compact, Slot::CompactLeading, icon);
    symbol(&expanded, Slot::Leading, icon);
    check_text(
        &compact,
        Slot::CompactLeading,
        title,
        TextStyle::Label,
        Color::TEXT_PRIMARY,
    );
    check_text(
        &expanded,
        Slot::Center,
        title,
        TextStyle::Title,
        Color::TEXT_PRIMARY,
    );
}

fn check_battery(compact: &Layout, expanded: &Layout, percent: u8, color: Color) {
    let label = format!("{percent}%");
    check_text(
        compact,
        Slot::CompactTrailing,
        &label,
        TextStyle::Metric,
        color,
    );
    check_text(
        expanded,
        Slot::Trailing,
        &label,
        TextStyle::Metric,
        Color::semantic(Role::Primary),
    );
    let rings: Vec<_> = placed(expanded, Slot::Trailing)
        .filter_map(|p| match p.paint {
            Paint::Ring(r) => Some((r.value, r.color, p.rect.width, p.rect.height)),
            _ => None,
        })
        .collect();
    assert_eq!(rings, [(f32::from(percent) / 100., Some(color), 22., 22.)]);
}

fn check_icon(compact: &Layout, expanded: &Layout, name: &str, color: Color, background: Color) {
    assert_eq!(symbol(compact, Slot::CompactLeading, name), Some(color));
    assert_eq!(symbol(expanded, Slot::Leading, name), Some(color));
    let badge = placed(expanded, Slot::Leading).next().unwrap();
    assert_eq!(badge.rect, Rect::new(18., 16., 52., 52.));
    assert_eq!(badge.radius, 14.);
    assert!(matches!(&badge.paint, Paint::Symbol(s) if s.badge == Some(background)));
    assert_eq!(expanded.buttons().count(), 0);
}

#[test]
fn both_presentations_place_the_device_kind_name_status_and_settled_battery() {
    let devices = Devices::new(Startup::Ready);
    preview::check(&devices.host, "devices", "connected", "已连接");
    preview::check(&devices.host, "devices", "disconnected", "已断开连接");
    preview::check(&devices.host, "devices", "battery", "设备电量");
    preview::check(&devices.host, "devices", "battery_low", "电量告急");
    let rows = |online| {
        KINDS
            .map(|(id, _, _)| format!("row('{id}', {online})"))
            .join(",")
    };
    for online in [true, false] {
        let change = if online { Connected } else { Disconnected };
        devices.hold_after_events(|| {
            devices.changed(&format!("s.events = {{{}}}", rows(online)));
            // The event carries no battery. Only the later snapshot has it. A disconnected
            // device may remain in list() with connected=false, or disappear altogether.
            devices.data(&format!("s.rows = {{{}}}", rows(online)));
            devices.data(if online {
                "s.rows[1].battery = 21; s.rows[2].battery = 20"
            } else {
                "table.remove(s.rows, 1)"
            });
        });
        devices.resume.open();
        let commands = alerts_only(devices.settled());
        let commands_per_device = if online { 1 } else { 2 };
        assert_eq!(
            commands.len(),
            commands_per_device * KINDS.len(),
            "{commands:?}"
        );
        for (id, icon, label) in KINDS {
            if !online {
                assert!(commands.contains(&HostCommand::Dismiss(Connected.id(id))));
            }
            let a = alert(&commands, id, change);
            let (compact, expanded) = layouts(a);
            let name = format!("{id} wireless peripheral with a long display name");
            let (color, background) = if online {
                (
                    adaptive(Color::ACCENT_DEFAULT),
                    adaptive(Color::ACCENT_DEFAULT).with_alpha(0.20),
                )
            } else {
                (Color::semantic(Role::Secondary), Color::SURFACE_SUBTLE)
            };
            check_icon(&compact, &expanded, icon, color, background);
            check_text(
                &compact,
                Slot::CompactLeading,
                &name,
                TextStyle::Label,
                Color::TEXT_PRIMARY,
            );
            let title = check_text(
                &expanded,
                Slot::Center,
                &name,
                TextStyle::Title,
                Color::TEXT_PRIMARY,
            );
            let subtitle = if online {
                format!("已连接 · {label}")
            } else {
                format!("{label}已断开连接")
            };
            let subtitle = check_text(
                &expanded,
                Slot::Center,
                &subtitle,
                TextStyle::Subtitle,
                Color::TEXT_SECONDARY,
            );
            assert_eq!(title.x, subtitle.x, "unaligned Center text for {id}");
            let battery = match (online, id) {
                (true, "headphones") => Some((21, adaptive(Color::SEMANTIC_WARNING))),
                (true, "speaker") => Some((20, adaptive(Color::SEMANTIC_WARNING))),
                _ => None,
            };
            if let Some((percent, color)) = battery {
                check_battery(&compact, &expanded, percent, color);
            } else {
                assert!(
                    !placed(&expanded, Slot::Trailing).any(|p| matches!(p.paint, Paint::Ring(_)))
                );
                check_text(
                    &compact,
                    Slot::CompactTrailing,
                    if online { "已连接" } else { "已断开" },
                    TextStyle::Label,
                    if online {
                        Color::semantic(Role::Positive)
                    } else {
                        Color::semantic(Role::Tertiary)
                    },
                );
                if online {
                    assert_eq!(
                        symbol(&expanded, Slot::Trailing, "Check"),
                        Some(Color::semantic(Role::Positive))
                    );
                }
            }
        }
    }
}

#[test]
fn arbiter_replaces_a_hovered_banner_with_a_peek_and_honors_the_reconnection_level() {
    let devices = Devices::new(Startup::Ready);
    let mut arbiter = Arbiter::default();
    let mut policy = devices.host.plugins()[0].policy.clone();
    arbiter.configure("devices".into(), policy.clone(), Duration::ZERO);

    let change = |arbiter: &mut Arbiter, online: bool, now| {
        devices.changed(&format!(
            "s.rows = {{row('phone', {online})}}; s.events = s.rows"
        ));
        for command in devices.settled() {
            arbiter.command(command, now);
        }
    };
    let banner = Owner::Alert(Connected.id("phone"));
    change(&mut arbiter, true, Duration::ZERO);
    assert_eq!(arbiter.decision().expanded(Anchor::Dock), Some(&banner));
    assert_eq!(arbiter.next_deadline(), Some(BANNER_DURATION));
    arbiter.banner_hover(true, Duration::from_secs(1));
    let now = BANNER_DURATION + Duration::from_secs(1);
    arbiter.expire(now);
    assert_eq!(arbiter.decision().expanded(Anchor::Dock), Some(&banner));

    change(&mut arbiter, false, now);
    assert!(arbiter.alert(&Connected.id("phone")).is_none());
    assert_eq!(arbiter.decision().expanded(Anchor::Dock), None);
    assert_eq!(
        arbiter.decision().dock,
        [Owner::Alert(Disconnected.id("phone"))]
    );
    assert_eq!(arbiter.next_deadline(), Some(now + PEEK_DURATION));
    assert_eq!(arbiter.drain_notices().next(), None);

    policy.overrides.insert(
        "connected".into(),
        ChannelOverride {
            level: Some(InterruptionLevel::Prominent),
            ..Default::default()
        },
    );
    arbiter.configure("devices".into(), policy, now);
    change(&mut arbiter, true, now);
    assert!(arbiter.alert(&Disconnected.id("phone")).is_none());
    assert_eq!(arbiter.decision().expanded(Anchor::Dock), Some(&banner));
    assert_eq!(arbiter.next_deadline(), Some(now + PROMINENT_MAX_DURATION));
    assert_eq!(arbiter.drain_notices().next(), None);
}

#[test]
fn x5_removal_from_case_retries_once_without_periodic_refresh_or_reload() {
    let devices = Devices::configured("auto_refresh=false\nnotify_connect=false");
    devices.settled();
    devices.changed(r#"
        s.rows={{id="x5",name="EDIFIER X5 Pro",kind="headphones",bluetooth=true,connected=true,battery=80}}
        s.events={s.rows[1]}
    "#);
    devices.settled();
    let attempts = || devices.trace().matches("priority\nlist\n").count();
    assert_eq!(attempts(), 1);
    devices.battery_received();
    assert!(devices.trace().contains("after 2500\n"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while attempts() < 2 {
        assert!(Instant::now() < deadline, "出仓后没有自动补采");
        devices.settled();
    }
    devices.battery_received();
    assert_eq!(devices.trace().matches("after 2500\n").count(), 1);
    assert_eq!(attempts(), 2);
    assert!(!devices.trace().contains("every "));
    // 音频容器仍在线，蓝牙端点稍后才可查询。补采不发第二次连接提醒。
    devices.post("island.devices.classic_ready", None);
    assert!(devices.settled().is_empty());
    assert_eq!(attempts(), 3);
    devices.data("s.rows[1].battery=75; s.rows[1].parts={left={battery=75},right={battery=86}}");
    devices.post("island.devices.battery", None);
    let snapshot = next_battery(&devices.host);
    let v = &snapshot.views;
    check_part_readings(
        &layout::expanded(v, v.expanded.size, 1920., &Monospace),
        "x5",
        Some(75),
        [Some(75), Some(86), None],
        [false; 3],
    );
}

#[test]
fn x5_recovery_is_cancelled_by_a_reading_disconnect_and_unload() {
    let mut devices = Devices::configured("auto_refresh=false");
    devices.settled();
    let missing = r#"s.rows={{id="x5",name="EDIFIER X5 Pro",kind="headphones",bluetooth=true,connected=true,battery=80}}"#;
    for next in ["s.rows[1].parts={left={battery=75}}", "s.rows={}"] {
        devices.data(missing);
        devices.battery_received();
        devices.data(next);
        devices.battery_received();
    }
    devices.data(missing);
    devices.battery_received();
    assert_eq!(devices.host.unload("devices"), UnloadResult::Exited);
    let trace = devices.trace();
    assert_eq!(trace.matches("after 2500\n").count(), 3);
    assert_eq!(trace.matches("cancel timer\n").count(), 3);
    assert!(!trace.contains("priority"));
}

#[test]
fn bursts_rearm_only_the_same_device_and_idle_does_no_work() {
    let devices = Devices::new(Startup::Ready);
    assert_eq!(devices.settled(), []);
    assert_eq!(
        devices.trace(),
        "list\non island.devices\nwatch island.devices\nevery 30000\n"
    );
    devices.hold_after_events(|| {
        // Both phones share their kind and display name. Only their endpoint ids differ.
        devices
            .changed("s.rows = {}; s.events = {row('known', false, 'phone'), row('phone', true)}");
        devices.changed("s.events = {row('known', true, 'phone'), row('ghost', true)}");
        devices.data("s.rows = {row('known', true, 'phone'), row('phone', true)}");
    });
    devices.resume.open();
    let commands = devices.settled();
    assert_eq!(commands.len(), 1, "{commands:?}");
    alert(&commands, "phone", Connected);
    let trace = devices.trace();
    let count = |call| trace.lines().filter(|line| *line == call).count();
    assert_eq!(count("poll"), 2);
    assert_eq!(count("after 250"), 4);
    assert_eq!(count("cancel timer"), 1);
    assert_eq!(count("fire"), 3);
    assert_eq!(count("list"), 4);
    assert_eq!(count("every 30000"), 1);
    assert_eq!(devices.settled(), []);
    assert_eq!(
        devices.trace(),
        trace,
        "idle Plugin continued accessing devices"
    );
}

#[test]
fn settings_suppress_disconnect_dismiss_the_old_alert_and_recolor_the_next_connection() {
    let mut devices = Devices::new(Startup::Ready);
    devices.changed("s.rows = {row('headphones', true)}; s.events = {row('headphones', true)}");
    let commands = devices.settled();
    assert_eq!(commands.len(), 1);
    assert_eq!(
        alert(&commands, "headphones", Connected).accent,
        Some(adaptive(Color::ACCENT_DEFAULT))
    );

    update_settings(&mut devices.host, "#FFD60A", false);
    // Even a stale connected event must settle to the retained disconnected row.
    devices.changed("s.rows = {row('headphones', false)}; s.events = {row('headphones', true)}");
    assert_eq!(
        devices.settled(),
        [HostCommand::Dismiss(Connected.id("headphones"))]
    );

    devices.hold_after_events(|| {
        devices.changed("s.events = {row('headphones', true)}");
        devices.data("s.rows = {row('headphones', true)}; s.rows[1].battery = 15");
    });
    devices.resume.open();
    let commands = alerts_only(devices.settled());
    assert_eq!(commands.len(), 1);
    let a = alert(&commands, "headphones", Connected);
    let accent = adaptive(Color::rgb(0xFFD60A));
    assert_eq!(a.accent, Some(accent));
    let (compact, expanded) = layouts(a);
    check_icon(
        &compact,
        &expanded,
        "Headphones",
        accent,
        accent.with_alpha(0.20),
    );
    check_battery(
        &compact,
        &expanded,
        15,
        adaptive(Color::SEMANTIC_DESTRUCTIVE),
    );
}

#[test]
fn battery_activity_lists_connected_devices_by_charge_and_ends_when_none_remain() {
    let devices = Devices::new(Startup::Ready);
    devices.changed(
        "s.rows = {row('speaker', true), row('headphones', true, 'headphones'), row('mouse', true, 'bluetooth')};
         s.rows[2].battery = 80; s.rows[3].battery = 64;
         s.events = {s.rows[2], s.rows[3]}",
    );
    assert!(!devices.settled().iter().any(battery_command));
    let commands = devices.battery_received();
    let snapshot = commands
        .iter()
        .find_map(|command| match command {
            HostCommand::Upsert(snapshot)
                if snapshot.id == ActivityId::new("devices", "battery") =>
            {
                Some(snapshot.as_ref())
            }
            _ => None,
        })
        .expect("battery activity snapshot");
    assert!(snapshot.views.compact_leading.is_some());
    assert!(snapshot.views.minimal.is_some());
    // 侧边只保留电量环和图标，完整百分比放在横排。
    let vertical = snapshot
        .views
        .compact_vertical
        .as_ref()
        .expect("side vertical view");
    let ViewKind::VStack(column) = &vertical.kind else {
        panic!("vertical compact must be a VStack");
    };
    assert_eq!((column.spacing, column.align), (4., Align::Center));
    assert_eq!(column.children.len(), 2);
    check_motion(&devices.host, snapshot);
    let compact = layout::compact(&snapshot.views, 320., CompactKind::Single, None, &Monospace);
    for (i, (percent, value, id)) in [
        ("64%", 0.64, "endpoint/mouse"),
        ("80%", 0.80, "endpoint/headphones"),
    ]
    .into_iter()
    .enumerate()
    {
        let ViewKind::Ring(ring) = &column.children[i].kind else {
            panic!("missing device ring {i}: {vertical:?}");
        };
        assert_eq!(
            column.children[i].common.key,
            Some(format!("ring:{id}").as_str().into())
        );
        assert!((ring.ring.value - value).abs() < 1e-6);
        let center = ring.center.as_ref().expect("device icon");
        assert_eq!(
            center.common.key.as_ref().map(|key| key.0.as_ref()),
            Some(format!("icon:{id}").as_str())
        );
        check_text(
            &compact,
            Slot::CompactLeading,
            percent,
            TextStyle::Label,
            adaptive(Color::SEMANTIC_POSITIVE),
        );
    }
    let expanded = layout::expanded(
        &snapshot.views,
        snapshot.views.expanded.size,
        1920.,
        &Monospace,
    );
    let mut texts: Vec<String> = Vec::new();
    for primitive in &expanded.primitives {
        if let Paint::Text(run) = &primitive.paint {
            texts.push(run.text.content.to_string());
        }
    }
    let joined = texts.join("|");
    assert_eq!(expanded.buttons().count(), 2);
    assert!(joined.contains("设备电量"), "{joined}");
    assert!(texts.iter().any(|t| t == "共 2 台设备"), "{joined}");
    assert!(!joined.contains("已连接"), "{joined}");
    assert!(joined.contains("64%") && joined.contains("80%"), "{joined}");
    // 表头不重复最低设备的读数，每个设备只出现一个圆环和一次百分比。
    assert_eq!(
        texts.iter().filter(|t| t.as_str() == "64%").count(),
        1,
        "{joined}"
    );
    assert_eq!(
        texts.iter().filter(|t| t.as_str() == "80%").count(),
        1,
        "{joined}"
    );
    assert_eq!(
        expanded
            .primitives
            .iter()
            .filter(|p| matches!(p.paint, Paint::Ring(_)))
            .count(),
        2
    );
    let mouse = joined.find("bluetooth wireless peripheral").expect(&joined);
    let headphones = joined
        .find("headphones wireless peripheral")
        .expect(&joined);
    assert!(
        mouse < headphones,
        "lowest charge device should come first: {joined}"
    );

    devices.changed("s.rows = {row('speaker', true)}; s.events = {row('mouse', false)}");
    let end = HostCommand::End(ActivityId::new("devices", "battery"));
    assert!(!devices.settled().contains(&end));
    assert_eq!(devices.battery_received(), [end]);
}

#[test]
fn side_vertical_keeps_every_device_icon_when_percentages_do_not_fit() {
    let mut devices = Devices::configured("display_count = 4");
    devices.changed(
        "s.rows = {row('a', true, 'headphones'), row('b', true, 'mouse'),
                   row('c', true, 'keyboard'), row('d', true, 'speaker')};
         s.rows[1].battery = 40; s.rows[2].battery = 30;
         s.rows[3].battery = 20; s.rows[4].battery = 10;
         s.events = {s.rows[4]}",
    );
    devices.settled();
    let commands = devices.battery_received();
    let snapshot = commands
        .iter()
        .find_map(|command| match command {
            HostCommand::Upsert(snapshot)
                if snapshot.id == ActivityId::new("devices", "battery") =>
            {
                Some(snapshot.as_ref())
            }
            _ => None,
        })
        .expect("battery activity snapshot");
    let vertical = snapshot
        .views
        .compact_vertical
        .as_ref()
        .expect("side vertical view");
    let ViewKind::VStack(column) = &vertical.kind else {
        panic!("vertical compact must be a VStack");
    };
    // 旧配置指定四台时，竖排保留全部四个圆环和设备图标。
    assert_eq!(column.children.len(), 4);
    assert_eq!(snapshot.views.expanded.header_height, Some(32.));
    check_motion(&devices.host, snapshot);
    for (i, (value, id)) in [
        (0.10, "endpoint/d"),
        (0.20, "endpoint/c"),
        (0.30, "endpoint/b"),
        (0.40, "endpoint/a"),
    ]
    .into_iter()
    .enumerate()
    {
        let ViewKind::Ring(ring) = &column.children[i].kind else {
            panic!("missing device ring {i}: {vertical:?}");
        };
        assert!((ring.ring.value - value).abs() < 1e-6);
        let center = ring.center.as_ref().expect("device icon");
        assert_eq!(
            center.common.key.as_ref().map(|key| key.0.as_ref()),
            Some(format!("icon:{id}").as_str())
        );
    }
    // 第五台仍能在第二页看到读数，顶栏操作不参与翻页。
    devices.data("s.rows[5] = row('e', true, 'gamepad'); s.rows[5].battery = 99");
    let commands = devices.battery_received();
    let [HostCommand::Upsert(s)] = &commands[..] else {
        panic!("缺少分页视图：{commands:?}");
    };
    check_motion(&devices.host, s);
    let expanded = layout::expanded(&s.views, s.views.expanded.size, 1920., &Monospace);
    assert!(placed(&expanded, Slot::Bottom).any(|p| p.page == Some(1)
        && matches!(&p.paint, Paint::Text(t) if t.text.content.as_ref() == "99%")));
    assert_eq!(expanded.buttons().filter(|b| b.page.is_none()).count(), 2);
    assert_eq!(devices.host.unload("devices"), UnloadResult::Exited);
}

fn check_compact_readings(s: &ActivitySnapshot, shown: usize, expected: &[&str]) {
    // Monospace 每字占满一 em。这里按内置字体的数字和符号宽度检查单栏是否裁切。
    struct ReadingWidth;
    impl TextMeasurer for ReadingWidth {
        fn measure(&self, text: &str, style: TextStyle, width: f32, _: u8) -> Size {
            let em: f32 = text
                .chars()
                .map(|c| match c {
                    '%' => 0.84,
                    '+' => 0.71,
                    _ => 0.56,
                })
                .sum();
            let metrics = style.metrics();
            Size::new((em * metrics.size).min(width), metrics.line_height)
        }
    }
    let compact = layout::compact(&s.views, 320., CompactKind::Single, None, &ReadingWidth);
    let mut rings = 0;
    let mut readings = Vec::new();
    for p in placed(&compact, Slot::CompactLeading) {
        let width = match &p.paint {
            Paint::Text(run) => {
                readings.push(run.text.content.as_ref());
                ReadingWidth.measure_text(&run.text, f32::MAX, 1).width
            }
            Paint::Ring(_) => {
                rings += 1;
                22.
            }
            _ => continue,
        };
        assert!(
            p.opacity > 0. && p.rect.width + 0.01 >= width,
            "横排裁切：{p:?}"
        );
    }
    assert_eq!(rings, shown);
    assert_eq!(readings, expected);
}

#[test]
fn compact_limit_counts_each_axis_separately_and_keeps_all_pages() {
    let devices = Devices::new(Startup::Ready);
    let spec = &devices.host.plugins()[0];
    assert_eq!(spec.settings["display_count"].as_integer(), Some(2));
    let SettingType::Select { options, .. } = &spec.schema.get("display_count").unwrap().kind
    else {
        panic!("收起时最多显示应为选择项");
    };
    assert_eq!(options.len(), 4);
    for (opt, count) in options.iter().zip(1..=4) {
        assert_eq!(opt.value, SelectValue::Integer(count));
        assert_eq!(opt.label, format!("{count} 台"));
    }
    devices.data(
        "s.rows = {}
         for i=1,15 do
           s.rows[i] = row(string.format('%02d', i), true, 'mouse')
           s.rows[i].battery = 100
         end",
    );
    devices.post("island.devices.battery", None);
    for (limit, numbers, shown) in [
        (2, true, 2),
        (1, true, 1),
        (3, true, 2),
        (4, true, 2),
        (3, false, 3),
        (4, false, 4),
    ] {
        // 首轮用默认值，之后只热更新显示设置，不再发送设备快照。
        if limit != 2 {
            let mut settings = spec.settings.clone();
            settings.insert("display_count".into(), (limit as i64).into());
            settings.insert("show_numbers".into(), numbers.into());
            assert!(
                devices
                    .host
                    .send("devices", PluginEvent::Settings(settings))
            );
        }
        let s = next_battery(&devices.host);
        check_motion(&devices.host, &s);
        let ViewKind::VStack(column) = &s.views.compact_vertical.as_ref().unwrap().kind else {
            panic!("缺少侧边竖排")
        };
        assert_eq!(column.children.len(), limit + 1);
        for (i, child) in column.children[..limit].iter().enumerate() {
            let key = format!("ring:endpoint/{:02}", i + 1);
            assert_eq!(child.common.key, Some(key.as_str().into()));
        }
        let more = format!("+{}", 15 - limit);
        assert!(matches!(&column.children[limit].kind, ViewKind::Text(t) if *t.content == more));
        let more = format!("+{}", 15 - shown);
        let mut labels = vec!["100%"; if numbers { shown } else { 0 }];
        labels.push(&more);
        check_compact_readings(&s, shown, &labels);
        let expanded = layout::expanded(&s.views, s.views.expanded.size, 1920., &Monospace);
        assert_eq!(
            placed(&expanded, Slot::Bottom)
                .filter(|p| matches!(p.paint, Paint::Ring(_)))
                .count(),
            15
        );
        assert!(placed(&expanded, Slot::Bottom).any(|p| p.page == Some(3)));
    }
}

#[test]
fn compact_row_reflows_as_readings_and_overflow_change() {
    let devices = Devices::configured("display_count = 4");
    devices.data(
        "s.rows = {row('a',true),row('b',true),row('c',true)}
         for i,v in ipairs(s.rows) do v.battery = i-1 end",
    );
    // 三个短读数刚好能排下；读数变宽或需给 +N 留位时，末台移入计数。
    for (change, shown, expected) in [
        ("", 3, ["0%", "1%", "2%"]),
        ("s.rows[3].battery=100", 2, ["0%", "1%", "+1"]),
        (
            "s.rows[3].battery=2; s.rows[4]=row('d',true); s.rows[4].battery=3",
            2,
            ["0%", "1%", "+2"],
        ),
        ("s.rows[4]=nil", 3, ["0%", "1%", "2%"]),
    ] {
        devices.data(change);
        let commands = devices.battery_received();
        let HostCommand::Upsert(s) = commands.iter().find(|cmd| battery_command(cmd)).unwrap()
        else {
            unreachable!()
        };
        check_compact_readings(s, shown, &expected);
    }
}

#[test]
fn invalid_config_is_diagnosed_and_dark_accents_reach_both_presentations_unchanged() {
    let mut devices = Devices::configured("accent = 42");
    assert_eq!(devices.settled(), []);
    assert_eq!(
        devices.host.plugins()[0].settings_diagnostics[0].key,
        "accent"
    );
    assert_eq!(devices.trace().matches("accent").count(), 0);
    for (index, (setting, rgb)) in [
        (None, Color::ACCENT_DEFAULT),
        (Some("#102870"), Color::rgb(0x102870)),
        (Some("#000000"), Color::rgb(0x000000)),
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(accent) = setting {
            update_settings(&mut devices.host, accent, true);
        }
        let id = index.to_string();
        devices.changed(&format!(
            "local dev = row('{id}', true, 'headphones'); table.insert(s.rows, dev); s.events = {{dev}}"
        ));
        let commands = devices.settled();
        assert_eq!(commands.len(), 1, "{commands:?}");
        let a = alert(&commands, &id, Connected);
        let accent = a.accent.expect("connected Alert accent");
        assert_eq!(accent, adaptive(rgb));
        assert_eq!(accent.themed(None), rgb);
        let (compact, expanded) = layouts(a);
        check_icon(
            &compact,
            &expanded,
            "Headphones",
            accent,
            accent.with_alpha(0.20),
        );
    }
}

#[test]
fn unload_cancels_the_native_watch_and_each_outstanding_timer() {
    let mut devices = Devices::new(Startup::Ready);
    devices.hold_after_events(|| {
        devices.changed("s.events = {row('speaker', true), row('camera', true)}");
    });
    // The pump has armed both timers and cannot dispatch either before retirement.
    assert!(devices.host.send("devices", PluginEvent::Unload));
    devices.resume.open();
    assert_eq!(devices.host.unload("devices"), UnloadResult::Exited);
    let trace = devices.trace();
    let (setup, cleanup) = trace.split_once("after 250\nafter 250\n").expect(&trace);
    assert_eq!(
        setup,
        "list\non island.devices\nwatch island.devices\nevery 30000\npoll\n"
    );
    let mut cancellations: Vec<_> = cleanup.lines().collect();
    cancellations.sort_unstable();
    assert_eq!(
        cancellations,
        ["cancel timer", "cancel timer", "cancel watch"]
    );
    assert_eq!(devices.host.drain(), []);
}

#[test]
fn watch_failure_is_reported_and_leaves_the_plugin_quiet() {
    let mut devices = Devices::new(Startup::WatchError);
    devices.changed("s.rows = {row('camera', true)}; s.events = {row('camera', true)}");
    assert_eq!(devices.settled(), []);
    let trace = devices.trace();
    let warning = trace
        .strip_prefix("list\non island.devices\nwatch island.devices\n")
        .expect(&trace);
    assert!(warning.ends_with("\nevery 30000\n"), "{warning}");
    assert!(warning.contains("fixture watch failure"), "{warning}");
    assert!(devices.host.generation("devices").unwrap().is_active());
    assert_eq!(devices.host.unload("devices"), UnloadResult::Exited);
    assert_eq!(devices.trace(), trace);
}

#[test]
fn battery_receipts_refresh_open_settings_and_alert_only_on_downward_crossings() {
    let devices = Devices::new(Startup::WatchError);
    devices.settled();
    let session = devices
        .host
        .router()
        .open_preferences("devices")
        .unwrap()
        .unwrap();
    let empty = prefs::page(&session);
    assert!(format!("{empty:?}").contains("尚未发现"));
    assert!(!format!("{empty:?}").contains("显示设备电量"));
    let charge = |level| {
        devices.data(&format!(
            "s.rows = {{row('mouse', true)}}; s.rows[1].battery = {level}"
        ));
        devices.post("island.devices.battery", None);
        alerts_only(devices.settled())
    };
    assert_eq!(charge(40), []);
    let page = prefs::page(&session);
    let (items, _) = forms::collection(&page);
    assert!(items[0].subtitle.as_ref().unwrap().contains("40%"));
    assert_eq!(items[0].enabled, Some(true));
    let warning = charge(25);
    assert!(matches!(&warning[..], [HostCommand::Alert(a)]
        if a.channel.as_ref() == "battery_low" && a.duration.is_none() && a.accent == Some(adaptive(Color::SEMANTIC_WARNING))));
    assert_eq!(charge(27), []);
    assert_eq!(charge(24), []);
    let critical = charge(15);
    // 同 ID 升级告警时，宿主先投递预警的撤回，再投递新告警。
    assert!(matches!(
        (&warning[..], &critical[..]),
        ([HostCommand::Alert(low)], [HostCommand::Dismiss(id), HostCommand::Alert(a)])
            if *id == low.id && a.id == low.id && a.accent == Some(adaptive(Color::SEMANTIC_DESTRUCTIVE))
    ));
    assert!(matches!(&charge(31)[..], [HostCommand::Dismiss(_)]));
    assert_eq!(devices.trace().matches("cached").count(), 6);
    assert_eq!(devices.trace().lines().filter(|&s| s == "list").count(), 1);
    // 24% 时从 25% 降到 22%，新阈值应立即重新布防，下一次降到 22% 必须提醒。
    assert!(matches!(&charge(24)[..], [HostCommand::Alert(_)]));
    let mut settings = devices.host.plugins()[0].settings.clone();
    settings.insert("warning".into(), 22.into());
    assert!(
        devices
            .host
            .send("devices", PluginEvent::Settings(settings))
    );
    assert!(matches!(
        &alerts_only(devices.settled())[..],
        [HostCommand::Dismiss(_)]
    ));
    assert!(matches!(&charge(22)[..], [HostCommand::Alert(_)]));
    // 未提供草稿写入器时，保存失败必须恢复开关并显示原因。
    let latest = prefs::page(&session);
    let toggle = forms::collection(&latest).0[0].on_toggle.clone().unwrap();
    assert!(session.action(toggle, Some(SettingValue::Bool(false))));
    let failed = prefs::page(&session);
    assert!(forms::notice(forms::section(&failed), "保存失败"));
    let entry = &forms::collection(&failed).0[0];
    assert_eq!(entry.enabled, Some(true));
    // 编辑保存失败也不能发布草稿；重试前可取消并回到原来的设备行。
    assert!(session.action(entry.on_edit.clone().unwrap(), None));
    let editor = prefs::page(&session);
    let editor = forms::change(
        &session,
        forms::rows(&editor),
        "显示名称",
        SettingValue::String("新名称".into()),
    );
    forms::press(&session, &editor, "保存");
    let error = prefs::page(&session);
    assert!(forms::notice(forms::rows(&error), "保存失败"));
    forms::press(&session, &error, "取消");
    let page = prefs::page(&session);
    assert_eq!(forms::collection(&page).0[0].title, entry.title);
    assert!(devices.host.drain().is_empty());
}

fn editable_mouse() -> Fixture {
    let files = installation();
    fs::create_dir(files.dir.join("plugins/island")).unwrap();
    files.plugin(
        "island/devices",
        r#"
        local level = 65
        island.on("fixture.charge", function() level = 64 end)
        return {
            list = function() return {{id="m", name="Mouse", kind="mouse", battery=level}} end,
            poll_cases = function() return {} end,
            watch = function() return {cancel=function() end} end,
        }
    "#,
    );
    files
}

#[test]
fn toggling_the_last_device_saves_the_choice_and_ends_the_panel() {
    let files = editable_mouse();
    configure(
        &files,
        r#"device_options = [
          {id="m", name="办公鼠标", icon="gamepad"},
          {id="offline", name="键盘", icon="keyboard", show=false},
        ]"#,
    );
    let (mut host, drafts) = files.start_with_drafts();
    let initial = next_battery(&host);
    check_device_icon(
        &layout::minimal(&initial.views, None, &Monospace),
        "m",
        Some("\u{E7FC}"),
    );
    let session = host.router().open_preferences("devices").unwrap().unwrap();
    let mut page = prefs::page(&session);
    for show in [false, true] {
        let toggle = forms::collection(&page).0[0].on_toggle.clone().unwrap();
        assert!(session.action(toggle, Some(SettingValue::Bool(show))));
        let draft = drafts.recv_timeout(Duration::from_secs(5)).unwrap();
        let options = draft.settings["device_options"].as_array().unwrap();
        assert_eq!(options.len(), 2);
        let offline = options
            .iter()
            .find(|v| v["id"].as_str() == Some("offline"))
            .unwrap();
        assert_eq!(offline["name"].as_str(), Some("键盘"));
        assert_eq!(offline["icon"].as_str(), Some("keyboard"));
        assert_eq!(offline["show"].as_bool(), Some(false));
        let mouse = options
            .iter()
            .find(|v| v["id"].as_str() == Some("m"))
            .unwrap();
        assert_eq!(mouse["name"].as_str(), Some("办公鼠标"));
        assert_eq!(mouse["icon"].as_str(), Some("gamepad"));
        assert_eq!(mouse.get("show").is_none(), show);
        page = prefs::page(&session);
        assert_eq!(forms::collection(&page).0[0].title, "办公鼠标");
        assert_eq!(forms::collection(&page).0[0].enabled, Some(show));
        let command = support::next(&host);
        if show {
            assert!(battery_command(&command));
        } else {
            assert_eq!(
                command,
                HostCommand::End(ActivityId::new("devices", "battery"))
            );
        }
    }
    drop(session);
    // 草稿写入器不回送 settings；关闭偏好页后下一份快照仍须按已保存的设置渲染。
    for name in ["fixture.charge", "island.devices.battery"] {
        assert!(host.send(
            "devices",
            PluginEvent::Custom {
                name: name.into(),
                payload: None
            }
        ));
    }
    let s = next_battery(&host);
    let expanded = layout::expanded(&s.views, s.views.expanded.size, 1920., &Monospace);
    check_device_icon(&expanded, "m", Some("\u{E7FC}"));
    check_text(
        &expanded,
        Slot::Bottom,
        "办公鼠标",
        TextStyle::Title,
        Color::TEXT_PRIMARY,
    );
    assert_eq!(host.unload("devices"), UnloadResult::Exited);
}

#[test]
fn device_editor_previews_restores_and_flags_missing_local_images() {
    let text = |s: &str| SettingValue::String(s.into());
    let preview = |editor: &PrefsPage| {
        let PrefsNode::IslandPreview(p) = forms::rows(editor)[0].content() else {
            panic!("缺少设备预览")
        };
        layout::minimal(&p.views, None, &Monospace)
    };
    let image = |layout: &Layout| {
        layout.primitives.iter().find_map(|p| match &p.paint {
            Paint::Image(img, _) if img.natural.0 > 1 => Some(img.source_hash),
            _ => None,
        })
    };
    let next_icon =
        |host: &PluginHost| layout::minimal(&next_battery(host).views, None, &Monospace);
    let files = editable_mouse();
    configure(&files, r#"device_options = [{id="m", name="旧名称"}]"#);
    let path = files.dir.join("鼠标 图标.png");
    fs::copy("../../plugins/devices/assets/icon.png", &path).unwrap();
    let (mut host, drafts) = files.start_with_drafts();
    next_battery(&host);
    let session = host.router().open_preferences("devices").unwrap().unwrap();
    let edit = |icon| {
        let page = prefs::page(&session);
        let entry = &forms::collection(&page).0[0];
        assert_eq!(entry.title, "旧名称");
        assert!(session.action(entry.on_edit.clone().unwrap(), None));
        let editor = prefs::page(&session);
        assert_eq!(editor.subview.as_ref().unwrap().title, "编辑设备 · Mouse");
        let editor = forms::change(&session, forms::rows(&editor), "显示名称", text("办公鼠标"));
        forms::change(&session, forms::rows(&editor), "设备图标", text(icon))
    };
    let editor = edit("keyboard");
    check_device_icon(&preview(&editor), "m", Some("\u{E765}"));
    forms::press(&session, &editor, "取消");
    let editor = edit("file");
    let editor = forms::change(
        &session,
        forms::rows(&editor),
        "本地图片",
        text(files.dir.join("plugins/devices.lua").to_str().unwrap()),
    );
    assert!(forms::notice(forms::rows(&editor), "无法读取图片"));
    assert!(editor.subview.as_ref().unwrap().footer_actions[1].disabled);
    let editor = forms::change(
        &session,
        forms::rows(&editor),
        "本地图片",
        text(path.to_str().unwrap()),
    );
    let source = image(&preview(&editor)).expect("预览应包含解码后的图片");
    assert!(drafts.try_recv().is_err() && host.drain().is_empty());
    forms::press(&session, &editor, "保存");
    let page = prefs::page(&session);
    assert_eq!(forms::collection(&page).0[0].title, "办公鼠标");
    let saved = drafts.try_recv().unwrap().settings;
    let opt = &saved["device_options"][0];
    assert_eq!(opt["id"].as_str(), Some("m"));
    assert_eq!(opt["name"].as_str(), Some("办公鼠标"));
    assert_eq!(opt["icon"].as_str(), Some("file"));
    assert_eq!(opt["path"].as_str(), path.to_str());
    assert_eq!(opt.as_table().unwrap().len(), 4);
    let s = next_battery(&host);
    check_motion(&host, &s);
    assert_eq!(
        image(&layout::minimal(&s.views, None, &Monospace)),
        Some(source)
    );
    let expanded = layout::expanded(&s.views, s.views.expanded.size, 1920., &Monospace);
    assert_eq!(image(&expanded), Some(source));
    // 原文件不可读时切换开关也要保留原路径，当前实例继续复用已解码的图标。
    let moved = path.with_extension("bak");
    fs::rename(&path, &moved).unwrap();
    let mut page = page;
    for show in [false, true] {
        let toggle = forms::collection(&page).0[0].on_toggle.clone().unwrap();
        assert!(session.action(toggle, Some(SettingValue::Bool(show))));
        page = prefs::page(&session);
        let write = drafts.try_recv().unwrap();
        assert_eq!(write.settings["device_options"][0]["path"], opt["path"]);
        if show {
            assert_eq!(image(&next_icon(&host)), Some(source));
        } else {
            assert_eq!(support::next(&host), HostCommand::End(s.id.clone()));
        }
    }
    fs::rename(&moved, &path).unwrap();
    assert_eq!(host.unload("devices"), UnloadResult::Exited);

    // 新实例应能按原路径重读图片。文件丢失时保留名称、电量环和路径，允许手动恢复默认。
    configure(
        &files,
        &format!("device_options = {}", saved["device_options"]),
    );
    let mut host = files.start();
    assert_eq!(image(&next_icon(&host)), Some(source));
    assert_eq!(host.unload("devices"), UnloadResult::Exited);
    fs::remove_file(&path).unwrap();
    let (mut host, drafts) = files.start_with_drafts();
    let minimal = next_icon(&host);
    assert!(
        minimal
            .primitives
            .iter()
            .any(|p| matches!(&p.paint, Paint::Image(img, _) if img.bgra.as_ref() == [0; 4]))
    );
    assert!(
        minimal
            .primitives
            .iter()
            .any(|p| matches!(p.paint, Paint::Ring(_)))
    );
    let session = host.router().open_preferences("devices").unwrap().unwrap();
    let page = prefs::page(&session);
    let entry = &forms::collection(&page).0[0];
    assert_eq!(entry.title, "办公鼠标");
    assert_eq!(entry.badges[0].text, "请重选图片");
    assert!(session.action(entry.on_edit.clone().unwrap(), None));
    let editor = prefs::page(&session);
    assert!(forms::notice(forms::rows(&editor), "无法读取图片"));
    let editor = forms::change(&session, forms::rows(&editor), "设备图标", text("auto"));
    let editor = forms::change(&session, forms::rows(&editor), "显示名称", text(""));
    forms::press(&session, &editor, "保存");
    assert_eq!(
        forms::collection(&prefs::page(&session)).0[0].title,
        "Mouse"
    );
    assert!(
        drafts.try_recv().unwrap().settings["device_options"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    check_device_icon(&next_icon(&host), "m", Some("\u{E962}"));
    assert_eq!(host.unload("devices"), UnloadResult::Exited);
}

#[test]
fn custom_icons_and_names_follow_ids_and_leave_device_kind_and_low_alerts_intact() {
    let devices = Devices::configured(
        r#"display_count = 1
        device_options = [
          { id="endpoint/buds", name="通勤", icon="keyboard" },
          { id="endpoint/other", name=42, icon="unknown" },
          { id="endpoint/hidden", name=42, show=false },
        ]"#,
    );
    devices.changed(
        "s.rows={row('buds',true,'headphones'),row('other',true,'headphones'),row('hidden',true,'mouse')}
         for _,v in ipairs(s.rows) do v.name='AirPods Pro' end
         s.rows[1].battery=35; s.rows[2].battery=20; s.rows[3].battery=45
         s.events={s.rows[1]}",
    );
    let check_buds = |change| {
        check_alert_identity(
            alert(&devices.settled(), "buds", change),
            "通勤",
            "\u{E765}",
        );
    };
    check_buds(Connected);
    devices.post("island.devices.battery", None);
    let s = next_battery(&devices.host);
    check_compact_readings(&s, 1, &["20%", "+1"]);
    check_device_icon(
        &layout::minimal(&s.views, None, &Monospace),
        "endpoint/other",
        None,
    );
    let expanded = layout::expanded(&s.views, s.views.expanded.size, 1920., &Monospace);
    check_device_icon(&expanded, "endpoint/buds", Some("\u{E765}"));
    check_device_icon(&expanded, "endpoint/other", None);
    let session = devices
        .host
        .router()
        .open_preferences("devices")
        .unwrap()
        .unwrap();
    let page = prefs::page(&session);
    let rows = forms::collection(&page).0;
    assert_eq!(rows[1].title, "通勤");
    assert_eq!(rows[1].subtitle.as_deref(), Some("真无线耳机 · 35%"));
    assert!(
        rows.iter()
            .any(|v| v.title == "AirPods Pro" && v.enabled == Some(true))
    );
    // 隐藏设备不提醒；只因收起数量受限的设备仍以自定义名和警告图标提醒。
    devices.data("s.rows[3].battery=10");
    assert!(alerts_only(devices.battery_received()).is_empty());
    devices.data("s.rows[1].battery=25");
    let commands = alerts_only(devices.battery_received());
    let [HostCommand::Alert(low)] = &commands[..] else {
        panic!("缺少低电量提醒")
    };
    assert_eq!(low.channel.as_ref(), "battery_low");
    check_alert_identity(low, "通勤", "BatteryLow");
    devices.changed("s.events={row('buds',false,'headphones')}; s.rows={s.rows[2]}");
    check_buds(Disconnected);
}

#[test]
fn a_failed_list_preserves_the_first_real_change_and_last_known_state() {
    let devices = Devices::new(Startup::ListError);
    // Only the phone changed after watch started. The camera was already online.
    devices.changed(
        "s.rows = {row('camera', true), row('phone', true)}; s.events = {row('phone', true)}",
    );
    let commands = devices.settled();
    assert_eq!(commands.len(), 1);
    alert(&commands, "phone", Connected);

    devices.changed("s.rows = nil; s.events = {row('phone', false)}");
    assert_eq!(devices.settled(), []);
    assert_eq!(devices.trace().matches("fixture list failure").count(), 2);

    devices.changed("s.rows = {}; s.events = {row('phone', false)}");
    let commands = devices.settled();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0], HostCommand::Dismiss(Connected.id("phone")));
    alert(&commands, "phone", Disconnected);
}

#[test]
fn a_cold_list_failure_discards_guesses_and_rebuilds_the_baseline_around_pending_devices() {
    let devices = Devices::new(Startup::ListError);
    devices.changed("s.events = {row('phone', true), row('camera', true), row('speaker', false)}");
    assert_eq!(devices.settled(), []);
    assert_eq!(devices.trace().matches("fixture list failure").count(), 4);

    // The phone's failed connection must not consume its first confirmed disconnect.
    // The microphone still has a pending connection when the phone establishes the baseline.
    devices.changed(
        "s.rows = {row('camera', true), row('speaker', false), row('microphone', true)};
         s.events = {row('phone', false), row('microphone', true)}",
    );
    let commands = devices.settled();
    assert_eq!(commands.len(), 2, "{commands:?}");
    alert(&commands, "phone", Disconnected);
    alert(&commands, "microphone", Connected);

    devices.changed(
        "s.rows = {row('speaker', true)}; s.events = {row('camera', false), row('speaker', true)}",
    );
    let commands = devices.settled();
    assert_eq!(commands.len(), 2, "{commands:?}");
    alert(&commands, "camera", Disconnected);
    alert(&commands, "speaker", Connected);
}

#[test]
fn charging_approximate_parts_and_gamepad_render_and_suppress_low_battery_alerts() {
    let devices = Devices::new(Startup::WatchError);
    devices.settled();
    let session = devices
        .host
        .router()
        .open_preferences("devices")
        .unwrap()
        .unwrap();

    // 1. Gamepad discharging at 10% (approximate) triggers critical low-battery alert and shows ≈10%.
    devices.data(
        "s.rows = {{
            id = 'xbox:controller-1', name = 'Xbox 无线手柄', kind = 'gamepad',
            bluetooth = false, connected = true, battery = 20, charging = false, approximate = true,
        }}",
    );
    devices.post("island.devices.battery", None);
    let initial = devices.settled();
    assert!(initial.iter().any(battery_command));
    assert_eq!(alerts_only(initial), []);

    devices.data("s.rows[1].battery = 10");
    devices.post("island.devices.battery", None);
    let low_cmds = devices.settled();
    assert!(matches!(
        &alerts_only(low_cmds)[..],
        [HostCommand::Alert(a)] if a.channel.as_ref() == "battery_low"
    ));

    // 2. Plugging in charger at 10% dismisses the active low-battery alert and shows "充电中" + "≈10%".
    devices.data("s.rows[1].charging = true");
    devices.post("island.devices.battery", None);
    let charging_cmds = devices.settled();
    let snapshot = charging_cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::Upsert(s) if s.id == ActivityId::new("devices", "battery") => {
                Some(s.as_ref())
            }
            _ => None,
        })
        .expect("updated battery activity while charging");
    check_motion(&devices.host, snapshot);
    assert!(matches!(
        &alerts_only(charging_cmds.clone())[..],
        [HostCommand::Dismiss(_)]
    ));

    // Gamepad glyph U+E7FC appears in compact/expanded, expanded shows "无线手柄 · 充电中" & "≈10%".
    let compact = layout::compact(&snapshot.views, 320., CompactKind::Single, None, &Monospace);
    assert_eq!(
        symbol(&compact, Slot::CompactLeading, "\u{E7FC}"),
        Some(adaptive(Color::ACCENT_DEFAULT))
    );
    check_text(
        &compact,
        Slot::CompactLeading,
        "10%",
        TextStyle::Label,
        adaptive(Color::SEMANTIC_DESTRUCTIVE),
    );
    let expanded = layout::expanded(
        &snapshot.views,
        snapshot.views.expanded.size,
        1920.,
        &Monospace,
    );
    let texts: Vec<String> = expanded
        .primitives
        .iter()
        .filter_map(|p| match &p.paint {
            Paint::Text(run) => Some(run.text.content.to_string()),
            _ => None,
        })
        .collect();
    let joined = texts.join("|");
    assert!(joined.contains("无线手柄 · 充电中"), "{joined}");
    assert!(joined.contains("≈10%"), "{joined}");
    let bolt = bolt_rect(&compact, Slot::CompactLeading, "bolt:xbox:controller-1").unwrap();
    assert_eq!((bolt.width, bolt.height), (10., 12.));
    let has_flow = |layout: &Layout| {
        placed(layout, Slot::Bottom)
            .any(|p| matches!(&p.paint, Paint::Canvas(canvas) if canvas.scroll.is_some()))
    };
    assert!(has_flow(&expanded));

    // 3. Unplugging charger while still at 10% re-triggers critical low-battery alert.
    devices.data("s.rows[1].charging = false");
    devices.post("island.devices.battery", None);
    let unplugged = devices.settled();
    let HostCommand::Upsert(s) = unplugged.iter().find(|c| battery_command(c)).unwrap() else {
        unreachable!()
    };
    assert!(!has_flow(&layout::expanded(
        &s.views,
        s.views.expanded.size,
        1920.,
        &Monospace
    )));
    assert!(matches!(
        &alerts_only(unplugged)[..],
        [HostCommand::Alert(a)] if a.channel.as_ref() == "battery_low"
    ));

    // 4. AirPods / TWS `parts` render Left / Right / Case details in expanded & preferences views,
    //    and update when only the case battery changes.
    devices.data(
        "s.rows = {{
            id = 'airpods-pro', name = 'AirPods Pro', kind = 'headphones',
            bluetooth = true, connected = true, battery = 70, charging = false, approximate = true,
            parts = {
                left = { battery = 80, charging = false },
                right = { battery = 70, charging = true },
                case = { battery = 90, charging = true },
            },
        }}",
    );
    devices.post("island.devices.battery", None);
    let pods_cmds = devices.settled();
    let pods_snap = pods_cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::Upsert(s) if s.id == ActivityId::new("devices", "battery") => {
                Some(s.as_ref())
            }
            _ => None,
        })
        .expect("AirPods battery activity");
    let pods_exp = layout::expanded(
        &pods_snap.views,
        pods_snap.views.expanded.size,
        1920.,
        &Monospace,
    );
    check_part_readings(
        &pods_exp,
        "airpods-pro",
        Some(70),
        [Some(80), Some(70), Some(90)],
        [false, true, true],
    );

    let page = prefs::page(&session);
    let (items, _) = forms::collection(&page);
    let sub = items[0].subtitle.as_ref().unwrap();
    assert!(
        sub.contains("≈70%") && sub.contains("左 80% · 右 70% 充电 · 盒 90% 充电"),
        "{sub}"
    );

    devices.data("s.rows[1].parts.case.battery = 85");
    devices.post("island.devices.battery", None);
    assert!(devices.settled().iter().any(battery_command));
    let page = prefs::page(&session);
    let (items, _) = forms::collection(&page);
    assert!(items[0].subtitle.as_ref().unwrap().contains("盒 85% 充电"));
}

// 闪电的 Key 属于中性底面；画布按相对子路径随它迁移，不能再用矩形遮挡圆环。
fn bolt_rect(layout: &Layout, slot: Slot, key: &str) -> Option<Rect> {
    let base = placed(layout, slot).find(|p| p.id == NodeId::Stable(Identity::Key(key.into())))?;
    assert_eq!(
        base.paint,
        Paint::Surface(Color::surface(SurfaceId::Neutral))
    );
    let child = NodeId::Stable(Identity::Child(key.into(), [0].into()));
    let glyph = placed(layout, slot).find(|p| p.id == child).unwrap();
    assert_eq!(glyph.rect, base.rect);
    let Paint::Canvas(c) = &glyph.paint else {
        panic!("缺少闪电画布 {key}")
    };
    let bolt = Color {
        usage: Usage::Icon,
        surface: SurfaceId::Neutral,
        ..adaptive(Color::SEMANTIC_POSITIVE)
    };
    assert!(matches!(&*c.ops, [CanvasOp::Path {
        color: CanvasBrush::Solid(ink), fill: true, ..
    }] if *ink == bolt));
    Some(base.rect)
}

fn check_part_readings(
    layout: &Layout,
    id: &str,
    total: Option<u8>,
    expected: [Option<u8>; 3],
    charging: [bool; 3],
) {
    check_split_readings(layout, id, total, expected, charging, false);
}

fn check_split_readings(
    layout: &Layout,
    id: &str,
    total: Option<u8>,
    expected: [Option<u8>; 3],
    charging: [bool; 3],
    previous_case: bool,
) {
    let by_key = |key: &str| {
        placed(layout, Slot::Bottom).find(|p| p.id == NodeId::Stable(Identity::Key(key.into())))
    };
    let tone = |level| match level {
        None => Color::semantic(Role::Secondary),
        Some(0..=15) => adaptive(Color::SEMANTIC_DESTRUCTIVE),
        Some(16..=25) => adaptive(Color::SEMANTIC_WARNING),
        _ => adaptive(Color::SEMANTIC_POSITIVE),
    };
    assert!(by_key(&format!("battery:{id}")).is_none());
    let status = by_key(&format!("row:kind:{id}")).unwrap();
    assert!(matches!(&status.paint, Paint::Text(t) if t.text.content.as_ref() == "真无线耳机"));
    let name = by_key(&format!("row:name:{id}")).unwrap();
    assert!((name.rect.x - status.rect.x).abs() < 0.01);
    let icon = by_key(&format!("icon:{id}")).unwrap().rect;
    assert!(icon.right() <= name.rect.x);
    let ring = by_key(&format!("ring:{id}"));
    assert_eq!(ring.is_some(), total.is_some());
    if let (Some(ring), Some(level)) = (ring, total) {
        let Paint::Ring(r) = ring.paint else {
            panic!("缺少整机电量环")
        };
        assert!((r.value - f32::from(level) / 100.).abs() < 1e-6);
        assert_eq!(r.color, Some(tone(total)));
        assert!(ring.rect.right() <= name.rect.x);
        assert!((ring.rect.center().0 - icon.center().0).abs() < 0.01);
        assert!((ring.rect.center().1 - icon.center().1).abs() < 0.01);
    }

    let mut right = name.rect.right().max(status.rect.right());
    for (i, part) in ["left", "right", "case"].into_iter().enumerate() {
        let get = |kind| by_key(&format!("part:{kind}:{part}:{id}"));
        let value = get("value").unwrap();
        let Paint::Text(run) = &value.paint else {
            panic!("缺少 {part} 电量读数")
        };
        let level = expected[i];
        assert_eq!(
            run.text.content.as_ref(),
            level.map_or_else(|| "--".to_owned(), |n| format!("{n}%"))
        );
        let previous = get("previous");
        assert_eq!(previous.is_some(), previous_case && part == "case");
        assert_eq!(
            run.text.color,
            Some(if previous.is_some() {
                Color::semantic(Role::Secondary)
            } else {
                tone(level)
            })
        );
        let label = get("label").unwrap();
        match &label.paint {
            Paint::Text(t) if part != "case" => assert_eq!(t.text.content.as_ref(), ["L", "R"][i]),
            Paint::Canvas(c) if part == "case" => assert!(!c.ops.is_empty()),
            _ => panic!("缺少 {part} 标识"),
        }
        assert!(value.rect.bottom() <= label.rect.y);
        let divider = get("divider");
        assert_eq!(divider.is_some(), i > 0);
        if let Some(d) = divider {
            assert!(matches!(&d.paint, Paint::Canvas(c) if matches!(&*c.ops,
                [CanvasOp::Rect { color: CanvasBrush::Solid(ink), .. }]
                if *ink == Color::semantic(Role::Divider))));
            assert!(d.rect.height > d.rect.width && d.rect.x >= right);
            assert!((d.rect.center().1 - icon.center().1).abs() < 0.01);
            right = d.rect.right();
        }
        assert!(
            value.rect.x >= right && label.rect.x >= right,
            "读数列重叠 {part}"
        );
        let bolt = bolt_rect(layout, Slot::Bottom, &format!("part:bolt:{part}:{id}"));
        assert_eq!(bolt.is_some(), charging[i]);
        let label_end = if let Some(previous) = previous {
            assert!(bolt.is_none());
            assert!(
                matches!(&previous.paint, Paint::Text(t) if t.text.content.as_ref() == "上次"
                && t.text.color == Some(Color::semantic(Role::Secondary)))
            );
            assert!(
                previous.rect.x >= label.rect.right() && previous.rect.y >= value.rect.bottom()
            );
            assert!(previous.rect.right() - label.rect.x <= 38.);
            previous.rect.right()
        } else if let Some(bolt) = bolt {
            assert!(bolt.x >= label.rect.right() && bolt.y >= value.rect.bottom());
            bolt.right()
        } else {
            label.rect.right()
        };
        assert!(((label.rect.x + label_end) / 2. - value.rect.center().0).abs() < 0.01);
        right = label_end.max(value.rect.right());
    }
}

fn check_device_icon(layout: &Layout, id: &str, symbol: Option<&str>) {
    let key = NodeId::Stable(Identity::Key(format!("icon:{id}").as_str().into()));
    let icon = layout
        .primitives
        .iter()
        .find(|p| p.id == key)
        .unwrap_or_else(|| panic!("缺少设备图标 {id}"));
    assert!(icon.rect.width > 0. && icon.rect.height > 0.);
    match (&icon.paint, symbol) {
        (Paint::Symbol(s), Some(name)) => assert_eq!(Some(s.id), SymbolId::parse(name)),
        (Paint::Canvas(c), None) => {
            assert!(c.ops.len() >= 2 && c.scroll.is_none());
            assert!(c.ops.iter().all(|op| matches!(op,
                CanvasOp::Rect { color: CanvasBrush::Solid(ink), .. }
                if *ink == Color::semantic(Role::Icon))));
        }
        _ => panic!("设备 {id} 图标错误：{:?}", icon.paint),
    }
}

#[test]
fn earbud_connection_alerts_recognize_the_model_before_battery_data_arrives() {
    let devices = Devices::new(Startup::Ready);
    for change in [Connected, Disconnected] {
        let online = matches!(change, Connected);
        devices.changed(&format!(
            "local t = row('clip', {online}, 'headphones'); t.name = 'HUAWEI FreeClip 2'; \
             s.events = {{t}}; s.rows = {online} and {{t}} or {{}}"
        ));
        let commands = devices.settled();
        let (compact, expanded) = layouts(alert(&commands, "clip", change));
        for (layout, slot) in [(&compact, Slot::CompactLeading), (&expanded, Slot::Leading)] {
            let icon = placed(layout, slot)
                .find(|p| p.id == NodeId::Stable(Identity::Key("icon".into())))
                .expect("耳塞图标应在两种呈现之间迁移");
            assert!(matches!(&icon.paint, Paint::Canvas(c) if c.ops.len() >= 2));
        }
        check_text(
            &compact,
            Slot::CompactTrailing,
            if online { "已连接" } else { "已断开" },
            TextStyle::Label,
            if online {
                Color::semantic(Role::Positive)
            } else {
                Color::semantic(Role::Tertiary)
            },
        );
    }
}

#[test]
fn earbuds_and_headsets_keep_distinct_icons_in_the_same_panel() {
    let devices = Devices::new(Startup::WatchError);
    devices.settled();
    for (buds, other, kind, symbol) in [
        ("AirPods Pro", "AirPods Max", "headphones", "Headphones"),
        (
            "Galaxy Buds",
            "HUAWEI FreeBuds Studio",
            "headphones",
            "Headphones",
        ),
        ("真无线耳机", "WH-1000XM5", "headphones", "Headphones"),
        (
            "EDIFIER X5 Pro",
            "EDIFIER W820NB",
            "headphones",
            "Headphones",
        ),
        ("edifier-x5-pro", "POCO X5 Pro", "bluetooth", "Bluetooth"),
        (
            "漫步者X5PRO",
            "EDIFIER X5 Pro Max",
            "bluetooth",
            "Bluetooth",
        ),
        ("自定义名称", "蓝牙设备", "bluetooth", "Bluetooth"),
    ] {
        devices.data(&format!(
            r#"s.rows = {{
                {{ id="buds", name="{buds}", kind="headphones", connected=true, battery=60 }},
                {{ id="other", name="{other}", kind="{kind}", connected=true, battery=80 }}
            }}
            if s.rows[1].name == "自定义名称" then
                s.rows[1].battery=nil
                s.rows[1].parts={{case={{battery=85}}}}
            elseif s.rows[1].name == "AirPods Pro" then
                s.rows[1].parts={{left={{battery=75}},right={{battery=60}}}}
            end"#
        ));
        let commands = devices.battery_received();
        let [HostCommand::Upsert(snapshot)] = &commands[..] else {
            panic!("设备快照缺失 {commands:?}")
        };
        let views = &snapshot.views;
        let compact = layout::compact(views, 320., CompactKind::Single, None, &Monospace);
        let expanded = layout::expanded(views, views.expanded.size, 1920., &Monospace);
        for layout in [&compact, &expanded] {
            check_device_icon(layout, "buds", None);
            check_device_icon(layout, "other", Some(symbol));
        }
        let rect = |key: &str| {
            placed(&expanded, Slot::Bottom)
                .find(|p| p.id == NodeId::Stable(Identity::Key(key.into())))
                .unwrap()
                .rect
        };
        assert!((rect("row:name:buds").x - rect("row:name:other").x).abs() < 0.01);
        assert!((rect("icon:buds").center().0 - rect("icon:other").center().0).abs() < 0.01);
        if buds != "自定义名称" {
            let (a, b) = (rect("ring:buds"), rect("ring:other"));
            assert_eq!((a.x, a.width, a.height), (b.x, b.width, b.height));
        }
        let other_label = if kind == "headphones" {
            "头戴式耳机"
        } else {
            "蓝牙设备"
        };
        for (id, label) in [("buds", "真无线耳机"), ("other", other_label)] {
            let key = NodeId::Stable(Identity::Key(format!("row:kind:{id}").as_str().into()));
            let subtitle = placed(&expanded, Slot::Bottom)
                .find(|p| p.id == key)
                .unwrap();
            assert!(matches!(&subtitle.paint, Paint::Text(t) if t.text.content.as_ref() == label));
        }
        // 仅上报盒电量时，整机电量未知，极简态应优先展示有整机读数的设备。
        let minimal = layout::minimal(views, None, &Monospace);
        if buds == "自定义名称" {
            check_device_icon(&minimal, "other", Some(symbol));
        } else {
            check_device_icon(&minimal, "buds", None);
        }
    }
}

#[test]
fn edifier_bd01_shows_real_split_levels_and_falls_back_to_windows() {
    let devices = Devices::new(Startup::WatchError);
    devices.settled();
    devices.data(
        r#"s.rows = {{
            id="bd01", name="EDIFIER X5 Pro", kind="headphones", bluetooth=true, connected=true,
            battery=74, parts={left={battery=74},right={battery=86}}
        }}"#,
    );
    let panel = || {
        devices.post("island.devices.battery", None);
        let snapshot = next_battery(&devices.host);
        let views = &snapshot.views;
        let panel = layout::expanded(views, views.expanded.size, 1920., &Monospace);
        check_device_icon(&panel, "bd01", None);
        panel
    };
    check_part_readings(
        &panel(),
        "bd01",
        Some(74),
        [Some(74), Some(86), None],
        [false; 3],
    );
    devices.data("s.rows[1].parts=nil; s.rows[1].battery=90");
    check_text(
        &panel(),
        Slot::Bottom,
        "90%",
        TextStyle::Kpi,
        adaptive(Color::SEMANTIC_POSITIVE),
    );
}

fn check_total_and_previous_case(layout: &Layout, id: &str, total: u8, case: Option<u8>) {
    let field = |key: &str| {
        let key = format!("{key}:{id}");
        placed(layout, Slot::Bottom)
            .find(|p| p.id == NodeId::Stable(Identity::Key(key.as_str().into())))
    };
    let reading = field("battery").unwrap();
    assert!(matches!(&reading.paint, Paint::Text(t)
        if t.text.content.as_ref() == format!("{total}%") && t.text.style == TextStyle::Kpi));
    for side in ["left", "right"] {
        assert!(field(&format!("part:value:{side}")).is_none());
        assert!(field(&format!("part:label:{side}")).is_none());
    }
    assert!(field("part:bolt:case").is_none());
    for key in ["part:value:case", "part:previous:case", "part:label:case"] {
        assert_eq!(field(key).is_some(), case.is_some(), "{key}");
    }
    if let Some(level) = case {
        let value = field("part:value:case").unwrap();
        let note = field("part:previous:case").unwrap();
        let icon = field("part:label:case").unwrap();
        let divider = field("part:divider:case").unwrap();
        assert!(reading.rect.right() <= divider.rect.x && divider.rect.right() <= value.rect.x);
        assert!(value.rect.bottom() <= note.rect.y && icon.rect.right() <= note.rect.x);
        for (node, expected) in [(value, format!("{level}%")), (note, "上次".into())] {
            assert!(matches!(&node.paint, Paint::Text(t)
                if t.text.content.as_ref() == expected && t.text.color == Some(Color::semantic(Role::Secondary))));
        }
    }
}

#[test]
fn edifier_case_memory_refreshes_the_panel_and_preferences_even_at_the_same_level() {
    let devices = Devices::new(Startup::WatchError);
    devices.settled();
    let session = devices
        .host
        .router()
        .open_preferences("devices")
        .unwrap()
        .unwrap();
    let refresh = || {
        let commands = devices.battery_received();
        let Some(HostCommand::Upsert(snapshot)) = commands.into_iter().find(battery_command) else {
            panic!("仓电量或来源变化后没有更新设备卡片")
        };
        let page = prefs::page(&session);
        let (items, _) = forms::collection(&page);
        let subtitle = items[0].subtitle.as_ref().unwrap().to_string();
        let v = &snapshot.views;
        let expanded = layout::expanded(v, v.expanded.size, 1920., &Monospace);
        (snapshot, expanded, subtitle)
    };
    let check = |left: u8, right: u8, case: u8, previous: bool, charging: bool| {
        let (snapshot, panel, subtitle) = refresh();
        let total = left.min(right);
        check_compact_readings(&snapshot, 1, &[&format!("{total}%")]);
        check_split_readings(
            &panel,
            "buds",
            Some(total),
            [Some(left), Some(right), Some(case)],
            [false, false, charging],
            previous,
        );
        let source = if previous { "上次 " } else { "" };
        let state = if charging { " 充电" } else { "" };
        assert!(
            subtitle.ends_with(&format!(
                "左 {left}% · 右 {right}% · 盒 {source}{case}%{state}）"
            )),
            "{subtitle}"
        );
    };
    devices.data(
        r#"s.rows = {{
        id="buds", name="EDIFIER X5 Pro", kind="headphones", bluetooth=true, connected=true,
        battery=68, parts={left={battery=68},right={battery=78},case={battery=76}}
    }}"#,
    );
    check(68, 78, 76, false, false);
    devices.data("s.rows[1].battery=74; s.rows[1].parts={left={battery=74}, right={battery=86}}");
    check(74, 86, 76, true, false);
    devices.data("s.rows[1].parts.case={battery=76}");
    check(74, 86, 76, false, false);
    // 更低的盒电量不影响胶囊。记忆只保留百分比，不能沿用充电标记。
    devices.data("s.rows[1].parts.case={battery=12, charging=true}");
    check(74, 86, 12, false, true);
    devices.data("s.rows[1].parts.case={battery=0}");
    check(74, 86, 12, true, false);
    devices.data("s.rows[1].battery=90; s.rows[1].parts=nil");
    let (snapshot, panel, subtitle) = refresh();
    check_compact_readings(&snapshot, 1, &["90%"]);
    check_text(
        &panel,
        Slot::Bottom,
        "90%",
        TextStyle::Kpi,
        adaptive(Color::SEMANTIC_POSITIVE),
    );
    check_total_and_previous_case(&panel, "buds", 90, Some(12));
    assert_eq!(subtitle, "真无线耳机 · 90%（盒 上次 12%）");
    devices.data("s.rows[1].battery=66; s.rows[1].parts={left={battery=66},right={battery=77},case={battery=101}}");
    check(66, 77, 12, true, false);
}

#[test]
fn x5_case_notifications_survive_immediate_disconnect_without_manual_refresh() {
    let devices = Devices::new(Startup::Ready);
    devices.settled();
    let cache = devices
        .files
        .dir
        .join("本地数据/Island/state/devices-x5-case.tsv");
    let publish = |event, code| {
        devices.data(code);
        devices.post(event, None);
        let snapshot = next_battery(&devices.host);
        let views = &snapshot.views;
        layout::expanded(views, views.expanded.size, 320., &Monospace)
    };
    let ears = r#"s.rows={{id="buds",name="EDIFIER X5 Pro",kind="headphones",
        connected=true,battery=75,parts={left={battery=75},right={battery=86}}}}"#;
    publish("island.devices.battery", ears);
    let live = publish(
        "island.devices.parts",
        "s.rows[1].parts.case={battery=76}; s.cases={buds=76}",
    );
    check_part_readings(
        &live,
        "buds",
        Some(75),
        [Some(75), Some(86), Some(76)],
        [false; 3],
    );

    // 最后一条有效回包到达后立刻合盖，收到回执时列表里已经找不到耳机。
    for (event, level) in [("island.devices.parts", 74), ("island.devices.battery", 71)] {
        devices.data(&format!(
            "s.rows={{}}; s.cases=s.monitor_case and {{buds={level}}}"
        ));
        devices.post(event, None);
        assert_eq!(
            support::next(&devices.host),
            HostCommand::End(ActivityId::new("devices", "battery"))
        );
        let saved = fs::read_to_string(&cache).unwrap();
        assert!(saved.ends_with(&format!("\t{level}\n")));
        let resumed = publish("island.devices.battery", ears);
        check_split_readings(
            &resumed,
            "buds",
            Some(75),
            [Some(75), Some(86), Some(level)],
            [false; 3],
            true,
        );
    }
    // 无变化、相同仓值与无效回包都不能覆盖文件或再次发布读数。
    let sentinel = format!("{}\n", fs::read_to_string(&cache).unwrap());
    fs::write(&cache, &sentinel).unwrap();
    for cases in [
        "{buds=71}",
        "{buds=0}",
        "{buds=101}",
        "{buds=8.5}",
        "{buds='88',[' ']=60,[1]=65}",
    ] {
        devices.data(&format!("s.cases={cases}"));
        devices.post("island.devices.parts", None);
        assert!(devices.settled().is_empty());
    }
    assert_eq!(fs::read_to_string(&cache).unwrap(), sentinel);
    let trace = devices.trace();
    assert_eq!(trace.lines().filter(|&s| s == "list").count(), 1);
    assert_eq!(trace.matches("every ").count(), 1);
    assert!(!trace.contains("after "));
}

#[test]
fn x5_quick_close_saves_a_late_case_when_the_panel_has_already_ended() {
    let devices = Devices::new(Startup::Ready);
    devices.settled();
    let cache = devices
        .files
        .dir
        .join("本地数据/Island/state/devices-x5-case.tsv");
    let reconnect = || {
        devices.data(
            r#"s.rows={{id="buds",name="EDIFIER X5 Pro",kind="headphones",
            connected=true,battery=74,parts={left={battery=74},right={battery=86}}}}"#,
        );
        devices.post("island.devices.battery", None);
        let snapshot = next_battery(&devices.host);
        let views = &snapshot.views;
        layout::expanded(views, views.expanded.size, 320., &Monospace)
    };
    let disconnect = || {
        devices.data("s.rows={}");
        devices.post("island.devices.battery", None);
        assert_eq!(
            support::next(&devices.host),
            HostCommand::End(ActivityId::new("devices", "battery"))
        );
        assert!(devices.settled().is_empty());
    };
    reconnect();
    disconnect();
    assert!(!cache.exists());
    // 模拟另一轮事件才交付最后的仓值。此时设备已不在线，不能重新弹出面板。
    devices.data("s.cases=s.monitor_case and {buds=76}");
    devices.post("island.devices.parts", None);
    assert!(devices.settled().is_empty());
    let saved = fs::read_to_string(&cache).unwrap();
    assert!(saved.ends_with("\t76\n"));
    let check = |panel: &Layout| {
        check_split_readings(
            panel,
            "buds",
            Some(74),
            [Some(74), Some(86), Some(76)],
            [false; 3],
            true,
        );
    };
    check(&reconnect());
    // 这次合盖完全没有收到仓值。保留上次记录，不能把系统总电量当成仓值。
    disconnect();
    check(&reconnect());
    assert_eq!(fs::read_to_string(&cache).unwrap(), saved);
    assert_eq!(devices.trace().lines().filter(|&s| s == "list").count(), 1);
}

#[test]
fn x5_case_subscription_follows_both_switches_and_stops_on_unload() {
    let mut devices = Devices::new(Startup::Ready);
    devices.settled();
    devices.data("s.track_monitor=true");
    let configure = |automatic: bool, monitor: bool| {
        let mut settings = devices.host.plugins()[0].settings.clone();
        settings.insert("auto_refresh".into(), automatic.into());
        settings.insert("monitor_case".into(), monitor.into());
        assert!(
            devices
                .host
                .send("devices", PluginEvent::Settings(settings))
        );
        devices.settled();
    };
    // 无 X5 时切换开关不应发起采集；首轮枚举迟到时应立即补发最新状态。
    configure(true, false);
    assert_eq!(devices.trace().matches("list\n").count(), 1);
    devices.data(
        r#"s.rows={{id="buds",name="漫步者 X5-Pro",kind="headphones",
        battery=75,parts={left={battery=75},right={battery=86}}}}"#,
    );
    devices.battery_received();
    configure(true, true);
    configure(true, true);
    configure(false, true);
    configure(false, false);
    configure(false, true);
    configure(true, true);
    assert_eq!(devices.host.unload("devices"), UnloadResult::Exited);
    let trace = devices.trace();
    assert_eq!(
        trace
            .lines()
            .filter(|line| line.starts_with("monitor "))
            .collect::<Vec<_>>(),
        [
            "monitor false",
            "monitor true",
            "monitor false",
            "monitor true"
        ]
    );
    assert_eq!(trace.matches("every 30000\n").count(), 2);
    assert!(!trace.contains("priority"));
    assert!(!trace.contains("after "));
    assert!(trace.ends_with("cancel watch\n"));
}

#[test]
fn edifier_case_cache_survives_reload_and_only_changes_on_fresh_values() {
    let mut devices = Devices::new(Startup::WatchError);
    devices.settled();
    let cache = devices
        .files
        .dir
        .join("本地数据/Island/state/devices-x5-case.tsv");
    const ID: &str = "private-buds-112233445566";
    let panel = |devices: &Devices, rows: &str| {
        devices.data(rows);
        devices.post("island.devices.battery", None);
        let snapshot = next_battery(&devices.host);
        let views = &snapshot.views;
        layout::expanded(views, views.expanded.size, 320., &Monospace)
    };
    let reload = |devices: &mut Devices| {
        let spec = devices.host.plugins()[0].clone();
        // SAFETY: 只重载本夹具的插件和模拟设备模块，沿用隔离目录及仍然有效的事件句柄。
        assert_eq!(
            unsafe { devices.host.reload(spec, None) }.unwrap(),
            UnloadResult::Exited
        );
        devices.settled();
    };
    let total =
        format!(r#"s.rows={{{{id="{ID}",name="EDIFIER X5 Pro",kind="headphones",battery=80}}}}"#);
    check_total_and_previous_case(&panel(&devices, &total), ID, 80, None);
    assert!(!cache.exists());
    panel(
        &devices,
        "s.rows[1].parts={left={battery=75},right={battery=86},case={battery=76,charging=true}}",
    );
    let saved = fs::read_to_string(&cache).unwrap();
    let key = saved.strip_suffix("\t76\n").unwrap();
    assert_eq!(key.len(), 64);
    assert!(
        key.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert!(!saved.contains("112233445566"));
    // 加入无效记录作为哨兵，数值未变时不应覆盖文件。重载时忽略损坏的行。
    let sentinel = format!("无效行\n{saved}未写完");
    fs::write(&cache, &sentinel).unwrap();
    panel(&devices, "s.rows[1].parts.case.charging=false");
    assert_eq!(fs::read_to_string(&cache).unwrap(), sentinel);
    reload(&mut devices);
    check_total_and_previous_case(&panel(&devices, &total), ID, 80, Some(76));
    let split = panel(
        &devices,
        "s.rows[1].battery=75; s.rows[1].parts={left={battery=75},right={battery=86}}",
    );
    check_split_readings(
        &split,
        ID,
        Some(75),
        [Some(75), Some(86), Some(76)],
        [false; 3],
        true,
    );
    check_total_and_previous_case(
        &panel(
            &devices,
            "s.rows[1].parts=nil; s.rows[1].name='POCO X5 Pro'",
        ),
        ID,
        75,
        None,
    );
    check_total_and_previous_case(
        &panel(
            &devices,
            "s.rows[1].id='other'; s.rows[1].name='漫步者 X5 Pro'",
        ),
        "other",
        75,
        None,
    );
    assert_eq!(fs::read_to_string(&cache).unwrap(), sentinel);
    fs::write(
        &cache,
        format!("{key}\t0\n{key}\t101\n{key}\t12.5\n{key}\t88"),
    )
    .unwrap();
    reload(&mut devices);
    check_total_and_previous_case(&panel(&devices, &total), ID, 80, None);
    panel(&devices, "s.rows[1].parts={case={battery=100}}");
    assert_eq!(fs::read_to_string(&cache).unwrap(), format!("{key}\t100\n"));
    assert_eq!(fs::read_dir(cache.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn edifier_case_memory_works_when_the_cache_directory_is_unavailable() {
    let devices = Devices::new(Startup::WatchError);
    devices.settled();
    let blocked = devices.files.dir.join("本地数据/Island");
    fs::write(&blocked, "保留").unwrap();
    devices.data(
        r#"s.rows={{id="buds", name="EDIFIER-X5-Pro", kind="headphones",
        battery=75,parts={left={battery=75},case={battery=76}}}}"#,
    );
    devices.post("island.devices.battery", None);
    next_battery(&devices.host);
    devices.data("s.rows[1].battery=80; s.rows[1].parts=nil");
    devices.post("island.devices.battery", None);
    let snapshot = next_battery(&devices.host);
    let views = &snapshot.views;
    let panel = layout::expanded(views, views.expanded.size, 320., &Monospace);
    check_total_and_previous_case(&panel, "buds", 80, Some(76));
    assert_eq!(fs::read_to_string(blocked).unwrap(), "保留");
}

#[test]
fn edifier_case_memory_stays_with_the_device_id_across_reconnects_and_dense_rows() {
    let devices = Devices::configured(r#"device_options = [{id="first", name="通勤耳机"}]"#);
    devices.settled();
    devices.data(
        r#"s.rows = {{
        id="first", name="EDIFIER X5 Pro", kind="headphones", bluetooth=true, connected=true,
        battery=66, parts={left={battery=66},right={battery=77},case={battery=76}}
    }}"#,
    );
    let panel = || {
        devices.post("island.devices.battery", None);
        let snapshot = next_battery(&devices.host);
        let views = &snapshot.views;
        layout::expanded(views, views.expanded.size, 320., &Monospace)
    };
    check_part_readings(
        &panel(),
        "first",
        Some(66),
        [Some(66), Some(77), Some(76)],
        [false; 3],
    );
    devices.data(r#"
        s.rows[1].connected=false
        s.rows[2]={id="second",name="EDIFIER X5 Pro",kind="headphones",bluetooth=true,connected=true,
            battery=74,parts={left={battery=74},right={battery=86}}}
    "#);
    let check_second = |layout: &Layout| {
        check_part_readings(
            layout,
            "second",
            Some(74),
            [Some(74), Some(86), None],
            [false; 3],
        );
    };
    check_second(&panel());
    devices.data(
        r#"
        s.rows[1].connected=true
        s.rows[1].parts={left={battery=66}}
        for i=3,4 do s.rows[i]=row("other"..i,true,"mouse"); s.rows[i].battery=100 end
    "#,
    );
    let dense = panel();
    check_second(&dense);
    check_split_readings(
        &dense,
        "first",
        Some(66),
        [Some(66), None, Some(76)],
        [false; 3],
        true,
    );
}

#[test]
fn edifier_x5_pro_keeps_its_kind_and_custom_icon_when_part_readings_disappear() {
    let devices = Devices::configured(
        r#"device_options = [
          { id="buds", name="通勤", icon="keyboard" },
          { id="other", name="EDIFIER X5 Pro" },
        ]"#,
    );
    devices.data(
        r#"s.rows = {
          {id="buds", name="EDIFIER X5 Pro", kind="headphones", bluetooth=true, connected=true,
           battery=65, parts={left={battery=65},right={battery=80}}},
          {id="other", name="EDIFIER W820NB", kind="headphones", bluetooth=true, connected=true, battery=90}
        }"#,
    );
    let panel = || {
        devices.post("island.devices.battery", None);
        let snapshot = next_battery(&devices.host);
        let views = &snapshot.views;
        let expanded = layout::expanded(views, views.expanded.size, 1920., &Monospace);
        check_device_icon(&expanded, "buds", Some("\u{E765}"));
        check_device_icon(&expanded, "other", Some("Headphones"));
        for (key, expected) in [
            ("row:name:buds", "通勤"),
            ("row:kind:buds", "真无线耳机"),
            ("row:name:other", "EDIFIER X5 Pro"),
            ("row:kind:other", "头戴式耳机"),
        ] {
            let field = placed(&expanded, Slot::Bottom)
                .find(|p| p.id == NodeId::Stable(Identity::Key(key.into())))
                .unwrap();
            assert!(matches!(&field.paint, Paint::Text(t) if t.text.content.as_ref() == expected));
        }
        expanded
    };
    check_part_readings(
        &panel(),
        "buds",
        Some(65),
        [Some(65), Some(80), None],
        [false; 3],
    );
    devices.data("s.rows[1].parts=nil; s.rows[1].battery=70");
    check_text(
        &panel(),
        Slot::Bottom,
        "70%",
        TextStyle::Kpi,
        adaptive(Color::SEMANTIC_POSITIVE),
    );
}

#[test]
fn freeclip_parts_refresh_when_the_case_disappears_or_only_the_case_is_known() {
    let devices = Devices::new(Startup::WatchError);
    devices.settled();
    let session = devices
        .host
        .router()
        .open_preferences("devices")
        .unwrap()
        .unwrap();
    devices.data(
        r#"s.rows = {{
        id="clip", name="HUAWEI FreeClip 2", kind="headphones", bluetooth=true, connected=true,
        battery=96, parts={left={battery=99},right={battery=96},case={battery=69}}
    }}"#,
    );
    let check = |expected: &str, total, levels, case_charging: bool| {
        let commands = devices.battery_received();
        let HostCommand::Upsert(snapshot) = commands.iter().find(|c| battery_command(c)).unwrap()
        else {
            unreachable!()
        };
        let views = &snapshot.views;
        let expanded = layout::expanded(views, views.expanded.size, 1920., &Monospace);
        if let Some(parts) = levels {
            check_part_readings(
                &expanded,
                "clip",
                total,
                parts,
                [false, false, case_charging],
            );
        } else {
            check_text(
                &expanded,
                Slot::Bottom,
                "真无线耳机",
                TextStyle::Caption,
                Color::semantic(Role::Secondary),
            );
            check_text(
                &expanded,
                Slot::Bottom,
                &format!("{}%", total.unwrap()),
                TextStyle::Kpi,
                adaptive(Color::SEMANTIC_POSITIVE),
            );
        }
        let page = prefs::page(&session);
        let (items, _) = forms::collection(&page);
        assert!(items[0].subtitle.as_ref().unwrap().contains(expected));
        let compact = layout::compact(views, 320., CompactKind::Single, None, &Monospace);
        let minimal = layout::minimal(views, None, &Monospace);
        for layout in [&compact, &minimal, &expanded] {
            check_device_icon(layout, "clip", None);
        }
        if total.is_none() {
            assert!(
                !compact
                    .primitives
                    .iter()
                    .any(|p| matches!(&p.paint,Paint::Text(t) if t.text.content.contains('%')))
            );
        }
        assert!(alerts_only(commands).is_empty());
    };
    check(
        "左 99% · 右 96% · 盒 69%",
        Some(96),
        Some([Some(99), Some(96), Some(69)]),
        false,
    );
    devices.data("s.rows[1].parts.case=nil");
    check(
        "左 99% · 右 96%",
        Some(96),
        Some([Some(99), Some(96), None]),
        false,
    );
    devices.data("s.rows[1].battery=nil; s.rows[1].parts={case={battery=8,charging=true}}");
    check("盒 8% 充电", None, Some([None, None, Some(8)]), true);
    devices.data("s.rows[1].battery=86; s.rows[1].parts=nil");
    check("真无线耳机", Some(86), None, false);
}

#[test]
fn earbud_columns_distinguish_zero_from_missing_even_in_dense_rows() {
    let devices = Devices::new(Startup::WatchError);
    devices.settled();
    devices.data(
        r#"s.rows = {{
        id="clip", name="HUAWEI FreeClip 2", kind="headphones", connected=true,
        battery=95, parts={left={battery=95},case={battery=66}}
    }}"#,
    );
    for count in 1..=5 {
        if count > 1 {
            devices.data(&format!(
                r#"
                s.rows[1].parts.right={{battery=0, charging=true}}
                s.rows[1].charging=true
                s.rows[1].parts.case={{battery=18, charging=true}}
                s.rows[1].name=string.rep("HUAWEI FreeClip 2 ",4)
                s.rows[{count}]=row("other{count}",true,"mouse")
                s.rows[{count}].battery=100"#
            ));
        }
        let commands = devices.battery_received();
        let [HostCommand::Upsert(snapshot)] = &commands[..] else {
            panic!("设备快照缺失 {commands:?}")
        };
        let views = &snapshot.views;
        let levels = if count == 1 {
            [Some(95), None, Some(66)]
        } else {
            [Some(95), Some(0), Some(18)]
        };
        for width in [1920., 320.] {
            let layout = layout::expanded(views, views.expanded.size, width, &Monospace);
            check_part_readings(
                &layout,
                if count > 4 { "page:clip" } else { "clip" },
                Some(95),
                levels,
                [false, count > 1, count > 1],
            );
            // 分体列只显示在展开卡片内，顶部和侧边不能残留总环、读数或充电徽标。
            let anchor =
                layout::compact(views, 320., CompactKind::Single, Some(&layout), &Monospace);
            assert!(
                !anchor.has_elements(),
                "展开后残留总览 {count}: {:?}",
                anchor.primitives
            );
            assert!(!layout::minimal(views, Some(&layout), &Monospace).has_elements());
            if count == 1 {
                assert_eq!(
                    placed(&layout, Slot::Bottom)
                        .filter(|p| matches!(p.paint, Paint::Ring(_)))
                        .count(),
                    1
                );
            }
        }
        let compact = layout::compact(views, 320., CompactKind::Single, None, &Monospace);
        check_text(
            &compact,
            Slot::CompactLeading,
            "95%",
            if count > 2 {
                TextStyle::Caption
            } else {
                TextStyle::Label
            },
            adaptive(Color::SEMANTIC_POSITIVE),
        );
    }
    // 设备只报告整体在充电时，不可凭空为某一侧添加充电状态。
    devices.data(
        "s.rows={s.rows[1]}; s.rows[1].parts.right.charging=nil; s.rows[1].parts.case.charging=nil",
    );
    let commands = devices.battery_received();
    let [HostCommand::Upsert(snapshot)] = &commands[..] else {
        panic!("缺少充电状态更新")
    };
    let views = &snapshot.views;
    let layout = layout::expanded(views, views.expanded.size, 1920., &Monospace);
    check_part_readings(
        &layout,
        "clip",
        Some(95),
        [Some(95), Some(0), Some(18)],
        [false; 3],
    );
    assert!(bolt_rect(&layout, Slot::Bottom, "bolt:clip").is_some());
}

#[test]
fn gamesir_super_nova_keeps_charging_visible_without_a_percentage() {
    let devices = Devices::new(Startup::WatchError);
    devices.settled();
    let session = devices
        .host
        .router()
        .open_preferences("devices")
        .unwrap()
        .unwrap();
    devices.data(
        r#"s.rows = {{
        id = "usb:USB\\VID_3537&PID_103E\\PAD", name = "盖世小鸡 超新星",
        kind = "gamepad", connected = true, bluetooth = false, battery = 96,
    }}"#,
    );
    devices.post("island.devices.battery", None);
    assert!(devices.settled().iter().any(battery_command));
    devices.data("s.rows[1].battery = 10");
    devices.post("island.devices.battery", None);
    assert!(matches!(
        &alerts_only(devices.settled())[..],
        [HostCommand::Alert(_)]
    ));

    // 底座只报充电状态时，撤回预警并清除上次的百分比。
    devices.data("s.rows[1].battery = nil; s.rows[1].charging = true");
    devices.post("island.devices.battery", None);
    let commands = devices.settled();
    let HostCommand::Upsert(snapshot) = commands.iter().find(|c| battery_command(c)).unwrap()
    else {
        unreachable!()
    };
    let views = &snapshot.views;
    check_motion(&devices.host, snapshot);
    let compact = layout::compact(views, 320., CompactKind::Single, None, &Monospace);
    symbol(&compact, Slot::CompactLeading, "BatteryCharging");
    let expanded = layout::expanded(views, views.expanded.size, 1920., &Monospace);
    for view in [&compact, &expanded] {
        assert!(
            !view
                .primitives
                .iter()
                .any(|p| matches!(&p.paint, Paint::Text(t) if t.text.content.contains('%')))
        );
    }
    assert!(matches!(
        &alerts_only(commands)[..],
        [HostCommand::Dismiss(_)]
    ));
    let page = prefs::page(&session);
    let (items, _) = forms::collection(&page);
    assert_eq!(items[0].subtitle.as_deref(), Some("无线手柄 · 充电中"));

    devices.data("s.rows[1].battery = 82; s.rows[1].charging = false");
    devices.post("island.devices.battery", None);
    assert!(devices.settled().iter().any(battery_command));
    let page = prefs::page(&session);
    assert_eq!(
        forms::collection(&page).0[0].subtitle.as_deref(),
        Some("无线手柄 · 82%")
    );
}

#[test]
fn usb_receiver_hotplug_alerts_handle_single_and_multi_slot_receivers() {
    let id = r"usb:USB\VID_0B05&PID_1ACE\OMNI";
    let devices = Devices::configured(&format!(
        "device_options = [{{id='{id}#mouse', name='Desk', icon='camera'}}, {{id='{id}#kb', name='Keys'}}]"
    ));
    assert_eq!(devices.settled(), []);
    devices.data(&format!("s.id = [[{id}]]"));
    devices.data(
        r#"
        s.receiver = {id=s.id, name="ROG Omni 2.4G 接收器", kind="wireless", bluetooth=false}
        s.mouse = {
            id=s.id..'#mouse', name="ROG Harpe Ace", kind="mouse",
            bluetooth=false, connected=true, battery=75,
        }
        s.kb = {
            id=s.id..'#kb', name="ROG Azoth", kind="keyboard",
            bluetooth=false, connected=true, battery=92, charging=true,
        }
        "#,
    );
    let on = AlertId::new("devices", &format!("device:on:{id}"));
    let off = AlertId::new("devices", &format!("device:off:{id}"));
    let check_end = || {
        let end = HostCommand::End(ActivityId::new("devices", "battery"));
        assert_eq!(devices.battery_received(), [end]);
    };
    let check = |a: &AlertSnapshot, multi| {
        if multi {
            check_alert_identity(a, "ROG Omni 2.4G 接收器", "Bluetooth");
        } else {
            check_alert_identity(a, "Desk", "Video");
        }
    };
    // 只有唯一在线槽位可代表接收器；接入后增加第二槽也要清除先前的对应关系。
    for (multi, add_keyboard) in [(false, false), (true, false), (false, true)] {
        devices.data(if multi {
            "s.rows={s.mouse,s.kb}"
        } else {
            "s.rows={s.mouse}"
        });
        devices.changed("s.receiver.connected=true; s.events={s.receiver}");
        check(find_alert(&devices.settled(), on.clone(), Connected), multi);
        if add_keyboard {
            devices.data("s.rows[2]=s.kb");
        }
        let multi = multi || add_keyboard;
        devices.post("island.devices.battery", None);
        let s = next_battery(&devices.host);
        let panel = layout::expanded(&s.views, s.views.expanded.size, 1920., &Monospace);
        let has_title = |title: &str| {
            placed(&panel, Slot::Bottom)
                .any(|p| matches!(&p.paint, Paint::Text(t) if t.text.content.as_ref() == title))
        };
        assert!(has_title("Desk"));
        assert_eq!(has_title("Keys"), multi);

        // 单槽先收到空的电量快照，多槽先结算断开事件；两种时序都只结束一次活动。
        devices.data("s.rows={}");
        if !multi {
            check_end();
        }
        devices.changed("s.receiver.connected=false; s.events={s.receiver}");
        let commands = devices.settled();
        assert_eq!(commands.len(), 2, "{commands:?}");
        assert!(commands.contains(&HostCommand::Dismiss(on.clone())));
        check(find_alert(&commands, off.clone(), Disconnected), multi);
        if multi {
            check_end();
        }
    }
}

#[test]
fn refresh_settings_persist_and_manual_refresh_reads_devices() {
    let devices = Devices::new(Startup::Ready);
    devices.settled();
    devices.data("s.rows = {row('mouse', true)}; s.rows[1].battery = 60");
    devices.post("island.devices.battery", None);
    assert!(devices.settled().iter().any(battery_command));
    let session = devices
        .host
        .router()
        .open_preferences("devices")
        .unwrap()
        .unwrap();
    let page = prefs::page(&session);
    assert!(forms::rows(&page).iter().any(|node| matches!(
        node.content(),
        PrefsNode::ManagedSettingsSection { title: Some(title), keys: Some(keys) }
            if title == "电量显示" && keys == &["display_count", "show_numbers"]
    )));
    let text = format!("{page:?}");
    assert!(
        text.contains("auto_refresh")
            && text.contains("refresh_interval")
            && text.contains("monitor_case"),
        "{text}"
    );
    assert!(text.contains("立即刷新"), "{text}");

    let check_reading = |commands: Vec<HostCommand>, percent: &str, loading: bool| {
        let [HostCommand::Upsert(s)] = &commands[..] else {
            panic!("刷新应原位更新一次：{commands:?}");
        };
        let view = layout::expanded(&s.views, s.views.expanded.size, 1920., &Monospace);
        assert!(
            placed(&view, Slot::Bottom)
                .any(|p| matches!(&p.paint, Paint::Text(t) if t.text.content.as_ref() == percent))
        );
        assert!(
            placed(&view, Slot::Trailing).any(|p| matches!(&p.paint, Paint::Button(b)
            if b.accessible_name.as_deref() == Some("刷新设备电量") && b.loading == loading))
        );
        let page = prefs::page(&session);
        assert!(
            forms::collection(&page).0[0]
                .subtitle
                .as_ref()
                .unwrap()
                .contains(percent)
        );
        page
    };
    // 周期查询拿到不完整读数、手动查询拿到空列表，都不能结束常驻活动或提前告警。
    devices.data("s.rows = {row('mouse', true)}; s.rows[1].battery = 10; s.tick()");
    assert_eq!(devices.settled(), []);
    devices.data("s.rows = {}");
    let before = devices.trace().matches("list\n").count();
    forms::press(&session, &page, "立即刷新");
    check_reading(devices.settled(), "60%", true);
    assert!(devices.trace().matches("list\n").count() > before);
    assert!(devices.trace().contains("priority\nlist\n"));
    // 另一台设备的订阅通知只更新快照，不能让手动刷新提前完成。
    let pending = devices.trace().matches("list\n").count();
    devices.data("s.rows = {row('mouse', true)}; s.rows[1].battery = 59");
    devices.post("island.devices.parts", None);
    check_reading(devices.settled(), "59%", true);
    assert_eq!(devices.trace().matches("list\n").count(), pending);
    devices.data("s.rows = {row('mouse', true)}; s.rows[1].battery = 57");
    let page = check_reading(devices.battery_received(), "57%", false);

    // 采集回执读取失败也要恢复刷新按钮，不能丢掉最后一次有效读数。
    forms::press(&session, &page, "立即刷新");
    check_reading(devices.settled(), "57%", true);
    devices.data("s.rows = nil");
    check_reading(devices.battery_received(), "57%", false);
    devices.data("s.rows = {row('mouse', true)}; s.rows[1].battery = 57");

    let mut settings = devices.host.plugins()[0].settings.clone();
    settings.insert("auto_refresh".into(), false.into());
    settings.insert("refresh_interval".into(), 60.into());
    assert!(
        devices
            .host
            .send("devices", PluginEvent::Settings(settings.clone()))
    );
    devices.settled();
    assert_eq!(devices.trace().matches("every 30000").count(), 1);
    assert!(!devices.trace().contains("every 60000"));

    settings.insert("auto_refresh".into(), true.into());
    assert!(
        devices
            .host
            .send("devices", PluginEvent::Settings(settings))
    );
    devices.settled();
    let trace = devices.trace();
    assert_eq!(trace.matches("every 30000").count(), 1);
    assert_eq!(trace.matches("every 60000").count(), 1);
}
