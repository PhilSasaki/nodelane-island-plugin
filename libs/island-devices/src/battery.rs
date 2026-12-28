//! Bluetooth battery percentages from Windows PnP device properties.
//!
//! Windows Settings reads `{104EA319-6EE2-4701-BD47-8DDBF425BBE5}, 2` from
//! present `BTHENUM` / `BTHLE` device nodes. WinRT AEP queries usually do not
//! expose this property (headphones return nil), so merge it into the cached
//! snapshot by container ID first and device address second.

use std::{
    collections::BTreeMap,
    mem::size_of,
    sync::{Arc, Mutex, Weak, mpsc},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA,
                SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
                SetupDiGetDeviceInstanceIdW, SetupDiGetDevicePropertyW,
            },
            Properties::{
                DEVPKEY_Device_ContainerId, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID,
                DEVPROP_TYPE_INT32, DEVPROP_TYPE_INT64, DEVPROP_TYPE_UINT16, DEVPROP_TYPE_UINT32,
                DEVPROP_TYPE_UINT64, DEVPROPTYPE,
            },
        },
        Foundation::{DEVPROPKEY, E_UNEXPECTED, ERROR_NO_MORE_ITEMS, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{INFINITE, WaitForMultipleObjects, WaitForSingleObject},
    },
    core::{GUID, HRESULT, PCWSTR},
};

use crate::{
    Host,
    apartment::{Event, Mta, Worker, dispatch_until},
    bt_ext,
    discovery::{self, CLOSE_TIMEOUT, timeout},
    model::Device,
    usb,
};

const BLUETOOTH_BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
    pid: 2,
};

const PREFIXES: [&str; 3] = ["BTHENUM\\", "BTHLE\\", "BTHLEDEVICE\\"];

#[derive(Default)]
pub(crate) struct Batteries {
    by_container: BTreeMap<String, u8>,
    by_mac: BTreeMap<String, u8>,
}

impl Batteries {
    fn insert(&mut self, container: Option<String>, mac: Option<String>, percent: u8) {
        fn keep(map: &mut BTreeMap<String, u8>, key: String, percent: u8) {
            // Multiple service nodes can expose the same peripheral. Keep the
            // lowest reading so a low-battery warning is never hidden.
            map.entry(key.to_ascii_uppercase())
                .and_modify(|value| *value = (*value).min(percent))
                .or_insert(percent);
        }
        if let Some(key) = container {
            keep(&mut self.by_container, key, percent);
        }
        if let Some(key) = mac {
            keep(&mut self.by_mac, key, percent);
        }
    }

    fn for_device(&self, device: &Device) -> Option<u8> {
        self.by_container
            .get(&device.id.to_ascii_uppercase())
            .copied()
            .or_else(|| {
                device
                    .macs
                    .iter()
                    .filter_map(|mac| self.by_mac.get(mac))
                    .min()
                    .copied()
            })
    }
}

fn guid_text(guid: GUID) -> String {
    format!("{guid:?}").to_ascii_uppercase()
}

fn mac_from_hex(bytes: &[u8]) -> Option<String> {
    (bytes.len() == 12 && bytes.iter().all(|b| b.is_ascii_hexdigit()))
        .then(|| String::from_utf8_lossy(bytes).to_ascii_uppercase())
}

fn boundary_mac(bytes: &[u8], start: usize) -> Option<String> {
    let end = start.checked_add(12)?;
    let slice = bytes.get(start..end)?;
    if !slice.iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if start > 0 && bytes[start - 1].is_ascii_hexdigit() {
        return None;
    }
    if bytes.get(end).is_some_and(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    mac_from_hex(slice)
}

fn mac_from_instance(instance: &str) -> Option<String> {
    let upper = instance.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    for marker in ["DEV_", "DEVICE_"] {
        if let Some(pos) = upper.find(marker)
            && let Some(mac) = boundary_mac(bytes, pos + marker.len())
        {
            return Some(mac);
        }
    }
    if let Some(pos) = upper.rfind("_C")
        && pos >= 12
        && let Some(mac) = boundary_mac(bytes, pos - 12)
    {
        return Some(mac);
    }
    None
}

/// `Bluetooth#Bluetooth<adapter>-<device>` and `BluetoothLE#BluetoothLE...`
/// endpoint IDs end with the device address.
pub(crate) fn endpoint_mac(id: &str) -> Option<String> {
    if !(id.starts_with("Bluetooth#Bluetooth") || id.starts_with("BluetoothLE#BluetoothLE")) {
        return None;
    }
    let tail = id.rsplit('-').next()?;
    if !tail.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') {
        return None;
    }
    let hex: Vec<u8> = tail.bytes().filter(|b| *b != b':').collect();
    mac_from_hex(&hex)
}

