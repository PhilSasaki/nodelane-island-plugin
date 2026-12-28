use super::{
    protocol::{Decoder, Protocol},
    *,
};
use crate::{apartment::Event, model::PartBattery};
use std::sync::Arc;

const CLASSIC: u64 = 0x1020_3040_5060;

fn sample() -> Device {
    let mut d = Device::new(
        "audio".into(),
        "EDIFIER X5 Pro".into(),
        Kind::Headphones,
        true,
        true,
    );
    d.battery = Some(100);
    d.classic_address = Some(CLASSIC);
    d
}

fn batch() -> Batch {
    Batch {
        stop: Event::new().unwrap(),
        deadline: Instant::now() + Duration::from_secs(6),
    }
}

fn replay(address: u64, _: &Batch) -> Probe {
    Probe::Finished(replay_parts(address))
}

fn replay_parts(address: u64) -> Option<DeviceParts> {
    let protocol = Protocol::advertised(&[16, 32, 48, 64, 80, 96, 2, 16], address)?;
    let mut decoder = Decoder::new(protocol);
    assert!(decoder.push(&[0xbb, 0xec, 0xf2, 0, 6, 0xa6]).is_none());
    decoder.push(&[0x9e, 0x99, 0xa5, 0xa6, 0xb4, 0x7b])
}

#[test]
fn only_connected_classic_x5_pro_can_query() {
    let mut devices = vec![sample(); 6];
    devices[0].bluetooth = false;
    devices[1].connected = false;
    devices[2].classic_address = None;
    devices[3].name = "Other X5 Pro".into();
    devices[4].kind = Kind::Phone;
    devices[5].classic_address = Some(0);
    let mut out = Overrides::default();
    let mut cache = Cache::default();
    cache.collect_with(
        &devices,
        &mut out,
        &batch(),
        Instant::now(),
        false,
        |_, _| panic!("不应发起查询"),
    );
    assert!(out.by_classic.is_empty());
    assert!(cache.0.is_empty());
}

#[test]
fn a_repaired_x5_never_inherits_the_old_containers_snapshot_or_cache() {
    let original = [sample()];
    let mut replacement = sample();
    replacement.id = "paired-again".into();
    let current = Arc::new(vec![replacement.clone()]);
    let mut cache = Cache::default();
    let now = Instant::now();
    let mut out = Overrides::default();
    cache.collect_with(&original, &mut out, &batch(), now, false, |_, _| {
        let mut parts = replay_parts(CLASSIC).unwrap();
        parts.case = Some(PartBattery {
            battery: 76,
            charging: None,
        });
        Probe::Finished(Some(parts))
    });
    assert_eq!(out.apply_snapshot(current.clone(), &original), current);
    let mut next = Overrides::default();
    let mut queried = false;
    cache.collect_with(&current, &mut next, &batch(), now, false, |_, _| {
        queried = true;
        Probe::NotReady
    });
    assert!(queried && next.by_classic.is_empty());
    cache.collect_with(
        &[sample(), replacement],
        &mut next,
        &batch(),
        now,
        true,
        |_, _| panic!("同一地址归属不明，不应发起查询"),
    );
    assert!(cache.0.is_empty() && next.by_classic.is_empty());
}

#[test]
fn bd01_case_reports_fit_the_scan_window_with_time_for_gatt() {
    let budget = Duration::from_secs(6) + EXTRA_BUDGET;
    // 两份报告均在第 10 ms 开始监听。以下为广播匹配和查询结束的原始时间戳。
    let started_at = 10;
    for (matched_at, finished_at, frame, left, right) in [
        (
            2819,
            5644,
            [
                0xbb, 0xec, 0xf2, 0, 6, 0xa6, 0xe1, 0xeb, 0xe9, 0xa7, 0xb4, 0x55,
            ],
            68,
            78,
        ),
        (
            1674,
            4592,
            [
                0xbb, 0xec, 0xf2, 0, 6, 0xa6, 0xe7, 0xe8, 0xe9, 0xa7, 0xb4, 0x58,
            ],
            66,
            77,
        ),
    ] {
        let available = budget - Duration::from_millis(1500);
        assert!(Duration::from_millis(matched_at - started_at) < scan_window(available).unwrap());
        assert!(Duration::from_millis(finished_at - matched_at) <= GATT_RESERVE);
        for split in 0..frame.len() {
            let mut decoder = Decoder::new(Protocol::V2Masked);
            assert_eq!(decoder.push(&frame[..split]), None);
            let parsed = decoder.push(&frame[split..]).unwrap();
            assert_eq!(parsed.left.unwrap().battery, left);
            assert_eq!(parsed.right.unwrap().battery, right);
            assert_eq!(parsed.case.unwrap().battery, 76);
            assert_eq!(reading(parsed).unwrap().battery, Some(left));
        }
    }
    assert_eq!(scan_window(budget), Some(Duration::from_secs(4)));
    assert_eq!(
        scan_window(Duration::from_millis(5900)),
        Some(Duration::from_millis(2900))
    );
    assert_eq!(scan_window(Duration::from_millis(3249)), None);
    assert_eq!(scan_window(Duration::ZERO), None);
}

