//! 持久化的显示器配置。
//!
//! niri 的 `niri msg output` 只做临时修改，重启或重载配置就丢了；热插拔后
//! niri 又可能按自己的规则重新排布。因此服务需要自己记住"想要的样子"，
//! 在事件发生后重新应用。

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::display::model::DisplayMode;

/// 主显示器在逻辑坐标系中的位置，与 Windows 一致，主屏左上角为原点。
pub const PRIMARY_ORIGIN: (i32, i32) = (0, 0);

/// 一块显示器的期望配置。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OutputConfig {
    /// `None` 表示沿用当前/自动状态。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<DisplayMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
}

/// "B 在 A 的左侧/右侧/上方/下方" 这样的相对摆放关系。
///
/// 用相对关系而不是绝对坐标，是因为热插拔后逻辑尺寸可能变化，
/// 相对关系能保证重新计算后依然是用户想要的方向。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    /// 参照的显示器名。
    pub relative_to: String,
    /// 本显示器位于参照显示器的哪一侧。
    pub side: crate::display::model::Side,
}

/// 完整的显示器配置。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DisplayConfig {
    /// 主显示器名；未设置时取第一块开启的显示器。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<String>,
    /// 每块显示器的期望配置，key 为输出名。
    #[serde(default)]
    pub outputs: HashMap<String, OutputConfig>,
    /// 相对摆放关系，key 为本显示器名。
    #[serde(default)]
    pub layout: HashMap<String, Position>,
}

/// 默认配置路径：`$XDG_CONFIG_HOME/myserver/display.json`。
pub fn default_config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("myserver").join("display.json")
}

impl DisplayConfig {
    /// 从磁盘读取；文件不存在时返回空配置而不是报错。
    pub fn load(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => {
                return Err(err).with_context(|| format!("读取配置 {} 失败", path.display()))
            }
        };
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_json::from_str(&text)
            .with_context(|| format!("解析配置 {} 失败", path.display()))
    }

    /// 原子写入磁盘（先写临时文件再 rename），避免中断留下半个文件。
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("创建配置目录 {} 失败", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text).with_context(|| format!("写入 {} 失败", tmp.display()))?;
        fs::rename(&tmp, path)
            .with_context(|| format!("保存配置到 {} 失败", path.display()))?;
        Ok(())
    }

    pub fn output(&self, name: &str) -> Option<&OutputConfig> {
        self.outputs.get(name)
    }

    /// 记录"`output` 位于 `relative_to` 的 `side` 一侧"。
    ///
    /// 只保存这一条声明关系，反向关系在 [`Self::resolve_layout`] 里推导，
    /// 否则一块屏幕同时被两条关系引用时会互相覆盖。
    ///
    /// 若新关系会与已有关系构成环（例如先设了"HDMI 在 eDP 左边"，
    /// 现在又设"eDP 在 HDMI 上方"），会先删掉闭合环的那条旧关系，
    /// 否则 BFS 可能沿旧关系算出用户不想要的位置。
    pub fn set_relative(
        &mut self,
        output: &str,
        side: crate::display::model::Side,
        relative_to: &str,
    ) {
        self.layout.insert(
            output.to_string(),
            Position {
                relative_to: relative_to.to_string(),
                side,
            },
        );

        // 沿 anchor -> ... 的方向走，找到指向 output 的那条边并删除。
        let mut cursor = relative_to.to_string();
        for _ in 0..self.layout.len() + 1 {
            let Some(position) = self.layout.get(&cursor) else {
                break;
            };
            if position.relative_to == output {
                self.layout.remove(&cursor);
                break;
            }
            cursor = position.relative_to.clone();
        }
    }

    /// 根据相对关系和每块屏幕的逻辑尺寸算出绝对坐标。
    ///
    /// `sizes` 提供每块屏幕的逻辑宽高；主显示器固定在 [`PRIMARY_ORIGIN`]。
    /// 与主显示器没有连通路径的屏幕不会出现在结果里。
    pub fn resolve_layout(
        &self,
        sizes: &HashMap<String, (u32, u32)>,
    ) -> HashMap<String, (i32, i32)> {
        let mut positions: HashMap<String, (i32, i32)> = HashMap::new();
        let Some(primary) = self.primary_or_default(sizes.keys()) else {
            return positions;
        };
        if !sizes.contains_key(&primary) {
            return positions;
        }

        positions.insert(primary.clone(), PRIMARY_ORIGIN);

        // 从主屏出发按相对关系 BFS，逐个确定位置。关系可能以当前屏幕为
        // 目标声明（A 在 B 左边），也可能以当前屏幕为参照声明（B 在 A 右边），
        // 两个方向都要看。
        let mut queue: VecDeque<String> = VecDeque::from([primary]);
        let mut visited: HashSet<String> = HashSet::new();
        visited.insert(queue[0].clone());

        while let Some(current) = queue.pop_front() {
            let Some(current_pos) = positions.get(&current).copied() else {
                continue;
            };
            let Some(current_size) = sizes.get(&current).copied() else {
                continue;
            };

            for (name, relation) in &self.layout {
                // 情形一：name 相对于 current 摆放。
                if relation.relative_to == current && !visited.contains(name) {
                    if let Some(size) = sizes.get(name).copied() {
                        positions.insert(
                            name.clone(),
                            place_beside(current_pos, current_size, size, relation.side),
                        );
                        visited.insert(name.clone());
                        queue.push_back(name.clone());
                    }
                }
                // 情形二：current 相对于 name 摆放，则 name 在 current 的反方向。
                if name == &current && !visited.contains(&relation.relative_to) {
                    let other = &relation.relative_to;
                    if let Some(size) = sizes.get(other).copied() {
                        positions.insert(
                            other.clone(),
                            place_beside(current_pos, current_size, size, relation.side.opposite()),
                        );
                        visited.insert(other.clone());
                        queue.push_back(other.clone());
                    }
                }
            }
        }

        positions
    }

    /// 主显示器：配置里指定的那块，否则取排序后的第一块。
    pub fn primary_or_default<'a, I>(&self, available: I) -> Option<String>
    where
        I: IntoIterator<Item = &'a String>,
    {
        let names: Vec<&String> = available.into_iter().collect();
        if let Some(primary) = &self.primary {
            if let Some(found) = names.iter().find(|n| ***n == *primary) {
                return Some((*found).clone());
            }
            // 配置的主屏不在当前连接列表里，退回到默认。
        }
        let sorted = crate::display::model::sorted_names(names.iter().map(|n| n.as_str()));
        sorted.into_iter().next()
    }

    /// 如果配置里记录的屏幕已经不在，清理掉相关条目，避免配置无限膨胀。
    pub fn prune_unknown(&mut self, present: &HashSet<String>) {
        self.outputs.retain(|name, _| present.contains(name));
        self.layout
            .retain(|name, rel| present.contains(name) && present.contains(&rel.relative_to));
        if let Some(primary) = &self.primary {
            if !present.contains(primary) {
                self.primary = None;
            }
        }
    }

    /// 校验相对关系不会形成环（BFS 走不到主屏的会被 resolve_layout 忽略，
    /// 这里只拦截自我参照这种明显错误）。
    pub fn validate(&self) -> Result<()> {
        for (name, rel) in &self.layout {
            if name == &rel.relative_to {
                bail!("显示器 `{name}` 不能相对于自己摆放");
            }
        }
        Ok(())
    }
}

