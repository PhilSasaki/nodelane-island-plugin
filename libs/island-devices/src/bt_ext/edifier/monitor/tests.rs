use super::*;
use crate::{
    bt_ext::edifier::protocol::{Decoder, Protocol},
    model::Kind,
};
use std::cell::Cell;

const ADDRESS: u64 = 0x102030405060;
const IN_CASE: [u8; 12] = [
    0xbb, 0xec, 0xf2, 0, 6, 0xa6, 0xe1, 0xeb, 0xe9, 0xa7, 0xb4, 0x55,
];
const OUTSIDE: [u8; 12] = [
    0xbb, 0xec, 0xf2, 0, 6, 0xa6, 0xef, 0xf3, 0xa5, 0xa6, 0xb4, 0x26,
];

fn capture(frame: &[u8]) -> DeviceParts {
    Decoder::new(Protocol::V2Masked).push(frame).unwrap()
}

fn headset() -> Device {
    let mut device = Device::new(
        "buds".into(),
        "EDIFIER X5 Pro".into(),
        Kind::Headphones,
        true,
        true,
    );
    device.classic_address = Some(ADDRESS);
    device
}

fn batch() -> Batch {
    Batch {
        stop: Event::new().unwrap(),
        deadline: Instant::now() + Duration::from_secs(5),
    }
}

fn notification(received: Callback) -> impl Fn(DeviceParts) {
    move |parts| {
        let flag = if parts.case.is_some() { 2 } else { 3 };
        received(
            Status {
                parts,
                peer: 3,
                flag: Some(flag),
            },
            Origin::Notification,
        );
    }
}

struct Simulated<'a> {
    disconnected: Cell<bool>,
    received: Callback,
    count: Cell<usize>,
    closed: &'a Cell<usize>,
}

impl Link for Simulated<'_> {
    fn lost(&self) -> bool {
        self.disconnected.get()
    }
    fn query(&self, _batch: &Batch) -> Option<DeviceParts> {
        let parts = match self.count.get() {
            0 => capture(&OUTSIDE),
            1 => capture(&IN_CASE),
            _ => return None,
        };
        self.count.set(self.count.get() + 1);
        (self.received)(
            Status {
                parts,
                peer: 3,
                flag: Some(if parts.case.is_some() { 2 } else { 3 }),
            },
            Origin::DuringQuery,
        );
        Some(parts)
    }

    fn close(self, _: &Batch) {
        self.closed.set(self.closed.get() + 1);
    }
}

fn setup(enabled: bool, closed: &Cell<usize>) -> Links<Simulated<'_>> {
    let mut links = Links {
        active: BTreeMap::new(),
        tails: BTreeMap::new(),
        enabled,
        receiver: Receiver {
            incoming: Arc::default(),
            wake: Event::new().unwrap(),
        },
    };
    let result = links.connect(ADDRESS, "buds", &batch(), |address, _, received| {
        assert_eq!(address, ADDRESS);
        Ok(Simulated {
            disconnected: Cell::new(false),
            received,
            count: Cell::new(0),
            closed,
        })
    });
    assert!(matches!(result, Probe::Finished(Some(parts)) if parts.case.is_none()));
    links
}

fn drain<T>(links: &Links<T>) -> Incoming {
    std::mem::take(&mut *links.receiver.incoming.lock().unwrap())
}

#[test]
fn idle_subscription_has_no_case_deadline_and_direct_push_needs_no_query() {
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    let mut cache = Cache::default();
    let mut out = Overrides::default();
    let base = [headset()];
    apply(links.drain(), &mut cache, &base, &mut out);
    assert!(links.next().is_none());
    let push = notification(links.active[&ADDRESS].link.received.clone());
    for i in 1..=3600 {
        if i % 60 == 0 {
            push(capture(&OUTSIDE));
        }
        assert_eq!(
            links.check(Instant::now() + Duration::from_secs(i), &batch()),
            None
        );
    }
    assert_eq!(links.active[&ADDRESS].link.count.get(), 1);
    push(capture(&IN_CASE));
    let (changed, mut cases) = apply(links.drain(), &mut cache, &base, &mut out);
    assert!(changed && links.next().is_none());
    assert_eq!(cases.take(), VecDeque::from([("buds".into(), 76)]));
    assert_eq!(links.active[&ADDRESS].link.count.get(), 1);
    assert_eq!(
        out.by_classic[&ADDRESS]
            .parts
            .unwrap()
            .case
            .unwrap()
            .battery,
        76
    );
}