fn percent(ty: DEVPROPTYPE, bytes: &[u8]) -> Option<u8> {
    fn array<const N: usize>(data: &[u8]) -> Option<[u8; N]> {
        data.get(..N)?.try_into().ok()
    }
    let value: i64 = if ty == DEVPROP_TYPE_BYTE {
        *bytes.first()? as i64
    } else if ty == DEVPROP_TYPE_UINT16 {
        u16::from_le_bytes(array::<2>(bytes)?) as i64
    } else if ty == DEVPROP_TYPE_UINT32 {
        u32::from_le_bytes(array::<4>(bytes)?) as i64
    } else if ty == DEVPROP_TYPE_INT32 {
        i32::from_le_bytes(array::<4>(bytes)?) as i64
    } else if ty == DEVPROP_TYPE_UINT64 {
        u64::from_le_bytes(array::<8>(bytes)?).try_into().ok()?
    } else if ty == DEVPROP_TYPE_INT64 {
        i64::from_le_bytes(array::<8>(bytes)?)
    } else {
        return None;
    };
    (0..=100).contains(&value).then_some(value as u8)
}

fn read_guid(bytes: &[u8]) -> Option<GUID> {
    let data: [u8; 16] = bytes.get(..16)?.try_into().ok()?;
    Some(GUID::from_values(
        u32::from_le_bytes(data[0..4].try_into().ok()?),
        u16::from_le_bytes(data[4..6].try_into().ok()?),
        u16::from_le_bytes(data[6..8].try_into().ok()?),
        data[8..16].try_into().ok()?,
    ))
}

fn property(
    set: HDEVINFO,
    info: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
    buf: &mut [u8],
) -> Option<(DEVPROPTYPE, usize)> {
    let mut ty = DEVPROPTYPE::default();
    let mut required = 0u32;
    // SAFETY: set and info come from the active enumeration; buf stays live for this call.
    unsafe {
        SetupDiGetDevicePropertyW(set, info, key, &mut ty, Some(buf), Some(&mut required), 0)
    }
    .ok()?;
    let len = required as usize;
    (len <= buf.len()).then_some((ty, len))
}

struct DeviceSet(HDEVINFO);

impl Drop for DeviceSet {
    fn drop(&mut self) {
        // SAFETY: Handle was returned by SetupDiGetClassDevsW and is destroyed once here.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn scan(batch: &Batch) -> Option<Batteries> {
    // SAFETY: Enumerates present PnP nodes only; the returned set is owned by DeviceSet.
    let set = unsafe {
        SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_ALLCLASSES | DIGCF_PRESENT)
    }
    .ok()?;
    if set.is_invalid() {
        return None;
    }
    let set = DeviceSet(set);
    let mut batteries = Batteries::default();
    let mut index = 0u32;
    loop {
        batch.remaining()?;
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: The set handle is live and info has cbSize initialized.
        match unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut info) } {
            Ok(()) => {}
            Err(error) if error.code() == HRESULT::from_win32(ERROR_NO_MORE_ITEMS.0) => break,
            Err(_) => return None,
        }
        index += 1;
        let mut id = [0u16; 260];
        let mut required = 0u32;
        // SAFETY: The buffer is writable and sized in UTF-16 code units by the API.
        if unsafe { SetupDiGetDeviceInstanceIdW(set.0, &info, Some(&mut id), Some(&mut required)) }
            .is_err()
        {
            continue;
        }
        let instance = String::from_utf16_lossy(&id);
        let instance = instance
            .split('\0')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if !PREFIXES.iter().any(|prefix| instance.starts_with(prefix)) {
            continue;
        }
        let mut buf = [0u8; 128];
        let Some((ty, len)) = property(set.0, &info, &BLUETOOTH_BATTERY, &mut buf) else {
            continue;
        };
        let Some(percent) = percent(ty, &buf[..len]) else {
            continue;
        };
        let mut guid_buf = [0u8; 32];
        let container = property(set.0, &info, &DEVPKEY_Device_ContainerId, &mut guid_buf)
            .filter(|(kind, _)| *kind == DEVPROP_TYPE_GUID)
            .and_then(|(_, len)| read_guid(&guid_buf[..len]))
            .map(guid_text);
        let mac = mac_from_instance(&instance);
        if container.is_none() && mac.is_none() {
            continue;
        }
        batteries.insert(container, mac, percent);
    }
    Some(batteries)
}

