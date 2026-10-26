//! 显示器管理。
//!
//! 对上层暴露 [`DisplayManager`]，内部由 niri IPC 后端、持久化配置和 udev
//! 热插拔监听三部分组成。

mod config;
mod manager;
mod model;
mod niri;
pub mod watcher;

pub use config::{default_config_path, DisplayConfig, OutputConfig, Position};
pub use manager::DisplayManager;
pub use model::{
    resolve_name, sorted_names, DisplayMode, LogicalGeometry, OutputInfo, Side,
};
