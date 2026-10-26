//! 后台服务主循环：订阅 udev 热插拔，事件发生后重新应用保存的布局。

use std::time::Duration;

use anyhow::{Context, Result};

use crate::display::watcher;
use crate::display::DisplayManager;

/// 热插拔后等待多久再动手：显示器上电、EDID 读取和 niri 建好输出都需要时间。
const SETTLE: Duration = Duration::from_millis(1500);
/// 事件合并窗口。
const DEBOUNCE: Duration = Duration::from_millis(400);
/// 单次事件触发后最多重试几次（显示器刚插上时 niri 可能还没列出来）。
const MAX_ATTEMPTS: u32 = 5;

/// 启动守护进程，阻塞直到收到 SIGINT/SIGTERM。
pub async fn run(verbose: bool) -> Result<()> {
    let mut manager = DisplayManager::new()?;
    log(verbose, format!("配置路径: {}", manager.config_path().display()));

    let mut hotplug = watcher::spawn(DEBOUNCE)?;
    log(verbose, "已订阅 udev 的 DRM 连接器事件，等待热插拔…");

    // 启动时先把保存的布局应用一遍，保证开机状态一致。
    if let Err(err) = manager.apply_saved_layout() {
        eprintln!("启动时应用布局失败: {err:#}");
    }
    print_outputs(&mut manager, verbose)?;

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("注册 SIGTERM 失败")?;

    loop {
        tokio::select! {
            event = hotplug.recv() => {
                let Some(event) = event else {
                    eprintln!("udev 事件流已关闭，服务退出");
                    break;
                };
                log(
                    verbose,
                    format!("热插拔: {} {}", event.output, event.kind),
                );
                // 等显示器上电、EDID 读完、niri 建好输出，再重新读状态。
                tokio::time::sleep(SETTLE).await;
                if let Err(err) = apply_with_retry(&mut manager).await {
                    eprintln!("热插拔后应用布局失败: {err:#}");
                }
                print_outputs(&mut manager, verbose)?;
            }
            _ = tokio::signal::ctrl_c() => {
                log(verbose, "收到 SIGINT，退出");
                break;
            }
            _ = sigterm.recv() => {
                log(verbose, "收到 SIGTERM，退出");
                break;
            }
        }
    }

    Ok(())
}

async fn apply_with_retry(manager: &mut DisplayManager) -> Result<()> {
    let mut last_err = None;
    for attempt in 1..=MAX_ATTEMPTS {
        match manager.apply_saved_layout() {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                if attempt < MAX_ATTEMPTS {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
    }
    Err(last_err.expect("至少尝试过一次"))
}

fn print_outputs(manager: &mut DisplayManager, verbose: bool) -> Result<()> {
    if !verbose {
        return Ok(());
    }
    let primary = manager.primary()?.map(|o| o.name);
    for output in manager.outputs()? {
        let state = if output.enabled { "on " } else { "off" };
        let geometry = output
            .logical
            .map(|l| format!("{}x{} @ {},{}", l.width, l.height, l.x, l.y))
            .unwrap_or_else(|| "-".to_string());
        let marker = if Some(&output.name) == primary.as_ref() {
            "*"
        } else {
            " "
        };
        println!("{marker} [{state}] {:<12} {:<40} {geometry}", output.name, output.label());
    }
    Ok(())
}

fn log(verbose: bool, message: impl std::fmt::Display) {
    if verbose {
        println!("[myserver] {message}");
    }
}
