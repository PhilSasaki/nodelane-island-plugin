//! 在现有采集 STA 上等待 X5 Pro 的推送。仅对已订阅的通道补查，不重复搜索设备。
use super::{
    Batch, Cache, Device, DeviceParts, EXTRA_BUDGET, Entry, INTERVAL, Overrides, Probe, gatt,
    owner,
    pacing::{Origin, Pacing},
    protocol::Status,
    reading, target,
};
use crate::apartment::Event;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const TAIL: Duration = Duration::from_millis(1500);
const LIMIT: usize = 32;
type Callback = Arc<dyn Fn(Status, Origin) + Send + Sync>;
// 每个订阅独享。失联后只允许转入一次收尾状态，释放时立即令旧回调失效。
type Gate = Arc<Subscription>;

#[derive(Default)]
struct Subscription {
    until: OnceLock<Instant>,
    pacing: Mutex<Pacing>,
}

impl Subscription {
    fn pacing(&self) -> std::sync::MutexGuard<'_, Pacing> {
        self.pacing.lock().expect("X5 subscription lock")
    }
}

// 即使 watch 已先通知断开，也要把最后一个有效的仓值交给插件。
#[derive(Default)]
pub(crate) struct Cases(VecDeque<(String, u8)>);

impl Cases {
    fn remember(&mut self, id: &str, value: u8) {
        if id.trim().is_empty() || !(1..=100).contains(&value) {
            return;
        }
        self.0.retain(|(key, _)| key != id);
        if self.0.len() == LIMIT {
            self.0.pop_front();
        }
        self.0.push_back((id.into(), value));
    }

    pub(crate) fn merge(&mut self, other: Self) {
        for (id, level) in other.0 {
            self.remember(&id, level);
        }
    }

    pub(crate) fn take(&mut self) -> VecDeque<(String, u8)> {
        std::mem::take(&mut self.0)
    }
}

#[derive(Default)]
struct Incoming {
    // 连续推送只保留最新分耳快照，另记期间的有效仓值，二者能在同一回调内先后出现。
    parts: BTreeMap<u64, (String, DeviceParts)>,
    cases: Cases,
}

#[derive(Clone)]
struct Receiver {
    incoming: Arc<Mutex<Incoming>>,
    wake: Event,
}

impl Receiver {
    fn discard_live(&self, address: u64) {
        // 失联前的最后一帧可留作仓历史，但不能恢复已经失效的分耳快照。
        self.incoming
            .lock()
            .expect("X5 frame lock")
            .parts
            .remove(&address);
    }

    fn callback(&self, address: u64, id: String, gate: &Gate) -> Callback {
        let receiver = self.clone();
        let gate = Arc::downgrade(gate);
        Arc::new(move |state, origin| {
            let Some(gate) = gate.upgrade() else {
                return;
            };
            let now = Instant::now();
            let parts = state.parts;
            let until = gate.until.get();
            if let Some(end) = until {
                if now >= *end || parts.case.is_none_or(|p| !(1..=100).contains(&p.battery)) {
                    return;
                }
            } else {
                // 先逐帧处理触发和取消，再合并显示快照。不能漏掉同批中间的有效仓值。
                gate.pacing().observe(now, state, origin);
            }
            if parts.is_empty() {
                // 只有状态变化，没有电量。唤醒后检查是否需要补查，不更改已有读数。
                let _ = receiver.wake.signal();
                return;
            }
            // 回调和取走数据都在同一 STA，锁内没有 COM 调用。
            let Ok(mut pending) = receiver.incoming.try_lock() else {
                return;
            };
            if let Some(case) = parts.case {
                pending.cases.remember(&id, case.battery);
            }
            if until.is_none()
                && (pending.parts.len() < LIMIT || pending.parts.contains_key(&address))
            {
                pending.parts.insert(address, (id.clone(), parts));
            }
            drop(pending);
            let _ = receiver.wake.signal();
        })
    }
}

trait Link {
    fn lost(&self) -> bool;
    fn query(&self, batch: &Batch) -> Option<DeviceParts>;
    fn close(self, batch: &Batch);
}

impl Link for gatt::Session {
    fn lost(&self) -> bool {
        self.lost()
    }
    fn query(&self, batch: &Batch) -> Option<DeviceParts> {
        self.query(batch)
    }
    fn close(self, batch: &Batch) {
        self.close(batch);
    }
}

struct Active<T> {
    id: String,
    gate: Gate,
    link: T,
}

// AEP 的断开事件可能先于已在途的通知。仅保留本地回调，释放时由 Drop 解绑，
// 不再调用 query 或会写回 CCCD 的 close。
struct Tail<T> {
    id: String,
    expires: Instant,
    _gate: Gate,
    _link: T,
}

struct Links<T> {
    active: BTreeMap<u64, Active<T>>,
    tails: BTreeMap<u64, Tail<T>>,
    receiver: Receiver,
    enabled: bool,
}

