//! 漫步者 X5 Pro。经典蓝牙负责音频，低功耗蓝牙的独立服务提供分耳电量。
//! 原始型号、已连接配对地址和厂商广播必须同时匹配。可在原采集线程上订阅后续状态。
//! 公开协议与实测来源见 docs/modules/system.md。
mod gatt;
mod monitor;
mod pacing;
mod protocol;

pub(crate) use monitor::{Cases, Monitor};

use super::{BtDeviceOverride, Overrides};
use crate::{
    battery::Batch,
    model::{Device, DeviceParts, Kind, is_edifier_x5_pro},
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

// 常规刷新复用最近一分钟的有效结果。仓状态通知和优先查询不受缓存期限限制。
const INTERVAL: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(120);
// 经典端点与 GATT 不一定同时可用，首次查询失败也允许下一轮正常刷新重试。
const SCAN_RETRY: Duration = Duration::from_secs(15);
// 实测从开始监听到收到电量需 5.64 秒。额外余量只供 X5 Pro 使用，并由本轮所有耳机共享。
pub(crate) const EXTRA_BUDGET: Duration = Duration::from_millis(1500);
const GATT_RESERVE: Duration = Duration::from_secs(3);
const MAX_SCAN: Duration = Duration::from_secs(4);

fn scan_window(remaining: Duration) -> Option<Duration> {
    let window = remaining.checked_sub(GATT_RESERVE)?.min(MAX_SCAN);
    (window >= Duration::from_millis(250)).then_some(window)
}

enum Probe {
    NotReady,
    Finished(Option<DeviceParts>),
}

fn target(device: &Device) -> Option<u64> {
    if !device.connected
        || !device.bluetooth
        || device.kind != Kind::Headphones
        || !is_edifier_x5_pro(&device.name)
    {
        return None;
    }
    device
        .classic_address
        .filter(|a| (1..0xffff_ffff_ffff).contains(a))
}

// 同址端点在重新配对时可能短暂属于两个容器。归属不明时等下一份快照。
fn owner(base: &[Device], address: u64) -> Option<&Device> {
    let mut matching = base.iter().filter(|d| target(d) == Some(address));
    let first = matching.next()?;
    matching.all(|d| d.id == first.id).then_some(first)
}

fn reading(parts: DeviceParts) -> Option<BtDeviceOverride> {
    if parts.is_empty() {
        return None;
    }
    // 不拿充电盒替代耳机总电量，也不把整机充电状态分配给各部件。
    let battery = [parts.left, parts.right]
        .into_iter()
        .flatten()
        .map(|p| p.battery)
        .min();
    Some(BtDeviceOverride {
        battery,
        parts: Some(parts),
        ..Default::default()
    })
}

struct Entry {
    id: String,
    next: Instant,
    value: Option<BtDeviceOverride>,
}

#[derive(Default)]
pub(crate) struct Cache(BTreeMap<u64, Entry>);

impl Cache {
    fn collect_with(
        &mut self,
        base: &[Device],
        out: &mut Overrides,
        batch: &Batch,
        now: Instant,
        priority: bool,
        mut query: impl FnMut(u64, &Batch) -> Probe,
    ) {
        self.0
            .retain(|address, entry| owner(base, *address).is_some_and(|d| d.id == entry.id));
        for address in base.iter().filter_map(target) {
            let Some(device) = owner(base, address) else {
                continue;
            };
            // 出仓时可能根本没收到离线快照，手动刷新也应能在开盒时读取新仓电量。
            let previous = self.0.get(&address);
            if (priority || previous.is_none_or(|e| e.next <= now))
                && batch.remaining().and_then(scan_window).is_some()
            {
                let (value, delay) = match query(address, batch) {
                    Probe::NotReady => (None, SCAN_RETRY),
                    Probe::Finished(parts) => {
                        let value = parts.and_then(reading);
                        let delay = if value.is_some() {
                            INTERVAL
                        } else if !priority && previous.is_some_and(|e| e.value.is_none()) {
                            RETRY
                        } else {
                            SCAN_RETRY
                        };
                        (value, delay)
                    }
                };
                if batch.stopped() {
                    return;
                }
                // 强制重查失败或预算耗尽时不回放上一连接的实时读数。
                self.0.remove(&address);
                if value.is_some()
                    || batch
                        .remaining()
                        .is_some_and(|d| d >= Duration::from_millis(150))
                {
                    self.0.insert(
                        address,
                        Entry {
                            id: device.id.clone(),
                            next: now + delay,
                            value,
                        },
                    );
                }
            } else if priority {
                self.0.remove(&address);
            }
            if let Some(e) = self.0.get(&address)
                && now < e.next
                && let Some(value) = &e.value
            {
                out.by_classic.insert(address, value.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests;
