//! udev 热插拔监听。
//!
//! 订阅 `drm` 子系统的 `drm_connector` 事件；显示器接入/拔出时内核会发
//! `add`/`remove`，部分场景（如切换输入源、DP 重训练）只有 `change`。
//! 这里把三种都视为热插拔信号，并做去抖——一次插拔往往会在几十毫秒内
//! 产生好几个事件。

use std::collections::HashSet;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use udev::{EventType, MonitorBuilder};

/// 一次热插拔信号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotplug {
    /// 触发事件的输出名（如 `HDMI-A-1`）。
    pub output: String,
    pub kind: HotplugKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotplugKind {
    Connected,
    Disconnected,
    Changed,
}

impl HotplugKind {
    fn from_event(event: EventType) -> Option<Self> {
        match event {
            EventType::Add => Some(HotplugKind::Connected),
            EventType::Remove => Some(HotplugKind::Disconnected),
            // DRM 连接器状态变化（插入/拔出/输入源切换）都走 change。
            EventType::Change => Some(HotplugKind::Changed),
            _ => None,
        }
    }
}

impl std::fmt::Display for HotplugKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HotplugKind::Connected => f.write_str("connected"),
            HotplugKind::Disconnected => f.write_str("disconnected"),
            HotplugKind::Changed => f.write_str("changed"),
        }
    }
}

/// 启动监听线程，返回热插拔事件流。
///
/// `debounce` 是合并窗口：窗口内同一显示器的多次事件只保留一条，
/// 避免一次插拔触发多轮重新配置。
pub fn spawn(debounce: Duration) -> Result<UnboundedReceiver<Hotplug>> {
    let monitor = MonitorBuilder::new()
        .context("创建 udev monitor 失败")?
        .match_subsystem_devtype("drm", "drm_connector")
        .context("设置 udev 过滤器失败")?
        .listen()
        .context("启动 udev 监听失败（通常需要加入 video 组或相应权限）")?;

    let (tx, rx) = unbounded_channel();
    thread::Builder::new()
        .name("udev-hotplug".to_string())
        .spawn(move || run(monitor, tx, debounce))
        .context("启动 udev 监听线程失败")?;

    Ok(rx)
}

fn run(socket: udev::MonitorSocket, tx: UnboundedSender<Hotplug>, debounce: Duration) {
    use std::os::unix::io::AsRawFd;

    let fd = socket.as_raw_fd();
    let mut pending: Vec<Hotplug> = Vec::new();
    let mut last_event: Option<Instant> = None;

    loop {
        // 用 poll 等待事件，同时留出超时以便把攒下的事件 flush 出去。
        let timeout_ms = if pending.is_empty() {
            500
        } else {
            let elapsed = last_event.map(|t| t.elapsed()).unwrap_or_default();
            debounce.saturating_sub(elapsed).as_millis().min(500) as i32
        };

        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pollfd, 1, timeout_ms.max(0)) };

        if rc > 0 {
            // 一次可能有多条排队事件，全部读空。
            for event in socket.iter() {
                let Some(kind) = HotplugKind::from_event(event.event_type()) else {
                    continue;
                };
                let Some(name) = output_name(&event) else {
                    continue;
                };
                pending.push(Hotplug { output: name, kind });
                last_event = Some(Instant::now());
            }
        } else if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            eprintln!("udev 监听出错，停止监听: {err}");
            return;
        }

        let expired = last_event
            .map(|t| t.elapsed() >= debounce)
            .unwrap_or(false);
        if !pending.is_empty() && (expired || rc == 0) {
            for hotplug in flush(&mut pending) {
                if tx.send(hotplug).is_err() {
                    // 接收端已关闭，服务正在退出。
                    return;
                }
            }
        }
    }
}

/// 合并同一显示器的重复事件，保留最新一条。
fn flush(pending: &mut Vec<Hotplug>) -> Vec<Hotplug> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<Hotplug> = Vec::new();
    for hotplug in pending.drain(..).rev() {
        if seen.insert(hotplug.output.clone()) {
            out.push(hotplug);
        }
    }
    out.reverse();
    out
}

fn output_name(event: &udev::Event) -> Option<String> {
    // 优先用 syspath 的文件名（card1-eDP-1），去掉 card 前缀得到输出名。
    if let Some(name) = crate::display::model::output_name_from_syspath(event.syspath()) {
        return Some(name);
    }
    // 其次用 DRM 提供的连接器名属性。
    event
        .property_value("CONNECTOR_NAME")
        .and_then(|v| v.to_str())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flush_keeps_latest_per_output() {
        let mut pending = vec![
            Hotplug {
                output: "HDMI-A-1".into(),
                kind: HotplugKind::Disconnected,
            },
            Hotplug {
                output: "eDP-1".into(),
                kind: HotplugKind::Changed,
            },
            Hotplug {
                output: "HDMI-A-1".into(),
                kind: HotplugKind::Connected,
            },
        ];
        let flushed = flush(&mut pending);
        assert_eq!(flushed.len(), 2);
        assert_eq!(
            flushed
                .iter()
                .find(|h| h.output == "HDMI-A-1")
                .map(|h| h.kind),
            Some(HotplugKind::Connected)
        );
        assert!(pending.is_empty());
    }
}