#[test]
fn missing_an_advertisement_allows_recovery_on_the_next_regular_refresh() {
    let mut cache = Cache::default();
    let now = Instant::now();
    let devices = [sample()];
    let mut out = Overrides::default();
    cache.collect_with(&devices, &mut out, &batch(), now, false, |_, _| {
        Probe::NotReady
    });
    assert!(out.by_classic.is_empty());
    cache.collect_with(
        &devices,
        &mut out,
        &batch(),
        now + Duration::from_secs(5),
        false,
        |_, _| panic!("刷新过于频繁"),
    );
    cache.collect_with(
        &devices,
        &mut out,
        &batch(),
        now + Duration::from_secs(15),
        false,
        replay,
    );
    assert!(out.by_classic.contains_key(&CLASSIC));
    let mut stopped = batch();
    stopped.deadline = now + Duration::from_secs(7);
    stopped.stop.signal().unwrap();
    cache.collect_with(
        &devices,
        &mut Overrides::default(),
        &stopped,
        now + RETRY,
        false,
        |_, _| panic!("已取消的轮次不能继续扫描"),
    );
}

#[test]
fn bd01_report_overrides_the_windows_level_and_clears_on_failure() {
    // Windows 10 19045 实机回包。广播和身份使用模拟地址。
    let packet = [
        0xbb, 0xec, 0xf2, 0, 6, 0xa6, 0xef, 0xf3, 0xa5, 0xa6, 0xb4, 0x26,
    ];
    let mut device = sample();
    device.battery = Some(90);
    let base = Arc::new(vec![device]);
    let now = Instant::now();
    let mut cache = Cache::default();
    let mut out = Overrides::default();
    cache.collect_with(&base, &mut out, &batch(), now, false, |address, _| {
        let protocol = Protocol::advertised(&[16, 32, 48, 64, 80, 96, 2, 16], address).unwrap();
        assert_eq!(protocol.request(), &[0xaa, 0xec, 0xf2, 0, 0, 0x88]);
        Probe::Finished(Decoder::new(protocol).push(&packet))
    });
    let display = out.apply(base.clone());
    assert_eq!(display[0].battery, Some(74));
    let parts = display[0].parts.unwrap();
    assert_eq!(
        parts.left,
        Some(PartBattery {
            battery: 74,
            charging: None
        })
    );
    assert_eq!(
        parts.right,
        Some(PartBattery {
            battery: 86,
            charging: None
        })
    );
    assert_eq!(parts.case, None);
    let mut failed = Overrides::default();
    cache.collect_with(
        &base,
        &mut failed,
        &batch(),
        now + INTERVAL,
        false,
        |_, _| Probe::Finished(None),
    );
    assert_eq!(failed.apply(base.clone()), base);
}

#[test]
fn captured_state_merges_by_address_then_falls_back_and_recovers() {
    let mut other = sample();
    other.classic_address = Some(CLASSIC + 1);
    other.id = "other".into();
    let base = Arc::new(vec![sample(), other]);
    let now = Instant::now();
    let mut cache = Cache::default();
    let mut out = Overrides::default();
    cache.collect_with(&base, &mut out, &batch(), now, false, replay);
    let updated = out.apply(base.clone());
    let parts = updated[0].parts.unwrap();
    assert_eq!(parts.left.unwrap().battery, 59);
    assert_eq!(parts.right.unwrap().battery, 60);
    assert_eq!(parts.case, None);
    assert_eq!(updated[0].battery, Some(59));
    assert_eq!(updated[1], base[1]);

    let mut cached = Overrides::default();
    cache.collect_with(
        &base,
        &mut cached,
        &batch(),
        now + Duration::from_secs(30),
        false,
        |address, _| {
            // 另一副同名耳机首次失败，可单独重试；已成功的耳机继续复用读数。
            assert_eq!(address, CLASSIC + 1);
            Probe::Finished(None)
        },
    );
    assert_eq!(cached.apply(base.clone()), updated);
    let mut failed = Overrides::default();
    cache.collect_with(
        &base,
        &mut failed,
        &batch(),
        now + INTERVAL,
        false,
        |_, _| Probe::Finished(None),
    );
    assert_eq!(failed.apply(base.clone()), base);
    cache.collect_with(
        &base,
        &mut failed,
        &batch(),
        now + INTERVAL + Duration::from_secs(5),
        false,
        |_, _| panic!("没有退避"),
    );
    cache.collect_with(
        &base,
        &mut failed,
        &batch(),
        now + INTERVAL + RETRY,
        false,
        replay,
    );
    assert_eq!(failed.apply(base.clone()), updated);
}

