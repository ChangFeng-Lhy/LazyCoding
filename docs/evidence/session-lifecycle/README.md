# 远程终端会话生命周期同步证据

本目录记录 2026-12-27 在真实 `SessionManager`、`/ws`、`/ws/events`、`/api/remote/sessions` 和 Chromium 双客户端上完成的复现、原型对照与端到端验收。所有测试服务使用隔离的 `MYSERVER_CONFIG_DIR` 和动态端口，不触碰正在运行的用户实例。

## 1. 修改前问题复现

`before.json` 来自实际运行的 Rust 服务、一个本机工作台标签页、一个第二个本机标签页和一个 LAN `/remote` 浏览器页：

- 远程浏览器通过真实 `/ws` 创建会话后，服务端 `/api/remote/sessions` 有 `id=1` 和 `id=2` 两个会话；
- 两个本机标签页的 DOM 都只有一个终端，均没有出现 `id=2`；
- 本机页只打开了两个终端数据 `/ws`，没有打开 `/ws/events`；
- 远程页的 `/ws/events` 只收到 `ready`、`session_renamed` 和 `exited`，没有创建或结束的集合增量；
- 远程创建会话执行改名后，只有服务端清单变化，本机列表仍不出现该项。

根因不是单一“少发了一个回调”，而是本机工作台终端列表、远程页会话数组和服务端 `SessionManager` 是互不关联的三份状态。

## 2. 候选方案原型对照

`prototype-harness.mjs` 在隔离的真实 Rust 服务上，用 Chromium 本机 origin 和 LAN `/remote` origin 两个页面执行同一组创建、改名、结束、断线和故障注入。`prototype-comparison.json` 是本次实测输出。

| 候选方案 | 正常事件到可见延迟（创建/改名/结束平均） | 断线或暂停后的收敛 | 丢事件、重复、乱序 | 实现复杂度（客户端约） | 结论 |
| --- | --- | --- | --- | --- | --- |
| 1 秒定期拉取 | `1171 / 987 / 982 ms` | 暂停轮询后恢复，实测 `1994 ms`（后台标签页还会被浏览器定时器节流） | 以服务端 ID 为键替换快照，不会被重复事件污染，但事件延迟高 | 约 28 行 | 正确但体验不够，不适合作为主通道 |
| 生命周期事件广播（无修订号） | 首帧后约 `1–2 ms`；首连接冷启动约 `40 ms` | 显式重连后取快照约 `3 ms` | 将结束前的 upsert 乱序重放会复活幽灵项；丢弃 upsert 后直到显式重连才修复 | 约 52 行 | 延迟好，但不满足最终一致 |
| epoch + revision 增量事件 + 快照修复 | `1.5 / 2.5 / 2 ms` | 重连快照实测 `43 ms`；修订号缺口触发 resync，实测 `3 ms` | 重复 upsert、旧改名、结束后的迟到 upsert 均被拒绝；最后一个静默丢失事件由 10 秒安全快照在 `9895 ms` 内兜底 | 约 92 行 | 选中并实现 |

原型使用的 10 秒安全快照不是主同步通道：实时性来自 `/ws/events` 的版本化增量；快照负责首次连接、重连、服务端广播缓冲溢出、客户端检测到修订号缺口，以及“最后一个事件静默丢失且没有后续修订号可检测”的兜底。

## 3. 实现后的端到端验收

`frontend/tests/e2e/sessionLifecycle.e2e.mjs` 启动隔离 Rust 服务和 Chromium，通过真实页面 UI 执行：

- 两个同源本机工作台标签页共享同一项目和一个本机会话；
- LAN `/remote` 页面使用 Android 手机 UA，经 UI 配对后从下拉框选择“新建终端”；
- 远程创建后，两个本机标签页无需刷新都出现该终端，且本机当前选中终端没有被擅自切换；
- 使用相同 `createRequestId` 再次通过 `/ws` 创建，拿到相同服务端 session ID，不产生重复项；
- 本机 UI 重命名，另一个本机标签页和手机页面实时更新；
- 让本机标签页 2 的事件 WebSocket 实际上线断开；断开期间远程创建并改名新会话、本机结束旧会话；标签页 2 恢复后通过 `/ws/events` 快照补齐新增项并移除幽灵项；
- 本机 UI 结束新会话，两个本机标签页和手机页面最终移除该会话；
- 记录每个页面实际收到的 `ready`、`session_snapshot`、`session_upsert`、`session_removed` 帧，核对 `epoch`、`revision` 和集合收敛。

本次 `e2e-result.json` 实测：

| 指标 | 结果 |
| --- | --- |
| 手机创建后本机可见（无刷新） | `26 ms` |
| 本机改名到手机页面可见 | `210 ms` |
| 事件 WebSocket 断开后重连收敛 | `67 ms` |
| 结束操作到两端移除 | `76 ms` |
| 重复 `createRequestId` | 复用同一 session ID `2` |
| 两个本机标签页最终集合 | 相同 |
| 浏览器实际集合帧 | 三个页面均观察到 `session_snapshot`、`session_upsert`、`session_removed` |

该 E2E 使用真实 Chromium 页面与真实 Rust 服务，但没有替代真实 iOS Safari / Android Chrome 设备验收；本次没有声称完成真实设备验收。

## 4. 复跑方式

```sh
cargo test
npm --prefix frontend test
npm --prefix frontend run build
MYSERVER_E2E_SKIP_BUILD=1 \
MYSERVER_E2E_OUTPUT=docs/evidence/session-lifecycle/e2e-result.json \
npm --prefix frontend run test:e2e
```

E2E 默认会自动执行 `cargo build` 和 `npm run build`；已经构建时可设置 `MYSERVER_E2E_SKIP_BUILD=1`。测试脚本会动态选择端口，通过 `MYSERVER_LAN_PORT` 让隔离实例的 LAN 监听避开正在运行的服务。

## 5. 尚待产品所有者决定

实现只选择了“不打扰、不抢焦点”的最小默认行为，没有擅自增加视觉提示或自动切换：

1. 远程创建后本机：仅追加到终端列表（当前） / 自动选中但不聚焦 / 自动选中并聚焦 / 自动连接 PTY。切换或聚焦会打断当前工作，但能让新终端更显眼。
2. 远程创建提示：无提示（当前） / 非模态 toast / 静默状态条 / 声音提示。提示会增加可见性，也会增加视觉噪声。
3. 新终端排序：追加到末尾且不重排已有手动顺序（当前） / 按服务端创建 ID / 按名称 / 最近活动置顶。排序会影响现有手动拖拽顺序和跨标签页一致性。
