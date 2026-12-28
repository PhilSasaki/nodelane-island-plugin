//! 在采集 STA 发现 X5 Pro 后复用通知和写入特征。仅收取校验通过的电量帧，
//! 不请求配对或维持连接，断开后须重新校验广播、地址和服务。
mod connection;

use super::{
    Probe,
    pacing::Origin,
    protocol::{COMPANY, Decoder, Protocol, Status},
    scan_window,
};
use crate::{
    apartment::{Event, dispatch_until, typed_handler},
    battery::Batch,
    bt_ext::{
        bas_gatt::{BleDeviceGuard, GattServiceGuard, await_async, factory_call, read_ibuffer},
        connected_pair,
    },
    model::DeviceParts,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::sync_channel,
    },
    time::Duration,
};
use windows::{
    Devices::Bluetooth::{
        Advertisement::{
            BluetoothLEAdvertisementReceivedEventArgs as Advertisement,
            BluetoothLEAdvertisementWatcher as Watcher, BluetoothLEManufacturerData,
            BluetoothLEScanningMode,
        },
        BluetoothAddressType, BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
        GenericAttributeProfile::{
            GattCharacteristic, GattCharacteristicProperties as Properties,
            GattClientCharacteristicConfigurationDescriptorValue as Cccd, GattCommunicationStatus,
            GattValueChangedEventArgs, GattWriteOption,
        },
        IBluetoothLEDeviceStatics2,
    },
    Foundation::TypedEventHandler,
    Storage::Streams::{DataReader, DataWriter, IBuffer, IDataReaderStatics},
    Win32::System::{Com::CoDisconnectObject, WinRT::RoActivateInstance},
    core::{GUID, HSTRING, IUnknown, Interface, RuntimeName, factory},
};

// Windows 10 实机发现的 BD01 与已有两种服务使用相同的通知和写入特征。
const BD01: GUID = GUID::from_u128(0x4809bd01_1a48_11e9_ab14_d663bd873d93);
const SERVICES: [GUID; 3] = [
    BD01,
    GUID::from_u128(0x48098001_1a48_11e9_ab14_d663bd873d93),
    GUID::from_u128(0x48090302_1a48_11e9_ab14_d663bd873d93),
];
const NOTIFY: GUID = GUID::from_u128(0x48090001_1a48_11e9_ab14_d663bd873d93);
const WRITE: GUID = GUID::from_u128(0x48090002_1a48_11e9_ab14_d663bd873d93);
const STEP: Duration = Duration::from_millis(650);
// BD01 实测订阅最慢约 655 ms。保留重传余量，仍受本轮截止时间约束。
const SUBSCRIBE: Duration = Duration::from_millis(1300);

struct Peer {
    address: u64,
    kind: BluetoothAddressType,
    protocol: Protocol,
}

fn activate<T: Interface + RuntimeName>() -> Option<T> {
    // SAFETY: 当前线程已初始化 WinRT，类名在调用期间有效，返回对象按接口查询。
    unsafe { RoActivateInstance(&HSTRING::from(T::NAME)) }
        .ok()?
        .cast()
        .ok()
}

fn disconnect(handler: &impl Interface) {
    if let Ok(identity) = handler.cast::<IUnknown>() {
        // SAFETY: 回调由当前 STA 建立，移除订阅后在同一 STA 断开代理再释放 DLL。
        let _ = unsafe { CoDisconnectObject(&identity, None) };
    }
}

fn bytes(buffer: &IBuffer) -> Option<Vec<u8>> {
    let reader = factory::<DataReader, IDataReaderStatics>().ok()?;
    read_ibuffer(&reader, buffer)
}

fn buffer(data: &[u8]) -> Option<IBuffer> {
    let writer = activate::<DataWriter>()?;
    let result = writer.WriteBytes(data).and_then(|()| writer.DetachBuffer());
    let _ = writer.Close();
    result.ok()
}

fn identify(event: &Advertisement, classic: u64) -> Option<Peer> {
    let data = event
        .Advertisement()
        .ok()?
        .GetManufacturerDataByCompanyId(COMPANY)
        .ok()?;
    if data.Size().ok()? != 1 {
        return None;
    }
    let packet = bytes(&data.GetAt(0).ok()?.Data().ok()?)?;
    let address = event.BluetoothAddress().ok()?;
    if !(1..0xffff_ffff_ffff).contains(&address) {
        return None;
    }
    Some(Peer {
        protocol: Protocol::advertised(&packet, classic)?,
        address,
        kind: event.BluetoothAddressType().ok()?,
    })
}