impl<T: Link> Links<T> {
    fn retire(&mut self, address: u64, id: String, gate: Gate, link: T) {
        self.receiver.discard_live(address);
        let expires = Instant::now() + TAIL;
        let _ = gate.until.set(expires);
        if self.tails.len() == LIMIT
            && let Some((&oldest, _)) = self.tails.iter().min_by_key(|(_, t)| t.expires)
        {
            self.tails.remove(&oldest);
        }
        self.tails.insert(
            address,
            Tail {
                id,
                expires,
                _gate: gate,
                _link: link,
            },
        );
    }

    fn cancelled(&mut self, batch: &Batch) -> bool {
        if !batch.stopped() {
            return false;
        }
        self.tails.clear();
        self.active.clear();
        *self.receiver.incoming.lock().expect("X5 frame lock") = Incoming::default();
        true
    }

    fn lost(&mut self, address: u64, batch: &Batch) {
        if !self.cancelled(batch)
            && let Some(entry) = self.active.remove(&address)
        {
            self.retire(address, entry.id, entry.gate, entry.link);
        }
    }

    fn invalidate_lost(&self, cache: &mut Cache) {
        // 全量刷新和 BLE 断开可能同时唤醒。先撤回旧读数，避免关闭监听后继续命中成功缓存。
        for (address, entry) in &self.active {
            if entry.link.lost() {
                self.receiver.discard_live(*address);
                if let Some(old) = cache.0.get_mut(address) {
                    old.value = None;
                    old.next = Instant::now() + super::SCAN_RETRY;
                }
            }
        }
    }

    fn reconcile(&mut self, base: &[Device], enabled: bool, batch: &Batch) {
        self.enabled = enabled;
        if self.cancelled(batch) {
            return;
        }
        let connected = |address, id: &str| owner(base, address).is_some_and(|d| d.id == id);
        let replaced = |address, id: &str| {
            // 同容器的音频或 LE 端点可能仍在线。只有在线的经典蓝牙端点能取代旧订阅。
            base.iter().any(|d| {
                d.connected
                    && d.classic_address
                        .is_some_and(|a| a == address || d.id == id)
            })
        };
        let now = Instant::now();
        self.tails
            .retain(|address, tail| enabled && now < tail.expires && !replaced(*address, &tail.id));
        for (address, entry) in self
            .active
            .extract_if(.., |address, entry| {
                !enabled || entry.link.lost() || !connected(*address, &entry.id)
            })
            .collect::<Vec<_>>()
        {
            let same = connected(address, &entry.id);
            if enabled && (!replaced(address, &entry.id) || same && entry.link.lost()) {
                self.retire(address, entry.id, entry.gate, entry.link);
            } else {
                drop(entry.gate);
                if !enabled && same && !entry.link.lost() {
                    // 仍是同一副耳机。关闭之前已送达的读数要同时更新快照和仓历史，
                    // 否则下次渲染可能从旧快照把仓值写回去。
                    entry.link.close(batch);
                } else {
                    self.receiver.discard_live(address);
                }
            }
        }
    }

    fn connect(
        &mut self,
        address: u64,
        id: &str,
        batch: &Batch,
        subscribe: impl FnOnce(u64, &Batch, Callback) -> Result<T, Probe>,
    ) -> Probe {
        // 只有下一份在线快照能结束收尾，同批的重复端点不能发起重连。
        if self.cancelled(batch)
            || self.tails.contains_key(&address)
            || self.tails.values().any(|tail| tail.id == id)
        {
            return Probe::NotReady;
        }
        // 新快照确认的同一设备才复用通道。失联后等待下一轮重新确认身份。
        if let Some(entry) = self.active.get_mut(&address) {
            if entry.id != id {
                return Probe::NotReady;
            }
            if !entry.link.lost()
                && let Some(parts) = entry.link.query(batch)
            {
                return Probe::Finished(Some(parts));
            }
            self.lost(address, batch);
            return Probe::NotReady;
        }
        if batch.remaining().and_then(super::scan_window).is_none() {
            return Probe::NotReady;
        }
        let gate = Gate::default();
        let link = match subscribe(
            address,
            batch,
            self.receiver.callback(address, id.into(), &gate),
        ) {
            Ok(link) => link,
            Err(error) => {
                // 注册通知期间也可能收到原始状态。保留有效仓值，失败的连接不提供实时分耳。
                drop(gate);
                self.receiver.discard_live(address);
                return error;
            }
        };
        let parts = link.query(batch);
        if self.cancelled(batch) {
            return Probe::NotReady;
        }
        if self.enabled && parts.is_none() {
            self.retire(address, id.into(), gate, link);
        } else if self.enabled && parts.is_some() && self.active.len() < LIMIT {
            self.active.insert(
                address,
                Active {
                    id: id.into(),
                    gate,
                    link,
                },
            );
        } else {
            link.close(batch);
            if parts.is_none() {
                self.receiver.discard_live(address);
            }
        }
        Probe::Finished(parts)
    }

