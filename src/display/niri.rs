//! niri 合成器的 IPC 后端。
//!
//! 所有对显示的写操作都通过 `Request::Output` 发送，niri 会以临时的方式应用，
//! 不会写回 niri 自己的配置文件。

use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use niri_ipc::{
    ConfiguredMode, ConfiguredPosition, ModeToSet, OutputAction, PositionToSet, Request,
    Response, ScaleToSet,
};
use niri_ipc::socket::Socket;

use crate::display::model::{DisplayMode, LogicalGeometry, OutputInfo};

/// 一条到 niri 的长连接。
///
/// niri 的 socket 是请求-应答式的；这里保持一条连接复用，避免每次操作都重新建连。
pub struct NiriBackend {
    socket: Socket,
}

impl NiriBackend {
    /// 连接当前会话的 niri 实例（依赖 `NIRI_SOCKET` 环境变量）。
    pub fn connect() -> Result<Self> {
        let socket = Socket::connect()
            .context("无法连接 niri IPC，请确认在 niri 会话内运行且 NIRI_SOCKET 已设置")?;
        Ok(Self { socket })
    }

    /// 所有已连接的显示器，key 为输出名（如 `eDP-1`）。
    ///
    /// 关闭的显示器同样会返回，只是 `enabled == false` 且没有逻辑几何信息。
    pub fn outputs(&mut self) -> Result<HashMap<String, OutputInfo>> {
        let response = self.request(Request::Outputs)?;
        let Response::Outputs(outputs) = response else {
            bail!("niri 返回了意外的响应: {response:?}");
        };

        Ok(outputs
            .into_values()
            .map(|output| {
                let modes = output
                    .modes
                    .iter()
                    .map(|m| DisplayMode {
                        width: m.width,
                        height: m.height,
                        refresh_mhz: m.refresh_rate,
                    })
                    .collect::<Vec<_>>();

                let preferred_mode = output
                    .modes
                    .iter()
                    .find(|m| m.is_preferred)
                    .map(|m| DisplayMode {
                        width: m.width,
                        height: m.height,
                        refresh_mhz: m.refresh_rate,
                    });

                let current_mode = output.current_mode.and_then(|idx| modes.get(idx).copied());
                let logical = output.logical.map(|logical| LogicalGeometry {
                    x: logical.x,
                    y: logical.y,
                    width: logical.width,
                    height: logical.height,
                    scale: logical.scale,
                });

                (
                    output.name.clone(),
                    OutputInfo {
                        name: output.name,
                        make: output.make,
                        model: output.model,
                        serial: output.serial,
                        physical_size_mm: output.physical_size,
                        enabled: output.current_mode.is_some() && logical.is_some(),
                        modes,
                        preferred_mode,
                        current_mode,
                        vrr_supported: output.vrr_supported,
                        vrr_enabled: output.vrr_enabled,
                        logical,
                    },
                )
            })
            .collect())
    }

    /// 开启或关闭显示器。
    pub fn set_enabled(&mut self, output: &str, enabled: bool) -> Result<()> {
        let action = if enabled {
            OutputAction::On
        } else {
            OutputAction::Off
        };
        self.apply(output, action)
    }

    /// 把显示器放到指定的逻辑坐标。
    pub fn set_position(&mut self, output: &str, x: i32, y: i32) -> Result<()> {
        self.apply(
            output,
            OutputAction::Position {
                position: PositionToSet::Specific(ConfiguredPosition { x, y }),
            },
        )
    }

    /// 设置显示模式，`refresh_hz` 为 `None` 时让 niri 按分辨率自动挑选。
    pub fn set_mode(&mut self, output: &str, mode: DisplayMode) -> Result<()> {
        self.apply(
            output,
            OutputAction::Mode {
                mode: ModeToSet::Specific(ConfiguredMode {
                    width: mode.width,
                    height: mode.height,
                    refresh: Some(mode.refresh_hz()),
                }),
            },
        )
    }

    /// 让 niri 自动选择位置、模式与缩放。
    pub fn set_auto(&mut self, output: &str) -> Result<()> {
        self.apply(
            output,
            OutputAction::Position {
                position: PositionToSet::Automatic,
            },
        )?;
        self.apply(
            output,
            OutputAction::Mode {
                mode: ModeToSet::Automatic,
            },
        )?;
        self.apply(
            output,
            OutputAction::Scale {
                scale: ScaleToSet::Automatic,
            },
        )
    }

    /// 把键盘焦点切到指定显示器上（用于"设为当前显示器"）。
    pub fn focus_output(&mut self, output: &str) -> Result<()> {
        let response = self.request(Request::Action(niri_ipc::Action::FocusMonitor {
            output: output.to_string(),
        }))?;
        if !matches!(response, Response::Handled) {
            bail!("聚焦显示器 `{output}` 失败: {response:?}");
        }
        Ok(())
    }

    fn apply(&mut self, output: &str, action: OutputAction) -> Result<()> {
        let response = self.request(Request::Output {
            output: output.to_string(),
            action,
        })?;

        match response {
            Response::Handled => Ok(()),
            Response::OutputConfigChanged(change) => match change {
                niri_ipc::OutputConfigChanged::Applied => Ok(()),
                niri_ipc::OutputConfigChanged::OutputWasMissing => {
                    bail!("显示器 `{output}` 当前未连接，改动会在接入后生效")
                }
            },
            other => bail!("niri 返回了意外的响应: {other:?}"),
        }
    }

    fn request(&mut self, request: Request) -> Result<Response> {
        match self.socket.send(request)? {
            Ok(response) => Ok(response),
            Err(message) => bail!("niri 报错: {message}"),
        }
    }
}
