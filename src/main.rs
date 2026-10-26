use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};
use myserver::display::{DisplayManager, DisplayMode, Side};
use myserver::service;

/// 后台显示管理服务。
#[derive(Parser)]
#[command(name = "myserver", version, about = "显示器管理与热插拔守护进程")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 列出当前所有显示器（含已关闭的），编号可用于 layout。
    List,
    /// 仅列出处于开启状态的显示器。
    Enabled,
    /// 开启或关闭显示器。
    ///
    /// 例: myserver set HDMI-A-1 off
    Set {
        /// 显示器名，如 eDP-1、HDMI-A-1。
        output: String,
        /// on 开启，off 关闭。
        #[arg(value_enum)]
        state: OnOff,
    },
    /// 显示当前主显示器。
    Primary,
    /// 设置主显示器（逻辑坐标原点，类似 Windows 的"设为主显示器"）。
    SetPrimary {
        /// 显示器名，如 eDP-1、HDMI-A-1。
        output: String,
    },
    /// 把一块显示器摆到另一块的左侧/右侧/上方/下方。
    ///
    /// 例: myserver place HDMI-A-1 --side right --of eDP-1
    Place {
        /// 要移动的显示器。
        output: String,
        /// 位于参照显示器的哪一侧。
        #[arg(long, value_enum)]
        side: SideArg,
        /// 参照显示器。
        #[arg(long = "of")]
        anchor: String,
    },
    /// 用编号摆放，编号与 list 输出一致（从 1 开始）。
    ///
    /// 读作「1 的左边是 2」：把 2 号摆到 1 号的左侧。
    /// 例: myserver layout 1 left 2
    Layout {
        /// 作为参照的显示器编号（"谁的旁边"）。
        anchor: usize,
        /// 参照显示器的这一侧。
        #[arg(value_enum)]
        side: SideArg,
        /// 摆放到该侧的显示器编号。
        neighbor: usize,
    },
    /// 设置显示模式，如 1920x1080@120 或 1920x1080；auto 交给 niri 自动选择。
    Mode {
        /// 显示器名。
        output: String,
        /// 模式。
        mode: String,
    },
    /// 把焦点切到指定显示器。
    Focus {
        /// 显示器名。
        output: String,
    },
    /// 应用配置里保存的布局（不启动守护进程）。
    Apply,
    /// 启动守护进程，监听热插拔并自动恢复布局。
    Daemon {
        /// 输出更详细的日志。
        #[arg(long)]
        verbose: bool,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum OnOff {
    On,
    Off,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum SideArg {
    Left,
    Right,
    Above,
    Below,
}

impl From<SideArg> for Side {
    fn from(value: SideArg) -> Self {
        match value {
            SideArg::Left => Side::Left,
            SideArg::Right => Side::Right,
            SideArg::Above => Side::Above,
            SideArg::Below => Side::Below,
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("错误: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        None | Some(Command::List) => list(),
        Some(Command::Enabled) => enabled(),
        Some(Command::Set { output, state }) => {
            let mut manager = DisplayManager::new()?;
            manager.set_enabled(&output, matches!(state, OnOff::On))?;
            list()
        }
        Some(Command::Primary) => primary(),
        Some(Command::SetPrimary { output }) => {
            let mut manager = DisplayManager::new()?;
            manager.set_primary(&output)?;
            list()
        }
        Some(Command::Place {
            output,
            side,
            anchor,
        }) => {
            let mut manager = DisplayManager::new()?;
            manager.place(&output, side.into(), &anchor)?;
            list()
        }
        Some(Command::Layout {
            anchor,
            side,
            neighbor,
        }) => {
            let mut manager = DisplayManager::new()?;
            // "1 的左边是 2" 等价于"2 位于 1 的左边"。
            manager.place_by_index(neighbor, side.into(), anchor)?;
            list()
        }
        Some(Command::Mode { output, mode }) => {
            let mut manager = DisplayManager::new()?;
            if mode.eq_ignore_ascii_case("auto") {
                manager.set_auto(&output)?;
            } else {
                manager.set_mode_loose(&output, parse_mode(&mode)?)?;
            }
            list()
        }
        Some(Command::Focus { output }) => {
            let mut manager = DisplayManager::new()?;
            manager.focus(&output)
        }
        Some(Command::Apply) => {
            let mut manager = DisplayManager::new()?;
            manager.apply_saved_layout()?;
            list()
        }
        Some(Command::Daemon { verbose }) => {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            runtime.block_on(service::run(verbose))
        }
    }
}

fn list() -> Result<()> {
    let mut manager = DisplayManager::new()?;
    let primary = manager.primary()?.map(|o| o.name);
    for (index, output) in manager.outputs()?.iter().enumerate() {
        let state = if output.enabled { "on " } else { "off" };
        let marker = if Some(&output.name) == primary.as_ref() {
            "★"
        } else {
            " "
        };
        let geometry = output
            .logical
            .map(|l| format!("{}x{} @ {},{}", l.width, l.height, l.x, l.y))
            .unwrap_or_else(|| "-".to_string());
        println!(
            "{marker} {}. [{state}] {:<12} {:<42} {geometry}",
            index + 1,
            output.name,
            output.label()
        );
        if let Some(mode) = output.current_mode {
            println!("        current mode: {mode}");
        }
    }
    Ok(())
}

fn enabled() -> Result<()> {
    let mut manager = DisplayManager::new()?;
    for output in manager.enabled_outputs()? {
        let geometry = output
            .logical
            .map(|l| format!("{}x{} @ {},{}", l.width, l.height, l.x, l.y))
            .unwrap_or_else(|| "-".to_string());
        println!("{:<12} {:<42} {geometry}", output.name, output.label());
    }
    Ok(())
}

fn primary() -> Result<()> {
    let mut manager = DisplayManager::new()?;
    match manager.primary()? {
        Some(output) => {
            println!("{}", output.name);
            println!("  {}", output.label());
            if let Some(logical) = output.logical {
                println!(
                    "  {}x{} @ {},{} scale {}",
                    logical.width, logical.height, logical.x, logical.y, logical.scale
                );
            }
        }
        None => println!("没有已开启的显示器"),
    }
    Ok(())
}

/// 解析 `1920x1080@120` 或 `1920x1080` 形式的模式。
fn parse_mode(text: &str) -> Result<DisplayMode> {
    let (resolution, refresh) = match text.split_once('@') {
        Some((res, hz)) => (res, Some(hz)),
        None => (text, None),
    };
    let (width, height) = resolution
        .split_once(['x', 'X'])
        .ok_or_else(|| anyhow::anyhow!("模式格式应为 1920x1080@120，收到 `{text}`"))?;
    let refresh_mhz = match refresh {
        Some(hz) => (hz.trim().parse::<f64>()? * 1000.0).round() as u32,
        // 0 表示未指定，由 set_mode_loose 选同分辨率下的最高刷新率。
        None => 0,
    };
    Ok(DisplayMode {
        width: width.trim().parse()?,
        height: height.trim().parse()?,
        refresh_mhz,
    })
}