fn wait_until(batch: &Batch, ready: &Event, timeout: Duration) -> Option<()> {
    let limit = batch.remaining()?.min(timeout).as_millis() as u32;
    (dispatch_until(&[batch.stop.handle(), ready.handle()], limit).ok()? == 1).then_some(())
}

fn discover(classic: u64, batch: &Batch) -> Option<Peer> {
    let watcher = activate::<Watcher>()?;
    watcher
        .SetScanningMode(BluetoothLEScanningMode::Active)
        .ok()?;
    let filter = activate::<BluetoothLEManufacturerData>()?;
    filter.SetCompanyId(COMPANY).ok()?;
    watcher
        .AdvertisementFilter()
        .ok()?
        .Advertisement()
        .ok()?
        .ManufacturerData()
        .ok()?
        .Append(&filter)
        .ok()?;

    let ready = Event::new().ok()?;
    let signal = ready.clone();
    let (tx, rx) = sync_channel(1);
    let handler = typed_handler::<Watcher, Advertisement>(move |args| {
        if let Some(peer) = args.and_then(|a| identify(a, classic))
            && tx.try_send(peer).is_ok()
        {
            signal.signal()?;
        }
        Ok(())
    });
    let token = watcher.Received(&handler).ok()?;
    let result = watcher.Start().ok().and_then(|()| {
        // 早到立即处理，晚到仍为发现服务、订阅和状态回包留出时间。
        wait_until(batch, &ready, scan_window(batch.remaining()?)?)?;
        rx.try_recv().ok()
    });
    let _ = watcher.Stop();
    let _ = watcher.RemoveReceived(token);
    disconnect(&handler);
    result
}

fn open(peer: &Peer, batch: &Batch) -> Option<BleDeviceGuard> {
    let statics = factory::<BluetoothLEDevice, IBluetoothLEDeviceStatics2>().ok()?;
    // SAFETY: 由同一个 FromBluetoothAddressWithBluetoothAddressTypeAsync 的投影推断
    // 返回类型。工厂、广播给出的地址和地址类型在整个调用期间均有效。
    let op = unsafe {
        factory_call(
            || {
                BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(
                    peer.address,
                    peer.kind,
                )
            },
            |out| {
                (statics
                    .vtable()
                    .FromBluetoothAddressWithBluetoothAddressTypeAsync)(
                    statics.as_raw(),
                    peer.address,
                    peer.kind,
                    out,
                )
            },
        )
    };
    let device = BleDeviceGuard(await_async!(op, batch, STEP)?);
    (device.0.BluetoothAddress().ok()? == peer.address).then_some(device)
}

fn only_control<T>(services: impl Iterator<Item = (GUID, T)>) -> Option<T> {
    let mut matches = services.filter(|(uuid, _)| SERVICES.contains(uuid));
    let (_, first) = matches.next()?;
    // 完整消费枚举，所有未选服务均由守卫关闭。无法唯一定位时不请求。
    (matches.count() == 0).then_some(first)
}

fn service(device: &BluetoothLEDevice, batch: &Batch) -> Option<GattServiceGuard> {
    batch.remaining()?;
    let result = await_async!(
        device.GetGattServicesWithCacheModeAsync(BluetoothCacheMode::Uncached),
        batch,
        Duration::from_millis(2700)
    )?;
    if result.Status().ok()? != GattCommunicationStatus::Success {
        return None;
    }
    let list = result.Services().ok()?;
    let count = list.Size().ok()?;
    if count > 96 {
        return None;
    }
    let mut items = Vec::with_capacity(count as usize);
    for i in 0..count {
        let service = GattServiceGuard(list.GetAt(i).ok()?);
        items.push((service.0.Uuid().ok()?, service));
    }
    only_control(items.into_iter())
}

fn characteristic_pair<T>(items: impl Iterator<Item = Option<(GUID, T)>>) -> Option<(T, T)> {
    let (mut notify, mut write) = (None, None);
    for item in items {
        let (id, value) = item?;
        if id == NOTIFY {
            if notify.replace(value).is_some() {
                return None;
            }
        } else if id == WRITE && write.replace(value).is_some() {
            return None;
        }
    }
    notify.zip(write)
}