    fn next(&self) -> Option<Instant> {
        if self.active.values().any(|entry| entry.link.lost()) {
            return Some(Instant::now());
        }
        self.active
            .values()
            .filter_map(|entry| entry.gate.pacing().next())
            .chain(self.tails.values().map(|tail| tail.expires))
            .min()
    }

    fn drain(&mut self) -> Incoming {
        std::mem::take(&mut *self.receiver.incoming.lock().expect("X5 frame lock"))
    }

    fn check(&mut self, now: Instant, batch: &Batch) -> Option<u64> {
        if self.cancelled(batch) {
            return None;
        }
        self.tails.retain(|_, tail| now < tail.expires);
        if let Some((&address, _)) = self.active.iter().find(|(_, entry)| entry.link.lost()) {
            self.lost(address, batch);
            return Some(address);
        }
        // 每次只处理最早到期的一副，停止或全量刷新不会排在多副耳机之后。
        let (address, entry, _) = self
            .active
            .iter()
            .filter_map(|(&address, entry)| Some((address, entry, entry.gate.pacing().next()?)))
            .min_by_key(|(_, _, due)| *due)?;
        if batch.remaining().is_none() || !entry.gate.pacing().take_due(now) {
            return None;
        }
        // 不持锁调用 COM，query 等待时会同步派发通知并可能取消剩余补查。
        if entry.link.query(batch).is_some() {
            entry.gate.pacing().answered(Instant::now());
            return None;
        }
        self.lost(address, batch);
        Some(address)
    }
}

pub(crate) struct Monitor {
    cache: Cache,
    links: Links<gatt::Session>,
}

impl Monitor {
    pub(crate) fn new(wake: Event) -> Self {
        Self {
            cache: Cache::default(),
            links: Links {
                active: BTreeMap::new(),
                tails: BTreeMap::new(),
                enabled: false,
                receiver: Receiver {
                    incoming: Arc::default(),
                    wake,
                },
            },
        }
    }

    pub(crate) fn configure(&mut self, base: &[Device], enabled: bool, batch: &Batch) {
        if !self.links.enabled && enabled {
            self.cache.0.clear();
        }
        self.links.invalidate_lost(&mut self.cache);
        self.links.reconcile(base, enabled, batch);
        if enabled {
            // 设备 ID 或地址变化时不能用旧会话的成功缓存阻止重新订阅。
            self.cache.0.retain(|address, entry| {
                entry.value.is_none() || self.links.active.contains_key(address)
            });
        }
    }

    pub(crate) fn collect(
        &mut self,
        base: &[Device],
        out: &mut Overrides,
        batch: &Batch,
        priority: bool,
    ) {
        let extended = Batch {
            stop: batch.stop.clone(),
            deadline: batch.deadline + EXTRA_BUDGET,
        };
        let wake = self.links.receiver.wake.clone();
        self.cache.collect_with(
            base,
            out,
            &extended,
            Instant::now(),
            priority,
            |address, batch| {
                let Some(device) = owner(base, address) else {
                    return Probe::NotReady;
                };
                self.links
                    .connect(address, &device.id, batch, |address, batch, callback| {
                        gatt::subscribe(address, batch, callback, wake.clone())
                    })
            },
        );
    }

    pub(crate) fn next(&self) -> Option<Instant> {
        self.links.next()
    }

    pub(crate) fn listening(&self) -> bool {
        !self.links.active.is_empty()
    }

    pub(crate) fn check(&mut self, batch: &Batch, out: &mut Overrides) -> bool {
        let Some(address) = self.links.check(Instant::now(), batch) else {
            return false;
        };
        self.cache.0.remove(&address);
        out.by_classic.remove(&address).is_some()
    }

    pub(crate) fn drain(&mut self, base: &[Device], out: &mut Overrides) -> (bool, Cases) {
        apply(self.links.drain(), &mut self.cache, base, out)
    }
}

fn apply(
    incoming: Incoming,
    cache: &mut Cache,
    base: &[Device],
    out: &mut Overrides,
) -> (bool, Cases) {
    let mut changed = false;
    for (address, (id, parts)) in incoming.parts {
        if owner(base, address).is_none_or(|d| d.id != id) {
            continue;
        }
        let Some(value) = reading(parts) else {
            continue;
        };
        if out.by_classic.get(&address) != Some(&value) {
            out.by_classic.insert(address, value.clone());
            changed = true;
        }
        cache.0.insert(
            address,
            Entry {
                id,
                next: Instant::now() + INTERVAL,
                value: Some(value),
            },
        );
    }
    // 先回仓再取出的两帧可以在同一次唤醒内到达，最终分耳值可能恰好没变。
    changed |= incoming.cases.0.iter().any(|(id, level)| {
        !base
            .iter()
            .find(|d| &d.id == id)
            .and_then(target)
            .and_then(|address| out.by_classic.get(&address)?.parts?.case)
            .is_some_and(|case| case.battery == *level)
    });
    (changed, incoming.cases)
}

#[cfg(test)]
mod tests;
