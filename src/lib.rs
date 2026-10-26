//! myserver —— 后台显示管理服务。
//!
//! 目前实现基于 niri 的显示器管理：查询、开关、主显示器、相对位置排布，
//! 以及通过 udev 监听热插拔后自动重新应用保存的布局。

pub mod display;
pub mod service;