fn apply(base: Arc<Vec<Device>>, batteries: &Batteries) -> Arc<Vec<Device>> {
    let mut updated: Option<Vec<Device>> = None;
    for (index, device) in base.iter().enumerate() {
        let Some(charge) = batteries.for_device(device) else {
            continue;
        };
        if device.battery == Some(charge) {
            continue;
        }
        let list = updated.get_or_insert_with(|| base.as_ref().clone());
        list[index].battery = Some(charge);
    }
    updated.map(Arc::new).unwrap_or(base)
}

// USB 和常规蓝牙共用基础预算。末尾 X5 Pro 的短时广播探测另有受限余量。
const BUDGET: Duration = Duration::from_secs(6);

pub(crate) struct Batch {
    pub stop: Event,
    pub deadline: Instant,
}

impl Batch {
    pub fn stopped(&self) -> bool {
        // SAFETY: stop 在整轮采集期间持有事件。
        unsafe { WaitForSingleObject(self.stop.handle(), 0) != WAIT_TIMEOUT }
    }

    pub fn remaining(&self) -> Option<Duration> {
        if self.stopped() {
            return None;
        }
        self.deadline.checked_duration_since(Instant::now())
    }

    /// Cancellable delay that wakes immediately if `stop` is signaled or `deadline` expires.
    pub fn sleep(&self, duration: Duration) -> bool {
        let Some(remaining) = self.remaining() else {
            return false;
        };
        let wait = remaining.min(duration);
        let ms = wait.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        // SAFETY: `self.stop` remains valid for the duration of the wait.
        let waited = unsafe { WaitForSingleObject(self.stop.handle(), ms) == WAIT_TIMEOUT };
        waited && self.remaining().is_some()
    }
}

#[derive(Clone, Default)]
struct Readings {
    base: Arc<Vec<Device>>,
    bluetooth: Arc<Batteries>,
    bt_overrides: Arc<bt_ext::Overrides>,
    usb_snapshot: Arc<usb::UsbSnapshot>,
}

#[derive(Default)]
struct Published {
    last: Readings,
    cases: bt_ext::edifier::Cases,
}

struct Refresh {
    snapshot: Option<Arc<Vec<Device>>>,
    priority: bool,
    monitor_case: bool,
}

struct Requests {
    wake: Event,
    pending: Weak<Mutex<Option<Refresh>>>,
}

struct Work {
    wake: Event,
    pending: Arc<Mutex<Option<Refresh>>>,
}

impl Requests {
    fn channel() -> windows::core::Result<(Self, Work)> {
        let wake = Event::new()?;
        let pending = Arc::new(Mutex::new(None));
        Ok((
            Self {
                wake: wake.clone(),
                pending: Arc::downgrade(&pending),
            },
            Work { wake, pending },
        ))
    }

    fn submit(
        &self,
        snapshot: Option<Arc<Vec<Device>>>,
        priority: bool,
        monitor_case: bool,
    ) -> windows::core::Result<()> {
        let slot = self.pending.upgrade().ok_or(E_UNEXPECTED)?;
        let mut pending = slot.lock().expect("battery refresh lock");
        // 周期刷新不能抵消手动刷新，监听开关则必须服从最后一次设置。
        let priority = priority || pending.as_ref().is_some_and(|r| r.priority);
        *pending = Some(Refresh {
            snapshot,
            priority,
            monitor_case,
        });
        self.wake.signal()
    }
}

impl Work {
    fn take(&self) -> Option<Refresh> {
        let mut pending = self.pending.lock().expect("battery refresh lock");
        // 同锁下复位，避免把并发提交的唤醒信号清掉。GATT 事件也由本 STA 派发。
        let _ = self.wake.reset();
        pending.take()
    }

