//! 在订阅所在的 STA 接收 BLE 断开事件，先于设备句柄释放。
use super::{disconnect, typed_handler};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use windows::{
    Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothLEDevice},
    Foundation::TypedEventHandler,
    core::IInspectable,
};

pub(super) struct Connection {
    device: Arc<BluetoothLEDevice>,
    handler: TypedEventHandler<BluetoothLEDevice, IInspectable>,
    token: i64,
}

fn observe(status: Option<BluetoothConnectionStatus>, lost: &AtomicBool, on_loss: &dyn Fn()) {
    // 查询状态失败不足以证明断开。重新连接必须重新验证设备，不能复活旧会话。
    if status == Some(BluetoothConnectionStatus::Disconnected) && !lost.swap(true, Ordering::AcqRel)
    {
        on_loss();
    }
}

impl Connection {
    pub(super) fn listen(
        device: &BluetoothLEDevice,
        lost: Arc<AtomicBool>,
        on_loss: Arc<dyn Fn() + Send + Sync>,
    ) -> Option<Self> {
        // typed_handler 不传递 sender。用弱引用读取已注册设备的本地连接状态，
        // 避免设备通过事件委托反向持有自身。
        let device = Arc::new(device.clone());
        let source = Arc::downgrade(&device);
        let check = move || {
            if !lost.load(Ordering::Acquire)
                && let Some(device) = source.upgrade()
            {
                observe(device.ConnectionStatus().ok(), &lost, on_loss.as_ref());
            }
        };
        let handler = typed_handler::<BluetoothLEDevice, IInspectable>({
            let check = check.clone();
            move |_| {
                check();
                Ok(())
            }
        });
        let Ok(token) = device.ConnectionStatusChanged(&handler) else {
            disconnect(&handler);
            return None;
        };
        let connection = Self {
            device,
            handler,
            token,
        };
        // 补上最后一次身份确认与注册成功之间可能错过的断开。
        check();
        Some(connection)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // 先使委托中的 Weak 失效，避免撤销订阅期间重入旧会话。
        let device = Arc::make_mut(&mut self.device);
        let _ = device.RemoveConnectionStatusChanged(self.token);
        disconnect(&self.handler);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn only_a_confirmed_disconnect_wakes_once_and_reconnection_cannot_revive_the_session() {
        let lost = AtomicBool::new(false);
        let wakes = Cell::new(0);
        let wake = || {
            assert!(lost.load(Ordering::Acquire));
            wakes.set(wakes.get() + 1);
        };
        let connected = Some(BluetoothConnectionStatus::Connected);
        let disconnected = Some(BluetoothConnectionStatus::Disconnected);
        for status in [None, connected] {
            observe(status, &lost, &wake);
        }
        assert!(!lost.load(Ordering::Acquire));
        assert_eq!(wakes.get(), 0);
        for status in [disconnected, disconnected, None, connected, disconnected] {
            observe(status, &lost, &wake);
        }
        assert!(lost.load(Ordering::Acquire));
        assert_eq!(wakes.get(), 1);
    }
}