#[test]
fn reconnect_and_manual_refresh_bypass_stale_positive_and_negative_entries() {
    let mut cache = Cache::default();
    let now = Instant::now();
    let base = Arc::new(vec![sample()]);
    let mut run = |seconds, priority, probe: fn(u64, &Batch) -> Probe| {
        let mut out = Overrides::default();
        cache.collect_with(
            &base,
            &mut out,
            &batch(),
            now + Duration::from_secs(seconds),
            priority,
            probe,
        );
        out.apply(base.clone())[0].parts
    };
    let captured = run(0, false, replay).unwrap();
    // 入仓和取出被合并为同一在线快照，上次连接的分耳不能当作本次成功。
    assert_eq!(run(1, true, |_, _| Probe::NotReady), None);
    assert_eq!(run(2, false, |_, _| panic!("常规刷新应退避")), None);
    assert_eq!(run(4, true, replay), Some(captured));
    // 手动开盒刷新即使仍在 60 秒读数缓存内也会查询，连续失败仍可人工重试。
    assert_eq!(run(5, true, |_, _| Probe::Finished(None)), None);
    // 出仓后的单次补采失败也不能阻止下一轮普通刷新。
    assert_eq!(run(8, true, |_, _| Probe::Finished(None)), None);
    assert_eq!(run(22, false, |_, _| panic!("过早重试")), None);
    assert_eq!(run(23, false, |_, _| Probe::Finished(None)), None);
    assert_eq!(run(50, false, |_, _| panic!("连续失败应退避")), None);
    assert_eq!(run(51, true, replay), Some(captured));
    assert_eq!(run(52, false, |_, _| panic!("成功应复用")), Some(captured));
}

#[test]
fn reconnect_clears_readings_and_abort_never_publishes_a_partial_result() {
    let mut cache = Cache::default();
    let mut device = sample();
    let now = Instant::now();
    let mut out = Overrides::default();
    cache.collect_with(&[device.clone()], &mut out, &batch(), now, false, replay);
    device.connected = false;
    cache.collect_with(
        &[device.clone()],
        &mut Overrides::default(),
        &batch(),
        now,
        false,
        replay,
    );
    assert!(cache.0.is_empty());
    device.connected = true;
    let mut out = Overrides::default();
    cache.collect_with(&[device], &mut out, &batch(), now, false, |a, b| {
        b.stop.signal().unwrap();
        replay(a, b)
    });
    assert!(cache.0.is_empty() && out.by_classic.is_empty());
}

#[test]
fn spending_the_shared_batch_does_not_block_the_next_attempt() {
    let mut cache = Cache::default();
    let now = Instant::now();
    let mut expired = batch();
    expired.deadline = now;
    let devices = [sample()];
    cache.collect_with(
        &devices,
        &mut Overrides::default(),
        &expired,
        now,
        false,
        |_, _| panic!("预算已耗尽"),
    );
    assert!(cache.0.is_empty());
    let mut out = Overrides::default();
    cache.collect_with(&devices, &mut out, &batch(), now, false, replay);
    assert!(out.by_classic.contains_key(&CLASSIC));
}

#[test]
fn case_alone_does_not_replace_the_system_level() {
    let base = Arc::new(vec![sample()]);
    let mut out = Overrides::default();
    Cache::default().collect_with(&base, &mut out, &batch(), Instant::now(), false, |_, _| {
        Probe::Finished(Some(DeviceParts {
            case: Some(PartBattery {
                battery: 1,
                charging: None,
            }),
            ..Default::default()
        }))
    });
    let updated = out.apply(base);
    assert_eq!(updated[0].battery, Some(100));
    assert_eq!(updated[0].parts.unwrap().case.unwrap().battery, 1);
}
