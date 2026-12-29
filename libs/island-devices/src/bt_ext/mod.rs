//! Bluetooth battery enhancements (BAS 1.1, AirPods Continuity, Huawei SPP, EDIFIER GATT) and Xbox Wireless Adapter.

pub(crate) mod airpods;
pub(crate) mod bas_gatt;
pub(crate) mod edifier;
pub(crate) mod huawei;
pub(crate) mod xbox;

use std::{collections::BTreeMap, sync::Arc};
use windows::Win32::Devices::Bluetooth::{BLUETOOTH_DEVICE_INFO, BluetoothGetDeviceInfo};

use crate::{
    battery::Batch,
    model::{Device, DeviceParts},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BtDeviceOverride {
    pub battery: Option<u8>,
    pub charging: Option<bool>,
    pub approximate: bool,
    pub parts: Option<DeviceParts>,
}

#[derive(Clone, Default)]
pub(crate) struct Overrides {
    /// Keyed by uppercase device `id` (container GUID or `xbox:...` or endpoint ID).
    pub by_id: BTreeMap<String, BtDeviceOverride>,
    /// Keyed by uppercase 12-hex Bluetooth MAC.
    pub by_mac: BTreeMap<String, BtDeviceOverride>,
    by_classic: BTreeMap<u64, BtDeviceOverride>,
    // 仅有经典蓝牙配对时推断的 Pro 广播，不能覆盖 Windows 或已确认身份的读数。
    nearby_pro: Option<(String, BtDeviceOverride)>,
}

impl Overrides {
    #[cfg(test)]
    pub fn apply(&self, base: Arc<Vec<Device>>) -> Arc<Vec<Device>> {
        self.apply_snapshot(base.clone(), &base)
    }

    pub fn apply_snapshot(&self, base: Arc<Vec<Device>>, sampled: &[Device]) -> Arc<Vec<Device>> {
        if self.by_classic.is_empty()
            && self.by_id.is_empty()
            && self.by_mac.is_empty()
            && self.nearby_pro.is_none()
        {
            return base;
        }
        let mut updated: Option<Vec<Device>> = None;
        for (idx, dev) in base.iter().enumerate() {
            let classic = dev
                .classic_address
                .and_then(|address| self.by_classic.get(&address))
                // watch 可能已经切到重新配对的设备，而上一批的读数仍在投递。
                // 不能把旧分耳快照写入新容器的充电仓历史。
                .filter(|_| {
                    sampled
                        .iter()
                        .any(|old| old.id == dev.id && old.classic_address == dev.classic_address)
                });
            let fallback = self
                .by_id
                .get(&dev.id.to_ascii_uppercase())
                .or_else(|| dev.macs.iter().find_map(|m| self.by_mac.get(m)))
                .or_else(|| {
                    let (id, reading) = self.nearby_pro.as_ref()?;
                    (dev.connected && dev.battery.is_none() && id.eq_ignore_ascii_case(&dev.id))
                        .then_some(reading)
                });
            let Some(ov) = classic.or(fallback) else {
                continue;
            };
            let next_battery = ov
                .battery
                .or_else(|| fallback.and_then(|v| v.battery))
                .or(dev.battery);
            let next_charging = ov
                .charging
                .or_else(|| fallback.and_then(|v| v.charging))
                .or(dev.charging);
            let next_approx = dev.approximate || ov.approximate;
            let next_parts = ov.parts.or(dev.parts);
            if dev.battery == next_battery
                && dev.charging == next_charging
                && dev.approximate == next_approx
                && dev.parts == next_parts
            {
                continue;
            }
            let list = updated.get_or_insert_with(|| base.as_ref().clone());
            list[idx].battery = next_battery;
            list[idx].charging = next_charging;
            list[idx].approximate = next_approx;
            list[idx].parts = next_parts;
        }
        updated.map(Arc::new).unwrap_or(base)
    }
}

// 设备变化后，采集队列可能仍带有旧快照。打开专用通道前只核对本机配对记录。
fn connected_pair(address: u64) -> bool {
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    info.Address.Anonymous.ullLong = address;
    // SAFETY: 缓冲区按系统结构大小初始化，地址仅来自已配对的经典蓝牙端点。
    let result = unsafe { BluetoothGetDeviceInfo(None, &mut info) };
    result == 0 && info.fConnected.as_bool() && info.fAuthenticated.as_bool()
}

pub(crate) fn collect_overrides(
    base: &[Device],
    airpods_monitor: &mut airpods::Monitor,
    gatt_cache: &mut bas_gatt::Cache,
    huawei_cache: Option<&mut huawei::Cache>,
    edifier_cache: Option<&mut edifier::Monitor>,
    batch: &Batch,
    priority: bool,
) -> Overrides {
    let mut out = Overrides::default();
    gatt_cache.collect(base, &mut out, batch);
    airpods_monitor.collect(base, &mut out, batch);
    // 失败时可用旧快照展示系统电量，但不能据此发起连接。
    if let Some(cache) = huawei_cache {
        cache.collect(base, &mut out, batch);
    }
    if let Some(cache) = edifier_cache {
        cache.collect(base, &mut out, batch, priority);
    }
    xbox::collect_batteries(base, &mut out);
    out
}