fn characteristics(
    service: &GattServiceGuard,
    batch: &Batch,
) -> Option<(GattCharacteristic, GattCharacteristic)> {
    batch.remaining()?;
    let result = await_async!(
        service
            .0
            .GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached),
        batch,
        Duration::from_millis(1200)
    )?;
    if result.Status().ok()? != GattCommunicationStatus::Success {
        return None;
    }
    let items = result.Characteristics().ok()?;
    let n = items.Size().ok()?;
    if n > 96 {
        return None;
    }
    characteristic_pair((0..n).map(|i| {
        let item = items.GetAt(i).ok()?;
        Some((item.Uuid().ok()?, item))
    }))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Prior {
    Disabled,
    Enabled,
    Unreadable,
}

fn prior(
    state: GattCommunicationStatus,
    code: Option<u8>,
    value: Option<Cccd>,
    bd01: bool,
) -> Option<Prior> {
    match (state, code, value) {
        (GattCommunicationStatus::Success, _, Some(Cccd::None)) => Some(Prior::Disabled),
        (GattCommunicationStatus::Success, _, Some(Cccd::Notify)) => Some(Prior::Enabled),
        // 与已实测的 02 10 广播、BD01 服务、读写特征同时匹配时，明确拒读仍可订阅。
        (GattCommunicationStatus::ProtocolError, Some(0x02), None) if bd01 => {
            Some(Prior::Unreadable)
        }
        _ => None,
    }
}

fn configuration(
    notify: &GattCharacteristic,
    write: &GattCharacteristic,
    service_id: GUID,
    protocol: Protocol,
    batch: &Batch,
) -> Option<Prior> {
    let rx_props = notify.CharacteristicProperties().ok()?;
    let tx_props = write.CharacteristicProperties().ok()?;
    if !rx_props.contains(Properties::Notify)
        || !tx_props.contains(Properties::WriteWithoutResponse)
    {
        return None;
    }
    let bd01 = service_id == BD01
        && protocol == Protocol::V2Masked
        && rx_props == Properties(0x12)
        && tx_props == Properties(0x0c);
    batch.remaining()?;
    let read = await_async!(
        notify.ReadClientCharacteristicConfigurationDescriptorAsync(),
        batch,
        STEP
    )?;
    let state = read.Status().ok()?;
    let value = if state == GattCommunicationStatus::Success {
        Some(read.ClientCharacteristicConfigurationDescriptor().ok()?)
    } else {
        None
    };
    prior(
        state,
        read.ProtocolError().ok().and_then(|p| p.Value().ok()),
        value,
        bd01,
    )
}

// 仅在确实要恢复原订阅时，从本轮操作中为 close 留出时间。
fn active_budget(batch: &Batch, restore: bool) -> Batch {
    let reserve = if restore {
        Duration::from_millis(150)
    } else {
        Duration::ZERO
    };
    Batch {
        stop: batch.stop.clone(),
        deadline: batch
            .deadline
            .checked_sub(reserve)
            .unwrap_or(batch.deadline),
    }
}

// 连续通知可能跨过一次查询的边界。流解码器保留半帧，查询解码器只接收
// 本次写入开始后的字节，不能把早前收到的半帧拼成这次的答复。
struct Reply {
    ready: Event,
    decoder: Decoder,
    value: Option<DeviceParts>,
}

#[derive(Default)]
struct Frames {
    stream: Option<Decoder>,
    reply: Option<Reply>,
}

impl Frames {
    // 启用通知的写入还未返回时，耳机就可能推送入仓状态。先开始收流，
    // 只有主动查询使用的答复解码器需要等到写入 F2 前才建立。
    fn listening(protocol: Protocol) -> Self {
        Self {
            stream: Some(Decoder::new(protocol)),
            reply: None,
        }
    }

    fn begin(&mut self, protocol: Protocol, ready: Event, batch: &Batch) -> Option<()> {
        batch.remaining()?;
        self.stream.as_ref()?;
        self.reply = Some(Reply {
            ready,
            decoder: Decoder::new(protocol),
            value: None,
        });
        Some(())
    }

    fn finish(&mut self, batch: &Batch) -> Option<DeviceParts> {
        let value = self.reply.take()?.value;
        if batch.stopped() {
            self.stream = None;
            return None;
        }
        batch.remaining()?;
        value
    }