fn hint() -> Status {
    // 模拟已上线但还没有任何百分比的通知。实机仅记录过有仓值的标志 2。
    let mut frame = IN_CASE;
    frame[6..9].fill(0xa5);
    frame[11] = frame[..11].iter().copied().fold(0u8, u8::wrapping_add);
    Decoder::new(Protocol::V2Masked)
        .push_status(&frame)
        .unwrap()
}

#[test]
fn status_only_edge_starts_one_immediate_read_without_publishing_empty_parts() {
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    links.drain();
    let report = links.active[&ADDRESS].link.received.clone();
    let before = Instant::now();
    report(hint(), Origin::Notification);
    let due = links.next().unwrap();
    assert!((before..=Instant::now()).contains(&due));
    assert!(links.drain().parts.is_empty());
    report(hint(), Origin::Notification);
    assert_eq!(links.next(), Some(due));
    assert!(links.check(due, &batch()).is_none());
    assert_eq!(links.active[&ADDRESS].link.count.get(), 2);
    assert_eq!(
        links.drain().cases.take(),
        VecDeque::from([("buds".into(), 76)])
    );
    assert!(links.next().is_none());
}

#[test]
fn pending_case_cancels_a_due_read_even_if_buds_follow_in_the_same_callback() {
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    let report = links.active[&ADDRESS].link.received.clone();
    let mut single = capture(&OUTSIDE);
    single.right = None;
    report(
        Status {
            parts: single,
            peer: 1,
            flag: Some(3),
        },
        Origin::Notification,
    );
    let due = links.next().unwrap();
    let push = notification(report);
    push(capture(&IN_CASE));
    push(capture(&OUTSIDE));
    assert!(links.check(due, &batch()).is_none());
    assert_eq!(links.active[&ADDRESS].link.count.get(), 1);
    assert_eq!(
        links.drain().cases.take(),
        VecDeque::from([("buds".into(), 76)])
    );
    assert!(links.next().is_none());
}

#[test]
fn ble_loss_cancels_a_scheduled_read_and_only_keeps_late_case_data() {
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    let link = &links.active[&ADDRESS].link;
    let report = link.received.clone();
    report(hint(), Origin::Notification);
    assert!(links.next().is_some());
    link.disconnected.set(true);
    assert_eq!(links.check(Instant::now(), &batch()), Some(ADDRESS));
    assert!(links.active.is_empty());
    assert_eq!(links.tails[&ADDRESS]._link.count.get(), 1);
    notification(report)(capture(&IN_CASE));
    let mut late = links.drain();
    assert!(late.parts.is_empty());
    assert_eq!(late.cases.take(), VecDeque::from([("buds".into(), 76)]));
    assert_eq!(links.check(links.next().unwrap(), &batch()), None);
    assert!(links.next().is_none());
    assert_eq!(closed.get(), 0);
}

#[test]
fn an_unanswered_event_query_enters_passive_mode_without_more_writes() {
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    let link = &links.active[&ADDRESS].link;
    link.count.set(2);
    (link.received)(hint(), Origin::Notification);
    assert_eq!(links.check(Instant::now(), &batch()), Some(ADDRESS));
    assert!(links.active.is_empty() && links.tails.contains_key(&ADDRESS));
    assert!(links.check(links.next().unwrap(), &batch()).is_none());
    assert!(links.next().is_none());
}

#[test]
fn failed_subscription_can_save_a_case_but_cannot_publish_live_earbuds() {
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    links.drain();
    let mut stale = None;
    let failed = links.connect(ADDRESS + 1, "second", &batch(), |_, _, received| {
        notification(received.clone())(capture(&IN_CASE));
        stale = Some(received);
        Err(Probe::NotReady)
    });
    assert!(matches!(failed, Probe::NotReady));
    notification(stale.unwrap())(capture(&OUTSIDE));
    let mut pending = links.drain();
    assert!(pending.parts.is_empty());
    assert_eq!(
        pending.cases.take(),
        VecDeque::from([("second".into(), 76)])
    );
    assert!(links.next().is_none());
}

