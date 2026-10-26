//! 显示器管理门面。
//!
//! 对外提供需求里要求的几组操作：开/关显示器、列出当前所有显示器、
//! 设置/读取主显示器、以及按"位于某块屏幕的左侧/右侧"来排布。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use crate::display::config::{default_config_path, DisplayConfig, PRIMARY_ORIGIN};
use crate::display::model::{resolve_name, sorted_names, DisplayMode, OutputInfo, Side};
use crate::display::niri::NiriBackend;

/// 显示管理入口。
///
/// 每次查询都直接问 niri，避免缓存与真实状态不一致；配置变更后立即落盘，
/// 这样服务被重启或显示器热插拔后仍能恢复用户设定的布局。
pub struct DisplayManager {
    backend: NiriBackend,
    config: DisplayConfig,
    config_path: PathBuf,
}

impl DisplayManager {
    /// 连接 niri 并加载磁盘上的配置。
    pub fn new() -> Result<Self> {
        Self::with_config_path(default_config_path())
    }

    pub fn with_config_path(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let backend = NiriBackend::connect()?;
        let config = DisplayConfig::load(&path)?;
        config.validate()?;
        Ok(Self {
            backend,
            config,
            config_path: path,
        })
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// 当前连接的所有显示器，按名称排序；关闭的显示器也在其中。
    pub fn outputs(&mut self) -> Result<Vec<OutputInfo>> {
        let outputs = self.backend.outputs()?;
        let mut list: Vec<OutputInfo> = outputs.into_values().collect();
        let order = sorted_names(list.iter().map(|o| o.name.clone()));
        list.sort_by_key(|o| {
            order
                .iter()
                .position(|name| name == &o.name)
                .unwrap_or(usize::MAX)
        });
        Ok(list)
    }

    /// 只返回处于开启状态的显示器。
    pub fn enabled_outputs(&mut self) -> Result<Vec<OutputInfo>> {
        Ok(self
            .outputs()?
            .into_iter()
            .filter(|o| o.enabled)
            .collect())
    }

    /// 当前主显示器（逻辑原点所在的那块屏幕）。
    pub fn primary(&mut self) -> Result<Option<OutputInfo>> {
        let mut enabled = self
            .outputs()?
            .into_iter()
            .filter(|o| o.enabled)
            .collect::<Vec<_>>();

        // 主显示器由我们自己的配置决定；配置缺失时退回"离原点最近"。
        if let Some(primary) = self.config.primary.clone() {
            if let Some(found) = enabled.iter().find(|o| o.name == primary) {
                return Ok(Some(found.clone()));
            }
        }

        Ok(enabled
            .drain(..)
            .min_by_key(|o| {
                o.logical
                    .map(|l| l.x.abs() as i64 + l.y.abs() as i64)
                    .unwrap_or(i64::MAX)
            }))
    }

    /// 开启指定显示器。
    ///
    /// 参数是显示器名（`eDP-1`、`HDMI-A-1`，大小写不敏感）。
    pub fn enable(&mut self, name: &str) -> Result<()> {
        self.set_enabled(name, true)
    }

    /// 关闭指定显示器。
    pub fn disable(&mut self, name: &str) -> Result<()> {
        self.set_enabled(name, false)
    }

    /// 开启或关闭指定显示器。
    ///
    /// 关闭时会同时把它从主显示器候选里剔除，避免主屏变成不可见。
    pub fn set_enabled(&mut self, name: &str, enabled: bool) -> Result<()> {
        let outputs = self.outputs()?;
        let name = self.resolve(&outputs, name)?;

        if enabled {
            self.backend.set_enabled(&name, true)?;
        } else {
            let enabled_count = outputs.iter().filter(|o| o.enabled).count();
            if outputs.iter().any(|o| o.name == name && o.enabled) && enabled_count <= 1 {
                bail!("`{name}` 是最后一块开启的屏幕，关闭后会没有可用输出");
            }
            if self.config.primary.as_deref() == Some(name.as_str()) {
                // 主屏被关掉，换一块开启的屏幕当主屏。
                let fallback = outputs
                    .iter()
                    .find(|o| o.enabled && o.name != name)
                    .map(|o| o.name.clone());
                self.config.primary = fallback;
            }
            self.backend.set_enabled(&name, false)?;
        }

        self.config
            .outputs
            .entry(name.clone())
            .or_default()
            .enabled = Some(enabled);
        self.persist()?;

        // 开关状态改变后重新读取，逻辑尺寸才准确，再按主屏重排。
        let outputs = self.outputs()?;
        self.apply_layout(&outputs)
    }

    /// 把指定显示器设为主显示器（逻辑坐标原点）。
    ///
    /// 会先确保它处于开启状态；其余屏幕按已保存的相对关系重新排布，
    /// 没有相对关系的会依次排到主屏右侧。
    pub fn set_primary(&mut self, name: &str) -> Result<()> {
        let outputs = self.outputs()?;
        let name = self.resolve(&outputs, name)?;

        let target = outputs
            .iter()
            .find(|o| o.name == name)
            .with_context(|| format!("未找到显示器 `{name}`"))?;
        if !target.enabled {
            self.set_enabled(&name, true)?;
        }

        self.config.primary = Some(name.clone());
        self.config
            .outputs
            .entry(name.clone())
            .or_default()
            .enabled = Some(true);
        self.persist()?;

        let outputs = self.outputs()?;
        self.apply_layout(&outputs)?;
        // 焦点也跟过去，符合"设为当前显示器"的直觉。
        let _ = self.backend.focus_output(&name);
        Ok(())
    }

    /// 把 `name` 摆到 `anchor` 的 `side` 一侧，例如：
    ///
    /// * `place("HDMI-A-1", Side::Left, "eDP-1")` —— HDMI 在 eDP 左边
    /// * `place("HDMI-A-1", Side::Right, "eDP-1")` —— HDMI 在 eDP 右边
    ///
    /// 两块屏幕都会按需要开启；布局会立即应用并保存。
    pub fn place(&mut self, name: &str, side: Side, anchor: &str) -> Result<()> {
        if name.trim() == anchor.trim() {
            bail!("不能把显示器摆到它自己旁边");
        }

        let outputs = self.outputs()?;
        let name = self.resolve(&outputs, name)?;
        let anchor = self.resolve(&outputs, anchor)?;

        for target in [&name, &anchor] {
            let info = outputs
                .iter()
                .find(|o| &o.name == target)
                .with_context(|| format!("未找到显示器 `{target}`"))?;
            if !info.enabled {
                self.set_enabled(target, true)?;
            }
        }

        self.config.set_relative(&name, side, &anchor);
        self.persist()?;

        let outputs = self.outputs()?;
        self.apply_layout(&outputs)
    }

    /// 按编号摆放，编号即 [`Self::outputs`] 的 1-based 序号。
    ///
    /// 对应需求里的"设置显示器编号 1 的左边是 2"这类操作。
    pub fn place_by_index(&mut self, name_index: usize, side: Side, anchor_index: usize) -> Result<()> {
        let outputs = self.outputs()?;
        let name = index_name(&outputs, name_index)?;
        let anchor = index_name(&outputs, anchor_index)?;
        self.place(&name, side, &anchor)
    }

    /// 设置显示器的显示模式。
    pub fn set_mode(&mut self, name: &str, mode: DisplayMode) -> Result<()> {
        let outputs = self.outputs()?;
        let name = self.resolve(&outputs, name)?;
        let info = outputs
            .iter()
            .find(|o| o.name == name)
            .with_context(|| format!("未找到显示器 `{name}`"))?;
        if !info.modes.contains(&mode) {
            bail!(
                "`{name}` 不支持模式 {mode}，可用模式: {}",
                info.modes
                    .iter()
                    .map(|m| m.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        self.backend.set_mode(&name, mode)?;
        self.config.outputs.entry(name).or_default().mode = Some(mode);
        self.persist()
    }

    /// 按分辨率设置模式；`refresh_mhz == 0` 时取该分辨率下刷新率最高的模式。
    ///
    /// 刷新率允许 1 Hz 的误差：显示器常把 60 Hz 上报成 60.004 或 59.940，
    /// 用户不会去写这些小数。
    pub fn set_mode_loose(&mut self, name: &str, requested: DisplayMode) -> Result<()> {
        let outputs = self.outputs()?;
        let name = self.resolve(&outputs, name)?;
        let info = outputs
            .iter()
            .find(|o| o.name == name)
            .with_context(|| format!("未找到显示器 `{name}`"))?;

        let same_resolution = || {
            info.modes
                .iter()
                .filter(|m| m.width == requested.width && m.height == requested.height)
        };

        let mode = if requested.refresh_mhz == 0 {
            same_resolution().max_by_key(|m| m.refresh_mhz).copied()
        } else {
            same_resolution()
                .map(|m| (*m, m.refresh_mhz.abs_diff(requested.refresh_mhz)))
                .filter(|(_, diff)| *diff <= 1000)
                .min_by_key(|(_, diff)| *diff)
                .map(|(m, _)| m)
        };

        let mode = mode.with_context(|| {
            format!(
                "`{name}` 不支持 {requested}，可用模式: {}",
                info.modes
                    .iter()
                    .map(|m| m.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;

        self.set_mode(&name, mode)
    }

    /// 让显示器恢复自动模式/自动缩放。
    pub fn set_auto(&mut self, name: &str) -> Result<()> {
        let outputs = self.outputs()?;
        let name = self.resolve(&outputs, name)?;
        self.backend.set_auto(&name)?;
        if let Some(entry) = self.config.outputs.get_mut(&name) {
            entry.mode = None;
            entry.scale = None;
        }
        self.persist()
    }

    /// 把焦点切到指定显示器。
    pub fn focus(&mut self, name: &str) -> Result<()> {
        let outputs = self.outputs()?;
        let name = self.resolve(&outputs, name)?;
        self.backend.focus_output(&name)
    }

    /// 从磁盘重新加载配置（外部修改配置后调用）。
    pub fn reload_config(&mut self) -> Result<()> {
        self.config = DisplayConfig::load(&self.config_path)?;
        self.config.validate()?;
        Ok(())
    }

    /// 应用"保存的布局"，用于启动和热插拔后恢复现场。
    ///
    /// 只会动当前已连接的显示器；配置里记录的、但已经拔掉的显示器会被保留，
    /// 下次接入时继续生效。
    pub fn apply_saved_layout(&mut self) -> Result<()> {
        let outputs = self.outputs()?;
        if outputs.is_empty() {
            return Ok(());
        }

        // 按配置恢复开关与模式。
        for output in &outputs {
            let Some(saved) = self.config.output(&output.name) else {
                continue;
            };
            if let Some(enabled) = saved.enabled {
                if enabled != output.enabled
                    && !(enabled == false && self.enabled_count(&outputs) <= 1)
                {
                    self.backend.set_enabled(&output.name, enabled)?;
                }
            }
        }

        // 开关状态变化后重新读一次，逻辑尺寸才准确。
        let outputs = self.outputs()?;
        for output in &outputs {
            let Some(saved) = self.config.output(&output.name) else {
                continue;
            };
            if output.enabled {
                if let Some(mode) = saved.mode {
                    if output.current_mode != Some(mode) && output.modes.contains(&mode) {
                        let _ = self.backend.set_mode(&output.name, mode);
                    }
                }
            }
        }

        let outputs = self.outputs()?;
        self.apply_layout(&outputs)
    }

    /// 计算并应用布局：主屏在原点，其余按相对关系或顺序排布。
    fn apply_layout(&mut self, outputs: &[OutputInfo]) -> Result<()> {
        let enabled: Vec<&OutputInfo> = outputs.iter().filter(|o| o.enabled).collect();
        if enabled.is_empty() {
            return Ok(());
        }

        let sizes: HashMap<String, (u32, u32)> = enabled
            .iter()
            .filter_map(|o| o.logical.map(|l| (o.name.clone(), (l.width, l.height))))
            .collect();

        let names: Vec<String> = enabled.iter().map(|o| o.name.clone()).collect();
        let primary = self
            .config
            .primary_or_default(names.iter())
            .filter(|p| sizes.contains_key(p));

        let mut positions = match &primary {
            Some(primary) => {
                let mut own = self.config.clone();
                own.primary = Some(primary.clone());
                own.resolve_layout(&sizes)
            }
            None => HashMap::new(),
        };

        // 没有相对关系的屏幕按 Windows 习惯顺次排到最右侧。
        if let Some(primary) = &primary {
            let mut right_edge = positions
                .iter()
                .map(|(name, (x, _))| {
                    x + sizes.get(name).map(|s| s.0 as i32).unwrap_or(0)
                })
                .max()
                .unwrap_or(0);

            // 保持稳定顺序：outputs 已经按名字排好，依次追加即可。
            for name in &names {
                if positions.contains_key(name) {
                    continue;
                }
                let width = sizes.get(name).map(|s| s.0 as i32).unwrap_or(0);
                if name == primary {
                    positions.insert(name.clone(), PRIMARY_ORIGIN);
                } else {
                    positions.insert(name.clone(), (right_edge, 0));
                    right_edge += width;
                }
            }
        }

        // 先摆主屏，再摆其余，避免中间状态互相挤动。
        let mut ordered_positions: Vec<(String, (i32, i32))> =
            positions.iter().map(|(k, v)| (k.clone(), *v)).collect();
        ordered_positions.sort_by_key(|(name, _)| {
            if Some(name) == primary.as_ref() {
                (0, name.clone())
            } else {
                (1, name.clone())
            }
        });

        for (name, (x, y)) in ordered_positions {
            let current = enabled.iter().find(|o| o.name == name).and_then(|o| o.logical);
            if current.map(|l| (l.x, l.y)) == Some((x, y)) {
                continue;
            }
            self.backend.set_position(&name, x, y)?;
        }

        Ok(())
    }

    fn enabled_count(&self, outputs: &[OutputInfo]) -> usize {
        outputs.iter().filter(|o| o.enabled).count()
    }

    fn persist(&self) -> Result<()> {
        self.config.save(&self.config_path)
    }

    /// 把用户输入的名字解析成真实的输出名，并给出可选的候选提示。
    fn resolve(&self, outputs: &[OutputInfo], query: &str) -> Result<String> {
        resolve_name(query, outputs.iter().map(|o| o.name.as_str())).ok_or_else(|| {
            anyhow::anyhow!(
                "未找到显示器 `{query}`，当前显示器: {}",
                outputs
                    .iter()
                    .map(|o| o.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
    }
}

fn index_name(outputs: &[OutputInfo], index: usize) -> Result<String> {
    if index == 0 {
        bail!("显示器编号从 1 开始");
    }
    outputs
        .get(index - 1)
        .map(|o| o.name.clone())
        .with_context(|| format!("没有编号为 {index} 的显示器，当前共 {} 块", outputs.len()))
}