    fn receive(
        frames: &Mutex<Self>,
        data: &[u8],
        on_frame: &dyn Fn(Status, Origin),
    ) -> windows::core::Result<()> {
        // 每个通知受 read_ibuffer 限长。逐帧交付，不能让同一通知中的下一帧覆盖仓电量。
        for byte in data {
            let (status, origin, ready) = {
                let Ok(mut state) = frames.try_lock() else {
                    return Ok(());
                };
                let Some(stream) = &mut state.stream else {
                    return Ok(());
                };
                let one = std::slice::from_ref(byte);
                let status = stream.push_status(one);
                // BB/CC 都可以是设备回复。按本地查询是否在途区分，不用帧头猜测来源。
                let origin = if state.reply.is_some() {
                    Origin::DuringQuery
                } else {
                    Origin::Notification
                };
                let ready = state.reply.as_mut().and_then(|reply| {
                    if reply.value.is_some() {
                        return None;
                    }
                    reply.value = Some(reply.decoder.push(one)?);
                    Some(reply.ready.clone())
                });
                (status, origin, ready)
            };
            if let Some(status) = status {
                on_frame(status, origin);
            }
            if let Some(ready) = ready {
                ready.signal()?;
            }
        }
        Ok(())
    }
}

pub(super) struct Session {
    classic: u64,
    peer: Peer,
    frames: Arc<Mutex<Frames>>,
    handler: TypedEventHandler<GattCharacteristic, GattValueChangedEventArgs>,
    token: Option<i64>,
    restore: bool,
    lost: Arc<AtomicBool>,
    _connection: Option<connection::Connection>,
    notify: GattCharacteristic,
    write: GattCharacteristic,
    // 先释放特征，再关闭服务和设备。
    _service: GattServiceGuard,
    device: BleDeviceGuard,
}

impl Session {
    pub(super) fn lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    fn may_write(&self, batch: &Batch) -> bool {
        if self.lost() || batch.remaining().is_none() {
            return false;
        }
        let ok = connected_pair(self.classic)
            && self.device.0.BluetoothAddress().ok() == Some(self.peer.address)
            && self.device.0.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Connected);
        if !ok {
            self.lost.store(true, Ordering::Release);
        }
        !self.lost() && batch.remaining().is_some()
    }

    fn enable(&mut self, prior: Prior, batch: &Batch) -> Option<()> {
        if !self.may_write(batch) {
            return None;
        }
        self.token = Some(self.notify.ValueChanged(&self.handler).ok()?);
        if self.lost() {
            return None;
        }
        if prior != Prior::Enabled {
            batch.remaining()?;
            let op = self
                .notify
                .WriteClientCharacteristicConfigurationDescriptorWithResultAsync(Cccd::Notify);
            // 取消或超时时 Windows 可能已经应用设置，只还原已确认原先关闭的订阅。
            self.restore = prior == Prior::Disabled && op.is_ok();
            let enabled = await_async!(op, batch, SUBSCRIBE)?;
            if enabled.Status().ok()? != GattCommunicationStatus::Success {
                self.restore = false;
                return None;
            }
        }
        batch.remaining()?;
        Some(())
    }

    pub(super) fn query(&self, batch: &Batch) -> Option<DeviceParts> {
        let batch = &active_budget(batch, self.restore);
        batch.remaining()?;
        let request = buffer(self.peer.protocol.request())?;
        let ready = Event::new().ok()?;
        if !self.may_write(batch) {
            return None;
        }
        self.frames
            .lock()
            .ok()?
            .begin(self.peer.protocol, ready.clone(), batch)?;
        // 发送操作尚未完成时，也可能已在 STA 上收到答复。
        let sent = (|| {
            let written = await_async!(
                self.write.WriteValueWithResultAndOptionAsync(
                    &request,
                    GattWriteOption::WriteWithoutResponse
                ),
                batch,
                STEP
            )?;
            let status = written.Status().ok()?;
            if status == GattCommunicationStatus::Unreachable {
                self.lost.store(true, Ordering::Release);
            }
            if status != GattCommunicationStatus::Success {
                return None;
            }
            wait_until(batch, &ready, STEP)
        })();
        let value = self.frames.lock().ok()?.finish(batch);
        sent?;
        value.filter(|_| !self.lost())
    }

    fn detach(&mut self) {
        if let Some(token) = self.token.take() {
            if let Ok(mut frames) = self.frames.lock() {
                *frames = Frames::default();
            }
            let _ = self.notify.RemoveValueChanged(token);
            disconnect(&self.handler);
        }
    }

    pub(super) fn close(mut self, batch: &Batch) {
        self.detach();
        if self.restore && self.may_write(batch) {
            let _ = await_async!(
                self.notify
                    .WriteClientCharacteristicConfigurationDescriptorAsync(Cccd::None),
                batch,
                STEP
            );
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // 卸载不能等待远端操作。显式 close 已经摘除回调时不重复调用。
        self.detach();
    }
}