    fn wait(&self, exit: &Event, next: Option<Instant>, listening: bool) -> bool {
        let handles = [exit.handle(), self.wake.handle()];
        if let Some(due) = next {
            let left = due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            let ms = left
                .as_millis()
                .saturating_add(1)
                .min(u128::from(u32::MAX - 1)) as u32;
            match dispatch_until(&handles, ms) {
                Ok(i) => i == 1,
                Err(e) => {
                    e.code() == windows::Win32::Foundation::RPC_S_CALLPENDING
                        || Instant::now() >= due
                }
            }
        } else if listening {
            // 即使没有补查计划，GATT 通知仍需派发到订阅所在的 STA。
            matches!(dispatch_until(&handles, INFINITE), Ok(1))
        } else {
            // SAFETY: 两个手动复位事件在整个等待期间由调用方持有。
            unsafe { WaitForMultipleObjects(&handles, false, INFINITE).0 == WAIT_OBJECT_0.0 + 1 }
        }
    }
}

pub(crate) struct Reader {
    requests: Requests,
    published: Arc<Mutex<Published>>,
    receipts: mpsc::Receiver<()>,
    stop: Event,
    worker: Worker,
    host: Option<Host>,
}

impl Reader {
    pub fn start(mta: Option<Arc<Mta>>, host: Option<Host>) -> windows::core::Result<Self> {
        let stop = Event::new()?;
        let exit = stop.clone();
        let (requests, work) = Requests::channel()?;
        let (send, receipts) = mpsc::sync_channel(1);
        let published = Arc::new(Mutex::new(Published::default()));
        let shared = published.clone();
        let worker = Worker::spawn(mta, move |initialized| {
            let mut usb_cache = usb::Cache::default();
            let mut airpods_monitor = bt_ext::airpods::Monitor::new();
            let mut gatt_cache = bt_ext::bas_gatt::Cache::new();
            let mut huawei_cache = bt_ext::huawei::Cache::default();
            let mut edifier = bt_ext::edifier::Monitor::new(work.wake.clone());
            let mut state = Readings::default();
            while work.wait(&exit, edifier.next(), edifier.listening()) {
                let request = work.take();
                let full = request.is_some();
                let batch = Batch {
                    stop: exit.clone(),
                    deadline: Instant::now() + if full { BUDGET } else { Duration::from_secs(2) },
                };
                if batch.stopped() {
                    break;
                }
                let mut lost = false;
                if let Some(Refresh {
                    snapshot,
                    priority,
                    monitor_case,
                }) = request
                {
                    if let Some(readings) = scan(&batch) {
                        state.bluetooth = Arc::new(readings);
                    }
                    usb_cache.scan(&batch);
                    // 初次尚无 watch 快照时补查 WinRT，失败时旧列表只用于显示。
                    let current = if let Some(snapshot) = snapshot {
                        state.base = snapshot;
                        true
                    } else if initialized.is_ok()
                        && batch.remaining().is_some()
                        && let Ok(rows) = discovery::find_all(&exit, batch.deadline)
                    {
                        state.base = Arc::new(rows);
                        true
                    } else {
                        false
                    };
                    edifier.configure(&state.base, monitor_case && current, &batch);
                    state.bt_overrides = if initialized.is_ok() {
                        Arc::new(bt_ext::collect_overrides(
                            &state.base,
                            &mut airpods_monitor,
                            &mut gatt_cache,
                            current.then_some(&mut huawei_cache),
                            current.then_some(&mut edifier),
                            &batch,
                            priority,
                        ))
                    } else {
                        Arc::default()
                    };
                    state.usb_snapshot = Arc::new(usb_cache.snapshot());
                } else {
                    lost = edifier.check(&batch, Arc::make_mut(&mut state.bt_overrides));
                }
                let (changed, cases) =
                    edifier.drain(&state.base, Arc::make_mut(&mut state.bt_overrides));
                if batch.stopped() {
                    break;
                }
                if !full && !changed && !lost {
                    continue;
                }
                {
                    // 保留一个快照；即使下一次回执已经断开，也不能覆盖刚收到的仓电量。
                    let mut slot = shared.lock().expect("battery publication");
                    slot.last = state.clone();
                    slot.cases.merge(cases);
                }
                if let Some(host) = host {
                    host.post(if full || lost {
                        c"island.devices.battery"
                    } else {
                        c"island.devices.parts"
                    });
                } else if send.try_send(()).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self {
            requests,
            published,
            receipts,
            stop,
            worker,
            host,
        })
    }

    pub fn take_cases(&self) -> std::collections::VecDeque<(String, u8)> {
        self.published
            .lock()
            .expect("battery publication")
            .cases
            .take()
    }

    pub fn list(
        &mut self,
        base: Option<Arc<Vec<Device>>>,
        refresh: bool,
        priority: bool,
        monitor_case: bool,
    ) -> windows::core::Result<Arc<Vec<Device>>> {
        if refresh || self.host.is_none() {
            self.requests
                .submit(base.clone(), priority, monitor_case && self.host.is_some())?;
        }
        // 独立 LuaJIT 探针没有宿主消息泵，限时等本轮结果；宿主 VM 从不等待驱动。
        if self.host.is_none() {
            self.receipts
                .recv_timeout(BUDGET + bt_ext::edifier::EXTRA_BUDGET + CLOSE_TIMEOUT)
                .map_err(|_| timeout())?;
        }
        let last = self
            .published
            .lock()
            .expect("battery publication")
            .last
            .clone();
        let rows = apply(base.unwrap_or_else(|| last.base.clone()), &last.bluetooth);
        let rows = last.bt_overrides.apply_snapshot(rows, &last.base);
        Ok(last.usb_snapshot.apply(rows))
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let _busy = self.host.map(Host::busy);
        let _ = self.stop.signal();
        // 异常驱动迟迟不确认取消时，Worker 自持 DLL，等请求真正结束才释放内存并退出。
        self.worker.join(CLOSE_TIMEOUT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Device, Kind};

    #[test]
    fn pending_refresh_keeps_latest_snapshot_and_any_priority_once() {
        let (requests, work) = Requests::channel().unwrap();
        let old = Arc::new(vec![]);
        requests.submit(Some(old.clone()), false, false).unwrap();
        let running = work.take().unwrap();

        // 模拟采集中断开、重新接入，然后周期刷新带来已就绪的经典端点。
        requests.submit(Some(old.clone()), false, false).unwrap();
        requests.submit(None, true, true).unwrap();
        let latest = Arc::new(vec![Device::new(
            "buds".into(),
            "EDIFIER X5 Pro".into(),
            Kind::Headphones,
            true,
            true,
        )]);
        for _ in 0..32 {
            requests.submit(Some(latest.clone()), false, false).unwrap();
        }
        let queued = work.take().unwrap();
        assert!(Arc::ptr_eq(&running.snapshot.unwrap(), &old));
        assert!(!running.priority);
        assert!(Arc::ptr_eq(&queued.snapshot.unwrap(), &latest));
        assert!(queued.priority && !queued.monitor_case);

        // 下轮没有 watch 快照时应重新枚举，不能沿用上轮优先标志或上次连接。
        requests.submit(Some(latest), false, false).unwrap();
        requests.submit(None, false, false).unwrap();
        drop(requests);
        let next = work.take().unwrap();
        assert!(next.snapshot.is_none() && !next.priority);
        assert!(work.take().is_none());
    }

    #[test]
    fn refresh_queue_rejects_abandoned_work() {
        let (requests, work) = Requests::channel().unwrap();
        drop(requests);
        assert!(work.take().is_none());

        let (requests, work) = Requests::channel().unwrap();
        let snapshot = Arc::new(vec![]);
        requests
            .submit(Some(snapshot.clone()), true, false)
            .unwrap();
        drop(work);
        assert_eq!(Arc::strong_count(&snapshot), 1);
        assert_eq!(
            requests.submit(None, false, false).unwrap_err().code(),
            E_UNEXPECTED
        );
    }

    #[test]
    fn plugged_in_worker_dispatches_notifications_deadlines_and_cancellation() {
        let (requests, work) = Requests::channel().unwrap();
        let exit = Event::new().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = Worker::spawn(None, move |initialized| {
            initialized.unwrap();
            let later = || Some(Instant::now() + Duration::from_secs(2));
            requests.submit(None, true, true).unwrap();
            assert!(work.wait(&exit, None, false));
            assert!(work.take().unwrap().monitor_case);
            // 推送只唤醒消息泵，没有全量采集请求。补查到期同样不启动枚举。
            work.wake.signal().unwrap();
            assert!(work.wait(&exit, later(), true));
            assert!(work.take().is_none());
            let due = Instant::now() + Duration::from_millis(15);
            assert!(work.wait(&exit, Some(due), true));
            assert!(Instant::now() >= due);
            assert!(work.take().is_none());
            exit.signal().unwrap();
            assert!(!work.wait(&exit, later(), true));
            assert!(!work.wait(&exit, None, true));
            assert!(!work.wait(&exit, None, false));
            tx.send(()).unwrap();
        })
        .unwrap();
        assert!(worker.join(Duration::from_secs(5)));
        rx.try_recv().unwrap();
    }

    #[test]
    fn subscription_without_a_deadline_dispatches_com_refresh_and_stop() {
        use crate::apartment::typed_handler;
        use std::thread;
        use windows::{
            Devices::Bluetooth::GenericAttributeProfile::{
                GattCharacteristic, GattValueChangedEventArgs,
            },
            core::AgileReference,
        };

        let limit = Duration::from_secs(5);
        let (requests, work) = Requests::channel().unwrap();
        let stop = Event::new().unwrap();
        let exit = stop.clone();
        let (send, proxy) = mpsc::channel();
        let (done, steps) = mpsc::channel();
        let worker = Worker::spawn(None, move |initialized| {
            initialized.unwrap();
            let owner = thread::current().id();
            let wake = work.wake.clone();
            let handler =
                typed_handler::<GattCharacteristic, GattValueChangedEventArgs>(move |_| {
                    assert_eq!(thread::current().id(), owner);
                    wake.signal()
                });
            send.send(AgileReference::new(&handler).unwrap()).unwrap();
            assert!(work.wait(&exit, None, true));
            assert!(work.take().is_none());
            done.send(()).unwrap();
            assert!(work.wait(&exit, None, true));
            assert!(work.take().unwrap().priority);
            done.send(()).unwrap();
            assert!(!work.wait(&exit, None, true));
            done.send(()).unwrap();
        })
        .unwrap();
        // 从另一公寓经 COM 代理调用真实通知委托，不枚举或连接蓝牙设备。
        let sender = Worker::spawn(None, move |initialized| {
            initialized.unwrap();
            let handler = proxy.recv_timeout(limit).unwrap().resolve().unwrap();
            handler.Invoke(None, None).unwrap();
        })
        .unwrap();
        // 如果等待退化成普通句柄等待，也要能释放阻塞的代理调用。
        let refreshed = steps.recv_timeout(limit).is_ok()
            && requests.submit(None, true, true).is_ok()
            && steps.recv_timeout(limit).is_ok();
        stop.signal().unwrap();
        assert!(worker.join(limit));
        assert!(sender.join(limit));
        assert!(refreshed);
        steps.try_recv().unwrap();
    }

    #[test]
    fn percent_accepts_integral_ranges_in_pnp_property_types() {
        assert_eq!(percent(DEVPROP_TYPE_BYTE, &[80]), Some(80));
        assert_eq!(percent(DEVPROP_TYPE_BYTE, &[101]), None);
        assert_eq!(percent(DEVPROP_TYPE_UINT16, &[100, 0]), Some(100));
        assert_eq!(percent(DEVPROP_TYPE_UINT32, &[64, 0, 0, 0]), Some(64));
        assert_eq!(
            percent(DEVPROP_TYPE_INT32, &[(-1_i32).to_le_bytes()].concat()),
            None
        );
        assert_eq!(
            percent(DEVPROP_TYPE_UINT64, &[0, 0, 0, 0, 0, 0, 0, 0]),
            Some(0)
        );
        assert_eq!(percent(DEVPROP_TYPE_GUID, &[80]), None);
        assert_eq!(percent(DEVPROP_TYPE_BYTE, &[]), None);
    }

    #[test]
    fn mac_is_extracted_from_bluetooth_device_nodes() {
        assert_eq!(
            mac_from_instance(r"BTHENUM\DEV_C0DA5E937D1D\7&ABC256E&0&BLUETOOTHDEVICE").as_deref(),
            Some("C0DA5E937D1D")
        );
        assert_eq!(
            mac_from_instance(
                r"BTHENUM\{0000111E-0000-1000-8000-00805F9B34FB}_HCIBYPASS_VID&0001027D_PID&4113\7&ABC256E&0&C0DA5E937D1D_C00000000"
            )
            .as_deref(),
            Some("C0DA5E937D1D")
        );
        assert_eq!(
            mac_from_instance(r"BTHLE\DEV_686CE63658BF\7&21716ED6&0&686CE63658BF").as_deref(),
            Some("686CE63658BF")
        );
        assert_eq!(
            mac_from_instance(r"BTHENUM\{0000110A-0000-1000-8000-00805F9B34FB}"),
            None
        );
    }

    #[test]
    fn endpoint_mac_supports_classic_and_le_ids() {
        for id in [
            "Bluetooth#Bluetoothbc:cd:99:f8:55:88-c0:da:5e:93:7d:1d",
            "BluetoothLE#BluetoothLEbc:cd:99:f8:55:88-c0:da:5e:93:7d:1d",
        ] {
            assert_eq!(endpoint_mac(id).as_deref(), Some("C0DA5E937D1D"));
        }
        assert_eq!(endpoint_mac("62B67117-2629-51E2-AB74-68BA54D06000"), None);
    }

    #[test]
    fn readings_override_by_container_or_mac_and_keep_lowest_value() {
        use crate::model::{Endpoint, Inventory, Source};
        let mut inventory = Inventory::default();
        let id = "62B67117-2629-51E2-AB74-68BA54D06000";
        inventory.change(
            (
                Source::Paired,
                "Bluetooth#Bluetoothbc:cd:99:f8:55:88-c0:da:5e:93:7d:1d".into(),
            ),
            Some(Endpoint {
                physical_id: id.into(),
                name: "Headset".into(),
                kind: Kind::Headphones,
                connected: true,
                battery: None,
            }),
            |_| unreachable!(),
        );
        let device = &inventory.online()[0];
        assert_eq!(device.id, id);
        let mut batteries = Batteries::default();
        assert_eq!(batteries.for_device(device), None);
        // AEP 已按容器聚合，但 PnP 节点可能只提供 MAC；容器可用后优先按容器匹配。
        batteries.insert(None, Some("C0DA5E937D1D".into()), 60);
        assert_eq!(batteries.for_device(device), Some(60));
        batteries.insert(
            Some("62B67117-2629-51E2-AB74-68BA54D06000".into()),
            None,
            80,
        );
        batteries.insert(
            Some("62b67117-2629-51e2-ab74-68ba54d06000".into()),
            None,
            75,
        );
        assert_eq!(batteries.for_device(device), Some(75));
    }

    #[test]
    fn merge_updates_only_matched_batteries() {
        let mut mouse = Device::new(
            "Bluetooth#Bluetoothbc:cd:99:f8:55:88-c0:da:5e:93:7d:1d".into(),
            "Mouse".into(),
            Kind::Bluetooth,
            true,
            true,
        );
        mouse.macs = vec!["C0DA5E937D1D".into()];
        mouse.battery = Some(30);
        let base = Arc::new(vec![
            Device::new(
                "62B67117-2629-51E2-AB74-68BA54D06000".into(),
                "Headphones".into(),
                Kind::Headphones,
                true,
                true,
            ),
            mouse,
            Device::new("other".into(), "Speaker".into(), Kind::Speaker, true, false),
        ]);
        let mut batteries = Batteries::default();
        batteries.insert(
            Some("62b67117-2629-51e2-ab74-68ba54d06000".into()),
            None,
            80,
        );
        batteries.insert(None, Some("C0DA5E937D1D".into()), 30);
        let merged = apply(Arc::clone(&base), &batteries);
        assert_eq!(merged[0].battery, Some(80));
        assert_eq!(merged[1].battery, Some(30));
        assert_eq!(merged[2].battery, None);
        assert_eq!(base[0].battery, None);
        assert_eq!(base[1].battery, Some(30));
        // Unchanged readings keep the original allocation.
        let same = apply(Arc::clone(&merged), &batteries);
        assert!(Arc::ptr_eq(&merged, &same));
    }
}