#[test]
fn full_refresh_and_ble_loss_drop_the_same_cached_read_even_when_disabling() {
    for enabled in [false, true] {
        let closed = Cell::new(0);
        let mut links = setup(true, &closed);
        let mut cache = Cache::default();
        let mut out = Overrides::default();
        let base = [headset()];
        apply(links.drain(), &mut cache, &base, &mut out);
        assert!(cache.0[&ADDRESS].value.is_some());
        let link = &links.active[&ADDRESS].link;
        notification(link.received.clone())(capture(&IN_CASE));
        link.disconnected.set(true);
        links.invalidate_lost(&mut cache);
        links.reconcile(&base, enabled, &batch());
        assert!(links.active.is_empty());
        assert_eq!(links.tails.contains_key(&ADDRESS), enabled);
        let mut refreshed = Overrides::default();
        cache.collect_with(
            &base,
            &mut refreshed,
            &batch(),
            Instant::now(),
            false,
            |_, _| panic!("lost link"),
        );
        let (_, mut pending) = apply(links.drain(), &mut cache, &base, &mut refreshed);
        assert!(refreshed.by_classic.is_empty());
        assert_eq!(pending.take(), VecDeque::from([("buds".into(), 76)]));
        assert_eq!(closed.get(), 0);
    }
}

#[test]
fn a_second_headsets_hint_does_not_query_the_first() {
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    let other = ADDRESS + 1;
    let result = links.connect(other, "other", &batch(), |_, _, received| {
        Ok(Simulated {
            disconnected: Cell::new(false),
            received,
            count: Cell::new(0),
            closed: &closed,
        })
    });
    assert!(matches!(result, Probe::Finished(Some(_))));
    links.drain();
    (links.active[&other].link.received)(hint(), Origin::Notification);
    links.check(Instant::now(), &batch());
    assert_eq!(links.active[&ADDRESS].link.count.get(), 1);
    assert_eq!(links.active[&other].link.count.get(), 2);
    assert_eq!(
        links.drain().cases.take(),
        VecDeque::from([("other".into(), 76)])
    );
    assert!(links.next().is_none());
}

#[test]
fn disconnect_before_notification_keeps_only_the_last_valid_case_until_expiry() {
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    let push = notification(links.active[&ADDRESS].link.received.clone());
    let mut offline = headset();
    offline.connected = false;
    let start = Instant::now();
    links.reconcile(&[offline], true, &batch());
    assert!(links.active.is_empty());
    let end = links.next().unwrap();
    assert!((start..=Instant::now()).contains(&(end - Duration::from_millis(1500))));
    // 连续离线快照不延长等待时间，尚未取走的分耳数据也已作废。
    links.reconcile(&[], true, &batch());
    assert_eq!(links.next(), Some(end));
    assert!(drain(&links).parts.is_empty());
    push(capture(&OUTSIDE));
    assert!(drain(&links).parts.is_empty());
    let mut frame = capture(&IN_CASE);
    push(frame);
    frame.case.as_mut().unwrap().battery = 75;
    push(frame);
    frame.case.as_mut().unwrap().battery = 0;
    push(frame);
    push(capture(&OUTSIDE));
    assert_eq!(links.check(end - Duration::from_millis(1), &batch()), None);
    let pending = drain(&links);
    assert!(pending.parts.is_empty());
    // 即使系统快照还滞留在已连接状态，也不能恢复分耳缓存。
    let mut out = Overrides::default();
    let mut cache = Cache::default();
    let (changed, mut cases) = apply(pending, &mut cache, &[headset()], &mut out);
    assert!(changed && cache.0.is_empty() && out.by_classic.is_empty());
    assert_eq!(cases.take(), VecDeque::from([("buds".into(), 75)]));
    assert_eq!(links.check(end, &batch()), None);
    assert!(links.next().is_none());
    push(capture(&IN_CASE));
    let mut pending = drain(&links);
    assert!(pending.parts.is_empty() && pending.cases.take().is_empty());
    assert_eq!(closed.get(), 0);
}

#[test]
fn lingering_audio_endpoint_does_not_cancel_the_classic_disconnect_window() {
    use crate::model::{Endpoint, Inventory, Source};
    let mut inventory = Inventory::default();
    let classic = (
        Source::Paired,
        "Bluetooth#Bluetooth00:01:02:03:04:05-10:20:30:40:50:60".into(),
    );
    let buds = |connected| {
        Some(Endpoint {
            physical_id: "buds".into(),
            name: "EDIFIER X5 Pro".into(),
            kind: Kind::Headphones,
            connected,
            battery: None,
        })
    };
    inventory.change((Source::Render, "audio".into()), buds(true), |_| {});
    inventory.change(classic.clone(), buds(true), |_| {});
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    links.reconcile(&inventory.online(), true, &batch());
    let push = notification(links.active[&ADDRESS].link.received.clone());
    inventory.change(classic.clone(), buds(false), |_| {});
    let audio = inventory.online();
    assert!(audio[0].connected && audio[0].classic_address.is_none());
    links.reconcile(&audio, true, &batch());
    let end = links.next().unwrap();
    links.reconcile(&audio, true, &batch());
    assert!(links.active.is_empty() && links.next() == Some(end));
    push(capture(&IN_CASE));
    let mut pending = drain(&links);
    assert!(pending.parts.is_empty());
    assert_eq!(pending.cases.take(), VecDeque::from([("buds".into(), 76)]));
    inventory.change(classic, buds(true), |_| {});
    links.reconcile(&inventory.online(), true, &batch());
    assert!(links.next().is_none());
    push(capture(&IN_CASE));
    assert!(drain(&links).cases.0.is_empty());
    assert_eq!(closed.get(), 0);
}

