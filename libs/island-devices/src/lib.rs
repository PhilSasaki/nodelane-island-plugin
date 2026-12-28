//! Bluetooth and audio endpoints, aggregated per physical device and per plugin VM.

mod apartment;
mod battery;
mod bt_ext;
mod discovery;
mod lua;
mod model;
mod usb;
mod watch;

use std::ffi::{CStr, CString, c_char, c_int};
use std::sync::Arc;
use windows::core::Result;

use apartment::Mta;
use model::Device;
use watch::{Queue, Watch};

type Post = extern "C" fn(u64, *const c_char, *const c_char, usize) -> c_int;
type Busy = extern "C" fn(u64);

#[derive(Clone, Copy)]
struct Host {
    plugin: u64,
    post: Post,
    begin: Busy,
    end: Busy,
}

impl Host {
    fn post(self, name: &CStr) {
        (self.post)(self.plugin, name.as_ptr(), std::ptr::null(), 0);
    }

    fn busy(self) -> BusyGuard {
        (self.begin)(self.plugin);
        BusyGuard(self)
    }
}

struct BusyGuard(Host);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        (self.0.end)(self.0.plugin);
    }
}

struct Module {
    host: Option<Host>,
    watch: Option<Watch>,
    queue: Queue,
    mta: Option<Arc<Mta>>,
    battery: Option<battery::Reader>,
}

impl Module {
    fn mta(&mut self) -> Result<Arc<Mta>> {
        match &self.mta {
            Some(mta) => Ok(mta.clone()),
            None => Ok(self.mta.insert(Mta::acquire()?).clone()),
        }
    }

    fn list(
        &mut self,
        refresh: bool,
        priority: bool,
        monitor_case: bool,
    ) -> Result<Arc<Vec<Device>>> {
        let base = self.watch.as_ref().and_then(Watch::snapshot);
        // 显式开启后台采集后，即使 watch 尚未就绪或启动失败，回执也只读取缓存。
        if self.battery.is_none() && (refresh || self.host.is_none()) {
            // 冷启动时系统可能正在初始化 COM，不在插件消息泵上等待 MTA。
            self.battery = Some(battery::Reader::start(self.mta.clone(), self.host)?);
        }
        if let Some(reader) = &mut self.battery {
            return reader.list(base, refresh, priority, monitor_case);
        }
        if let Some(snapshot) = base {
            return Ok(snapshot);
        }
        // 未启用电量采集的旧调用者仍可同步取得首次列表。
        let _busy = self.host.map(Host::busy);
        discovery::list(self.mta()?).map(Arc::new)
    }

    fn subscribe(&mut self, name: CString) -> std::result::Result<(), String> {
        let host = self.host.ok_or("missing Island native API")?;
        if let Some(watch) = &self.watch {
            watch.subscribe(name);
        } else {
            let _busy = host.busy();
            let mta = self.mta().map_err(|e| e.to_string())?;
            self.watch =
                Some(Watch::start(host, self.queue.clone(), name, mta).map_err(|e| e.to_string())?);
        }
        Ok(())
    }

    fn cancel(&mut self, name: &CStr) {
        if self
            .watch
            .as_ref()
            .is_some_and(|watch| watch.unsubscribe(name))
        {
            self.watch = None;
        }
    }
}