pub(super) fn subscribe(
    classic: u64,
    batch: &Batch,
    on_frame: Arc<dyn Fn(Status, Origin) + Send + Sync>,
    wake: Event,
) -> Result<Session, Probe> {
    if batch.remaining().is_none() || !connected_pair(classic) {
        return Err(Probe::NotReady);
    }
    let peer = discover(classic, batch).ok_or(Probe::NotReady)?;
    if batch.remaining().is_none() || !connected_pair(classic) {
        return Err(Probe::NotReady);
    }
    let device = open(&peer, batch).ok_or(Probe::NotReady)?;
    let service = service(&device.0, batch).ok_or(Probe::Finished(None))?;
    let (notify, write) = characteristics(&service, batch).ok_or(Probe::Finished(None))?;
    if batch.remaining().is_none() || !connected_pair(classic) {
        return Err(Probe::NotReady);
    }
    let service_id = service.0.Uuid().map_err(|_| Probe::Finished(None))?;
    let prior = configuration(&notify, &write, service_id, peer.protocol, batch)
        .ok_or(Probe::Finished(None))?;
    let frames = Arc::new(Mutex::new(Frames::listening(peer.protocol)));
    let stream = frames.clone();
    // 会话可跨轮使用。通知只受共享的卸载信号约束，不受订阅那一轮的截止时间约束。
    let lifetime = Batch {
        stop: batch.stop.clone(),
        deadline: batch.deadline,
    };
    let handler = typed_handler::<GattCharacteristic, GattValueChangedEventArgs>(move |args| {
        if !lifetime.stopped()
            && let Some(data) = args
                .and_then(|a| a.CharacteristicValue().ok())
                .and_then(|b| bytes(&b))
        {
            Frames::receive(&stream, &data, on_frame.as_ref())?;
        }
        Ok(())
    });
    let lost = Arc::new(AtomicBool::new(false));
    let connection = connection::Connection::listen(
        &device.0,
        lost.clone(),
        Arc::new(move || {
            let _ = wake.signal();
        }),
    );
    let mut session = Session {
        classic,
        peer,
        frames,
        handler,
        token: None,
        restore: false,
        lost,
        _connection: connection,
        notify,
        write,
        _service: service,
        device,
    };
    let active = active_budget(batch, prior == Prior::Disabled);
    if session.enable(prior, &active).is_none() {
        let not_ready = session.lost() || active.remaining().is_none();
        session.close(batch);
        return Err(if not_ready {
            Probe::NotReady
        } else {
            Probe::Finished(None)
        });
    }
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apartment::{Mta, Worker};
    use std::time::Instant;

    fn batch() -> Batch {
        Batch {
            stop: Event::new().unwrap(),
            deadline: Instant::now() + Duration::from_secs(5),
        }
    }

    const BUDS: [u8; 12] = [
        0xbb, 0xec, 0xf2, 0, 6, 0xa6, 0xef, 0xf3, 0xa5, 0xa6, 0xb4, 0x26,
    ];
    const WITH_CASE: [u8; 12] = [
        0xbb, 0xec, 0xf2, 0, 6, 0xa6, 0xe1, 0xeb, 0xe9, 0xa7, 0xb4, 0x55,
    ];

    #[test]
    fn early_and_fragmented_case_frames_survive_first_query_timeout() {
        let batch = batch();
        for split in 0..=WITH_CASE.len() {
            let frames = Mutex::new(Frames::listening(Protocol::V2Masked));
            let (tx, rx) = sync_channel(1);
            let push = |data: &[u8]| {
                Frames::receive(&frames, data, &|status, _| {
                    tx.try_send(status.parts).unwrap()
                })
                .unwrap();
            };
            // 合盖通知可在首次查询前到达，也可能在这一笔查询超时后才交付剩余字节。
            push(&WITH_CASE[..split]);
            let mut state = frames.lock().unwrap();
            state
                .begin(Protocol::V2Masked, Event::new().unwrap(), &batch)
                .unwrap();
            assert!(state.finish(&batch).is_none());
            drop(state);
            push(&WITH_CASE[split..]);
            let parts = rx.try_recv().unwrap();
            assert_eq!(parts.case.unwrap().battery, 76);
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn continuous_notifications_deliver_all_frames_but_only_new_replies_complete_queries() {
        let batch = batch();
        let frames = Mutex::new(Frames::listening(Protocol::V2Masked));
        let (tx, rx) = sync_channel(8);
        let push = |data: &[u8]| {
            Frames::receive(&frames, data, &|status, _| {
                tx.try_send(status.parts).unwrap()
            })
            .unwrap();
        };
        let begin = || {
            frames
                .lock()
                .unwrap()
                .begin(Protocol::V2Masked, Event::new().unwrap(), &batch)
                .unwrap();
        };
        push(&BUDS);
        let early = rx.try_recv().unwrap();
        begin();
        push(&BUDS[..7]);
        push(&BUDS[7..]);
        let first = rx.try_recv().unwrap();
        assert_eq!(early, first);
        assert_eq!(first.left.unwrap().battery, 74);
        assert_eq!(frames.lock().unwrap().finish(&batch), Some(first));

        // 两次查询之间模拟一个合法 CC 帧和紧随其后的 BB 帧。
        let mut unsolicited = WITH_CASE;
        unsolicited[0] = 0xcc;
        unsolicited[11] = 0x66;
        push(&[unsolicited, BUDS].concat());
        let case = rx.try_recv().unwrap();
        assert_eq!(case.case.unwrap().battery, 76);
        assert_eq!(rx.try_recv().unwrap(), first);
        push(&WITH_CASE[..5]);
        begin();
        push(&WITH_CASE[5..]);
        assert_eq!(rx.try_recv().unwrap(), case);
        assert!(
            frames
                .lock()
                .unwrap()
                .reply
                .as_ref()
                .unwrap()
                .value
                .is_none()
        );
        push(&BUDS);
        assert_eq!(frames.lock().unwrap().finish(&batch), Some(first));
        assert_eq!(rx.try_recv().unwrap(), first);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn neither_header_nor_a_status_only_packet_proves_a_reply() {
        let batch = batch();
        let frames = Mutex::new(Frames::listening(Protocol::V2Masked));
        let (tx, rx) = sync_channel(6);
        let push = |data: &[u8]| {
            Frames::receive(&frames, data, &|status, origin| {
                tx.try_send((status, origin)).unwrap();
            })
            .unwrap()
        };
        push(&BUDS);
        assert_eq!(rx.try_recv().unwrap().1, Origin::Notification);
        let mut cc = BUDS;
        cc[0] = 0xcc;
        cc[11] = cc[11].wrapping_add(0x11);
        frames
            .lock()
            .unwrap()
            .begin(Protocol::V2Masked, Event::new().unwrap(), &batch)
            .unwrap();
        let mut hint = WITH_CASE;
        hint[6..9].fill(0xa5);
        hint[11] = hint[..11].iter().copied().fold(0u8, u8::wrapping_add);
        push(&hint);
        let (status, source) = rx.try_recv().unwrap();
        assert_eq!(source, Origin::DuringQuery);
        assert_eq!(status.flag, Some(2));
        assert!(status.parts.is_empty());
        assert!(
            frames
                .lock()
                .unwrap()
                .reply
                .as_ref()
                .unwrap()
                .value
                .is_none()
        );
        push(&cc);
        let (state, source) = rx.try_recv().unwrap();
        assert_eq!(source, Origin::DuringQuery);
        assert_eq!(frames.lock().unwrap().finish(&batch), Some(state.parts));
        push(&cc);
        assert_eq!(rx.try_recv().unwrap().1, Origin::Notification);
    }

    #[test]
    fn cancelled_query_drops_reply_and_closed_stream_ignores_late_notifications() {
        let batch = batch();
        let mut state = Frames::listening(Protocol::V2Masked);
        state
            .begin(Protocol::V2Masked, Event::new().unwrap(), &batch)
            .unwrap();
        let frames = Mutex::new(state);
        Frames::receive(&frames, &BUDS, &|_, _| {}).unwrap();
        batch.stop.signal().unwrap();
        let mut state = frames.into_inner().unwrap();
        assert_eq!(state.finish(&batch), None);
        assert!(state.reply.is_none());
        assert!(
            state
                .begin(Protocol::V2Masked, Event::new().unwrap(), &batch)
                .is_none()
        );
        let closed = Mutex::new(state);
        Frames::receive(&closed, &WITH_CASE, &|_, _| panic!("closed stream")).unwrap();
    }

    #[test]
    fn notification_state_is_preserved_and_only_bd01_accepts_read_denied() {
        use GattCommunicationStatus as Status;
        assert_eq!(
            prior(Status::Success, None, Some(Cccd::Notify), true),
            Some(Prior::Enabled)
        );
        assert_eq!(
            prior(Status::Success, None, Some(Cccd::None), false),
            Some(Prior::Disabled)
        );
        assert_eq!(
            prior(Status::Success, None, Some(Cccd::Indicate), true),
            None
        );
        assert_eq!(
            prior(Status::ProtocolError, Some(2), None, true),
            Some(Prior::Unreadable)
        );
        assert_eq!(prior(Status::ProtocolError, Some(2), None, false), None);
        for (state, code) in [
            (Status::AccessDenied, Some(2)),
            (Status::ProtocolError, Some(3)),
            (Status::ProtocolError, Some(5)),
            (Status::Unreachable, None),
            (Status::ProtocolError, None),
        ] {
            assert_eq!(prior(state, code, None, true), None);
        }
    }

    #[test]
    fn characteristic_lookup_requires_unique_notify_and_write() {
        let pair = [Some((WRITE, 2)), Some((NOTIFY, 1))];
        assert_eq!(characteristic_pair(pair.into_iter()), Some((1, 2)));
        assert_eq!(characteristic_pair(pair.into_iter().take(1)), None);
        for invalid in [Some((WRITE, 3)), Some((NOTIFY, 4)), None] {
            assert_eq!(characteristic_pair(pair.into_iter().chain([invalid])), None);
        }
    }

    #[test]
    fn windows_19045_bd01_service_is_selected_only_when_unambiguous() {
        let services = [
            GUID::from_u128(0x00001800_0000_1000_8000_00805f9b34fb),
            GUID::from_u128(0x00001801_0000_1000_8000_00805f9b34fb),
            GUID::from_u128(0x4809bd01_1a48_11e9_ab14_d663bd873d93),
            GUID::from_u128(0x86868686_8686_8686_8686_868686868686),
        ];
        let scan = || services.into_iter().zip(0..);
        assert_eq!(only_control(scan()), Some(2));
        assert_eq!(only_control(scan().take(2)), None);
        for id in SERVICES {
            assert_eq!(only_control(scan().chain([(id, 4)])), None);
            assert_eq!(only_control([(id, 7)].into_iter()), Some(7));
        }
        let ad = GUID::from_u128(0x0000bd00_0000_1000_8000_00805f9b34fb);
        assert_eq!(only_control([(ad, 0)].into_iter()), None);
    }

    #[test]
    fn real_winrt_buffers_replay_a_full_charge_capture_without_a_radio() {
        // 真机日志 https://github.com/user-attachments/files/31146800/runtime.log
        // 仅重放电量查询和对应通知，不启动扫描，不连接任何设备。
        let (tx, rx) = sync_channel(1);
        let worker = Worker::spawn(Mta::acquire().unwrap(), move |initialized| {
            initialized.unwrap();
            let variant = Protocol::V2Masked;
            let request = bytes(&buffer(variant.request()).unwrap()).unwrap();
            let response = [
                0xbb, 0xec, 0xf2, 0x00, 0x06, 0xa6, 0xc1, 0xc1, 0xa5, 0xa6, 0xb4, 0xc6,
            ];
            let received = bytes(&buffer(&response).unwrap()).unwrap();
            let parts = Decoder::new(variant).push(&received).unwrap();
            tx.send((request, parts)).unwrap();
        })
        .unwrap();
        assert!(worker.join(Duration::from_secs(5)));
        let (request, parts) = rx.try_recv().unwrap();
        assert_eq!(request, [0xaa, 0xec, 0xf2, 0, 0, 0x88]);
        assert_eq!(parts.left.unwrap().battery, 100);
        assert_eq!(parts.right.unwrap().battery, 100);
        assert_eq!(parts.case, None);
    }
}