/// 把一块尺寸为 `size` 的屏幕摆到 `anchor_pos`/`anchor_size` 的某一侧。
fn place_beside(
    anchor_pos: (i32, i32),
    anchor_size: (u32, u32),
    size: (u32, u32),
    side: crate::display::model::Side,
) -> (i32, i32) {
    match side {
        crate::display::model::Side::Left => (anchor_pos.0 - size.0 as i32, anchor_pos.1),
        crate::display::model::Side::Right => (anchor_pos.0 + anchor_size.0 as i32, anchor_pos.1),
        crate::display::model::Side::Above => (anchor_pos.0, anchor_pos.1 - size.1 as i32),
        crate::display::model::Side::Below => (anchor_pos.0, anchor_pos.1 + anchor_size.1 as i32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::model::Side;

    fn sizes() -> HashMap<String, (u32, u32)> {
        HashMap::from([
            ("eDP-1".to_string(), (1920, 1080)),
            ("HDMI-A-1".to_string(), (1920, 1080)),
            ("DP-1".to_string(), (2560, 1440)),
        ])
    }

    #[test]
    fn layout_places_relative_neighbors() {
        let mut config = DisplayConfig {
            primary: Some("eDP-1".to_string()),
            ..Default::default()
        };
        config.set_relative("HDMI-A-1", Side::Right, "eDP-1");
        config.set_relative("DP-1", Side::Below, "HDMI-A-1");

        let positions = config.resolve_layout(&sizes());
        assert_eq!(positions.get("eDP-1"), Some(&(0, 0)));
        assert_eq!(positions.get("HDMI-A-1"), Some(&(1920, 0)));
        assert_eq!(positions.get("DP-1"), Some(&(1920, 1080)));
    }

    #[test]
    fn left_side_uses_negative_coordinates() {
        let mut config = DisplayConfig {
            primary: Some("eDP-1".to_string()),
            ..Default::default()
        };
        config.set_relative("HDMI-A-1", Side::Left, "eDP-1");

        let positions = config.resolve_layout(&sizes());
        assert_eq!(positions.get("HDMI-A-1"), Some(&(-1920, 0)));
    }

    #[test]
    fn primary_falls_back_to_first_sorted_name() {
        let config = DisplayConfig::default();
        let names: Vec<String> = sizes().into_keys().collect();
        assert_eq!(
            config.primary_or_default(names.iter()).as_deref(),
            Some("eDP-1")
        );
    }

    #[test]
    fn prune_removes_missing_outputs() {
        let mut config = DisplayConfig {
            primary: Some("HDMI-A-1".to_string()),
            ..Default::default()
        };
        config.set_relative("HDMI-A-1", Side::Right, "eDP-1");
        config.outputs.insert("eDP-1".into(), OutputConfig::default());

        let present = HashSet::from(["eDP-1".to_string()]);
        config.prune_unknown(&present);

        assert!(config.primary.is_none());
        assert!(config.layout.is_empty());
        assert_eq!(config.outputs.len(), 1);
    }

    #[test]
    fn rejects_self_reference() {
        let mut config = DisplayConfig::default();
        config.layout.insert(
            "eDP-1".into(),
            Position {
                relative_to: "eDP-1".into(),
                side: Side::Left,
            },
        );
        assert!(config.validate().is_err());
    }
}
