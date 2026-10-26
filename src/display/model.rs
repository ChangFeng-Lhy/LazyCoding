//! 与具体后端无关的显示器数据模型。

use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// 屏幕相对另一块屏幕的摆放方向，对应 Windows 显示设置里的"左侧/右侧/上方/下方"。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

impl Side {
    /// 反方向，用于把 "B 在 A 的左边" 换算出 "A 在 B 的右边"。
    pub fn opposite(self) -> Self {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Above => Side::Below,
            Side::Below => Side::Above,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
            Side::Above => "above",
            Side::Below => "below",
        }
    }
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Side {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "left" => Ok(Side::Left),
            "right" => Ok(Side::Right),
            "above" | "top" => Ok(Side::Above),
            "below" | "bottom" => Ok(Side::Below),
            other => Err(format!(
                "未知方向 `{other}`，可用值: left / right / above / below"
            )),
        }
    }
}

/// 一个可用的显示模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayMode {
    pub width: u16,
    pub height: u16,
    /// 刷新率，单位毫赫兹（niri 的原始单位）。
    pub refresh_mhz: u32,
}

impl DisplayMode {
    pub fn refresh_hz(&self) -> f64 {
        self.refresh_mhz as f64 / 1000.0
    }
}

impl fmt::Display for DisplayMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}@{:.3}", self.width, self.height, self.refresh_hz())
    }
}

/// 显示器在合成器逻辑坐标系里的位置与尺寸。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LogicalGeometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

/// 单块显示器的完整信息快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputInfo {
    pub name: String,
    pub make: String,
    pub model: String,
    pub serial: Option<String>,
    /// 物理尺寸，单位毫米。
    pub physical_size_mm: Option<(u32, u32)>,
    /// 是否处于开启状态（映射到了逻辑输出）。
    pub enabled: bool,
    pub modes: Vec<DisplayMode>,
    /// 显示器上报的首选模式。
    pub preferred_mode: Option<DisplayMode>,
    pub current_mode: Option<DisplayMode>,
    pub vrr_supported: bool,
    pub vrr_enabled: bool,
    /// 关闭的显示器没有逻辑几何信息。
    pub logical: Option<LogicalGeometry>,
}

impl OutputInfo {
    /// 用于 UI 展示的短名称，例如 `HKC G24H1 (HDMI-A-1)`。
    pub fn label(&self) -> String {
        let make_model = format!("{} {}", self.make.trim(), self.model.trim());
        let make_model = make_model.trim();
        if make_model.is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", make_model, self.name)
        }
    }

    /// 优先使用显示器上报的首选模式，没有则退回第一个可用模式。
    pub fn best_mode(&self) -> Option<DisplayMode> {
        self.preferred_mode.or_else(|| self.modes.first().copied())
    }
}

/// DRM 连接器名（如 `card1-eDP-1`）和 Wayland 输出名（如 `eDP-1`）之间的换算。
///
/// niri 的输出名不带 `cardN-` 前缀；udev 事件里只有带前缀的连接器名。
pub fn connector_to_output_name(connector: &str) -> &str {
    match connector.split_once('-') {
        Some((prefix, rest)) if prefix.starts_with("card") => rest,
        _ => connector,
    }
}

/// 从 sysfs 的 `/sys/class/drm/card1-eDP-1` 路径中取出输出名。
pub fn output_name_from_syspath(syspath: &Path) -> Option<String> {
    let file_name = syspath.file_name()?.to_str()?;
    let name = connector_to_output_name(file_name);
    // 纯粹的 card0/card1 目录不是连接器。
    if name.is_empty() || name == file_name && !file_name.contains('-') {
        return None;
    }
    Some(name.to_string())
}

/// 大小写不敏感地匹配用户输入的显示器名，返回真实名字。
///
/// 同时支持 `HDMI-1`、`hdmi-a-1`、`hdmi-a-1` 这类写法。
pub fn resolve_name<'a, I>(query: &str, names: I) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let query = query.trim();
    let mut names: Vec<&str> = names.into_iter().collect();

    if let Some(exact) = names.iter().find(|n| **n == query) {
        return Some((*exact).to_string());
    }
    if let Some(ci) = names.iter().find(|n| n.eq_ignore_ascii_case(query)) {
        return Some((*ci).to_string());
    }

    // 允许只写连接器类型前缀，例如用 "hdmi" 匹配唯一的 HDMI-A-1。
    // 用前缀而不是包含匹配，避免 "dp" 命中 "eDP-1"。
    let lowered = query.to_ascii_lowercase();
    names.retain(|n| n.to_ascii_lowercase().starts_with(&lowered));
    names.sort_unstable();
    match names.as_slice() {
        [only] => Some((*only).to_string()),
        _ => None,
    }
}

/// 输出名的稳定排序键：内屏优先，其次 DP、HDMI，最后按名称与编号。
///
/// 这个顺序决定 `myserver list` 里的编号，从而决定 layout 命令里的 1/2/3。
pub fn sorted_names<I, S>(names: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    fn rank(name: &str) -> u8 {
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("edp") {
            0
        } else if lower.starts_with("dp") {
            1
        } else if lower.starts_with("hdmi") {
            2
        } else {
            3
        }
    }

    fn index(name: &str) -> u32 {
        name.rsplit_once('-')
            .and_then(|(_, idx)| idx.parse().ok())
            .unwrap_or(0)
    }

    let mut names: Vec<String> = names.into_iter().map(|s| s.as_ref().to_string()).collect();
    names.sort_by(|a, b| {
        (rank(a), index(a), a.to_ascii_lowercase()).cmp(&(
            rank(b),
            index(b),
            b.to_ascii_lowercase(),
        ))
    });
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_card_prefix() {
        assert_eq!(connector_to_output_name("card1-eDP-1"), "eDP-1");
        assert_eq!(connector_to_output_name("card0-HDMI-A-1"), "HDMI-A-1");
        assert_eq!(connector_to_output_name("eDP-1"), "eDP-1");
    }

    #[test]
    fn resolves_names_case_insensitively() {
        let names = ["eDP-1", "HDMI-A-1"];
        assert_eq!(resolve_name("hdmi-a-1", names).as_deref(), Some("HDMI-A-1"));
        assert_eq!(resolve_name("eDP-1", names).as_deref(), Some("eDP-1"));
        assert_eq!(resolve_name("edp", names).as_deref(), Some("eDP-1"));
        assert_eq!(resolve_name("hdmi", names).as_deref(), Some("HDMI-A-1"));
        assert_eq!(resolve_name("card0", names), None);
    }

    #[test]
    fn sorts_internal_first_then_dp_then_hdmi() {
        let names = ["HDMI-A-1", "eDP-1", "DP-3", "DP-1"];
        assert_eq!(sorted_names(names), vec!["eDP-1", "DP-1", "DP-3", "HDMI-A-1"]);
    }

    #[test]
    fn opposite_side() {
        assert_eq!(Side::Left.opposite(), Side::Right);
        assert_eq!(Side::Above.opposite(), Side::Below);
    }
}