#[test]
fn reconnect_by_address_or_id_rejects_the_previous_subscriptions_late_notifications() {
    for (id, address) in [("buds", ADDRESS), ("other", ADDRESS), ("buds", ADDRESS + 1)] {
        let closed = Cell::new(0);
        let mut links = setup(true, &closed);
        let old = notification(links.active[&ADDRESS].link.received.clone());
        links.reconcile(&[], true, &batch());
        let mut device = headset();
        device.id = id.into();
        device.classic_address = Some(address);
        links.reconcile(&[device], true, &batch());
        assert!(links.next().is_none());
        let result = links.connect(address, id, &batch(), |_, _, received| {
            old(capture(&IN_CASE));
            Ok(Simulated {
                disconnected: Cell::new(false),
                received,
                count: Cell::new(0),
                closed: &closed,
            })
        });
        assert!(matches!(result, Probe::Finished(Some(_))));
        let mut fresh = capture(&IN_CASE);
        fresh.case.as_mut().unwrap().battery = 70;
        notification(links.active[&address].link.received.clone())(fresh);
        old(capture(&IN_CASE));
        let mut pending = drain(&links);
        assert_eq!(
            pending.parts,
            BTreeMap::from([(address, (id.into(), fresh))])
        );
        assert_eq!(pending.cases.take(), VecDeque::from([(id.into(), 70)]));
        assert_eq!(closed.get(), 0);
    }
}

#[test]
fn disabling_stopping_or_unloading_drops_the_passive_receiver_without_remote_cleanup() {
    for reason in ["disable", "cancel", "unload"] {
        let closed = Cell::new(0);
        let mut links = setup(true, &closed);
        let push = notification(links.active[&ADDRESS].link.received.clone());
        let receiver = links.receiver.clone();
        links.reconcile(&[], true, &batch());
        assert!(links.next().is_some());
        match reason {
            "disable" => {
                links.reconcile(&[], false, &batch());
                links.reconcile(&[], true, &batch());
                assert!(links.next().is_none());
            }
            "cancel" => {
                let cancelled = batch();
                cancelled.stop.signal().unwrap();
                assert_eq!(links.check(Instant::now(), &cancelled), None);
                assert!(links.next().is_none());
            }
            _ => drop(links),
        }
        push(capture(&IN_CASE));
        let pending = receiver.incoming.lock().unwrap();
        assert!(pending.parts.is_empty() && pending.cases.0.is_empty());
        assert_eq!(closed.get(), 0);
    }
}

#[test]
fn failed_reuse_does_not_rescan_or_write_before_a_new_snapshot() {
    fn no_scan<'a>(_: u64, _: &Batch, _: Callback) -> Result<Simulated<'a>, Probe> {
        panic!("unexpected scan")
    }
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    let reply = links.connect(ADDRESS, "buds", &batch(), no_scan);
    assert!(matches!(reply, Probe::Finished(Some(parts)) if parts.case.is_some()));
    assert!(links.next().is_none());
    let push = notification(links.active[&ADDRESS].link.received.clone());
    drain(&links);
    for _ in 0..2 {
        assert!(matches!(
            links.connect(ADDRESS, "buds", &batch(), no_scan),
            Probe::NotReady
        ));
    }
    assert!(links.active.is_empty());
    push(capture(&IN_CASE));
    let mut pending = drain(&links);
    assert!(pending.parts.is_empty());
    assert_eq!(pending.cases.take(), VecDeque::from([("buds".into(), 76)]));
    assert_eq!(closed.get(), 0);
}

#[test]
fn first_query_can_lose_the_connection_just_before_the_case_notification() {
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    links.reconcile(&[], true, &batch());
    links.reconcile(&[headset()], true, &batch());
    let mut late = None;
    let reply = links.connect(ADDRESS, "buds", &batch(), |_, _, received| {
        late = Some(received.clone());
        Ok(Simulated {
            disconnected: Cell::new(false),
            received,
            count: Cell::new(2),
            closed: &closed,
        })
    });
    assert!(matches!(reply, Probe::Finished(None)));
    assert!(links.active.is_empty() && links.next().is_some());
    notification(late.unwrap())(capture(&IN_CASE));
    let mut pending = drain(&links);
    assert!(pending.parts.is_empty());
    assert_eq!(pending.cases.take(), VecDeque::from([("buds".into(), 76)]));
    assert_eq!(closed.get(), 0);
}

#[test]
fn case_push_survives_removal_coalescing_and_disconnected_snapshot() {
    let closed = Cell::new(0);
    let links = setup(true, &closed);
    let mut cache = Cache::default();
    let mut out = Overrides::default();
    let base = [headset()];
    apply(drain(&links), &mut cache, &base, &mut out);
    let push = notification(links.active[&ADDRESS].link.received.clone());
    push(capture(&IN_CASE));
    push(capture(&OUTSIDE));
    let (changed, mut cases) = apply(drain(&links), &mut cache, &base, &mut out);
    assert!(changed && out.by_classic[&ADDRESS].parts.unwrap().case.is_none());
    assert_eq!(cases.take().pop_front(), Some(("buds".into(), 76)));
    push(capture(&IN_CASE));
    let mut offline = Overrides::default();
    let (changed, mut cases) = apply(drain(&links), &mut cache, &[], &mut offline);
    assert!(changed && offline.by_classic.is_empty());
    assert_eq!(cases.take().pop_front(), Some(("buds".into(), 76)));
    assert_eq!(links.active[&ADDRESS].link.count.get(), 1);
}

#[test]
fn disabling_keeps_the_last_verified_case_in_both_the_snapshot_and_history() {
    let closed = Cell::new(0);
    let mut links = setup(true, &closed);
    let mut cache = Cache::default();
    let mut out = Overrides::default();
    let base = [headset()];
    let push = notification(links.active[&ADDRESS].link.received.clone());
    let mut stale = capture(&IN_CASE);
    stale.case.as_mut().unwrap().battery = 80;
    push(stale);
    apply(links.drain(), &mut cache, &base, &mut out);
    push(capture(&IN_CASE));
    links.reconcile(&base, false, &batch());
    push(stale);
    let (changed, mut cases) = apply(links.drain(), &mut cache, &base, &mut out);
    assert!(changed && links.next().is_none());
    assert_eq!(closed.get(), 1);
    assert_eq!(out.by_classic[&ADDRESS].parts, Some(capture(&IN_CASE)));
    assert_eq!(
        cache.0[&ADDRESS].value.as_ref(),
        out.by_classic.get(&ADDRESS)
    );
    assert_eq!(cases.take(), VecDeque::from([("buds".into(), 76)]));
}

#[test]
fn unchanging_notifications_do_not_republish_and_disabling_or_unpairing_stops_checks() {
    let closed = Cell::new(0);
    let inactive = setup(false, &closed);
    assert!(inactive.next().is_none());
    assert_eq!(closed.get(), 1);
    let mut links = setup(true, &closed);
    let mut cache = Cache::default();
    let mut out = Overrides::default();
    let base = [headset()];
    apply(drain(&links), &mut cache, &base, &mut out);
    notification(links.active[&ADDRESS].link.received.clone())(capture(&OUTSIDE));
    assert!(!apply(drain(&links), &mut cache, &base, &mut out).0);
    let cancelled = batch();
    cancelled.stop.signal().unwrap();
    assert!(links.check(Instant::now(), &cancelled).is_none());
    assert!(links.next().is_none());
    assert_eq!(closed.get(), 1);
    let mut links = setup(true, &closed);
    links.reconcile(&base, false, &batch());
    assert!(links.next().is_none());
    assert_eq!(closed.get(), 2);
    let mut links = setup(true, &closed);
    let mut other = headset();
    other.id = "different".into();
    links.reconcile(&[other], true, &batch());
    assert!(links.next().is_none());
    assert_eq!(closed.get(), 2);
}

#[test]
fn undelivered_cases_are_bounded_and_keep_the_last_valid_value_per_id() {
    let mut pending = Cases::default();
    for i in 0..50 {
        pending.remember(&i.to_string(), 76);
    }
    let mut later = Cases::default();
    later.remember("42", 75);
    later.remember("42", 0);
    later.remember("42", 101);
    pending.merge(later);
    let rows = pending.take();
    assert_eq!(rows.len(), 32);
    assert_eq!(rows.back(), Some(&("42".into(), 75)));
    assert!(!rows.iter().any(|(id, _)| id == "0"));
}
