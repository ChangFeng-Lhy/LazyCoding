# 阶段 1 架构评估

## 状态与资源所有权

| 状态 | A 共享 Session 与窄 Windows adapter | B Windows runtime 位于共享 Session API 后 |
| --- | --- | --- |
| session ID、cwd、label、请求去重、revision、registry | `SessionManager` | `SessionManager` |
| PTY master、reader、writer、history、序号、viewport | 共享 `Session` | Windows runtime 持有 PTY。共享层需要 reader/writer/resize 接口，且需明确 history 与 viewport 所在侧 |
| Job handle、host 参数、ready/resume、accounting | Windows adapter 与 `ProcessJob` 持有每个 session 的资源 | Windows runtime |
| 等待与终态 | Session 等附于 PTY 的 host child。host 等 shell 或 server。Session 串行化清理及终态事件 | Windows runtime 等 host、shell 和 Job，再通过新接口通知 Session 终态 |
| ready、input、resize、attach、events | 共享 `ws.rs` 与 Session | 共享 `ws.rs` 与 Session façade |
| 调用方 API | spawn 接收 PTY slave/program/cwd，返回 child/killer 和清理报告来源 | 需要 spawn、数据流、resize、退出通知、清理及诊断 bridge |
| 故障诊断与测试 | 握手错误在 adapter，终态/幂等在共享层。分别断言 host/server 故障和 WS 修订 | 可把 Windows 异常集中在 runtime。需额外测试 runtime 回调与共享注册、重连、重复 end 的排序 |

```mermaid
flowchart LR
  subgraph A[架构 A]
    A1[xterm 与 WebSocket] --> A2[共享 Session 与 PTY I/O]
    A2 --> A3[平台 spawn 与 cleanup]
    A3 --> A4[Windows host 与 Job]
  end
  subgraph B[架构 B]
    B1[xterm 与 WebSocket] --> B2[共享 Session API]
    B2 --> B3[Windows runtime 与 I/O bridge]
    B3 --> B4[ConPTY、host 与 Job]
  end
```

A 的实现位于 `src/platform/session_process.rs`。`Session::spawn` 保留 PTY 创建、reader、writer 与 history，调用 adapter 建立平台进程归属。Windows `ProcessJob` 持有唯一长期 Job handle、accounting 与幂等清理结果。Windows host 保留 suspended shell → assign → ready → resume 的时序。显式 end 和自然退出在共享 Session 路径收口并发布一次终态。Linux 保留 Unix 前台进程组收口。详细行为验收按 B01–B13 独立计算。

两种方案都可使用现有 portable-pty API。改动前的原生 Job 测试已证明 host 能启动受 Job 管理的 shell，清理后代且处理 host/server 故障。本轮原型在同一共享 PTY/Session 路径解决了 CMD Ctrl+C。B 的 runtime bridge 对此故障没有额外作用。保留 B 作为可复现的 Session/adapter 所有权或终态排序问题出现时的备选。

## 原生 Ctrl+C 实验

环境为 2026-12-29 的 Windows 11 build 26200.9457、`x86_64-pc-windows-msvc`、rustc 1.101.0，由 SSH 非交互会话启动。初次精确复现的 `CONIN$` + `WriteConsoleInputW` 返回成功，ping 仍在运行，Job active count 为 2，测试退出 101。原始输出见 [首次复现](../../../log/windows-reuse/windows-ctrl-c-first-20261229.log)。

对照实验固定 CMD、`ping.exe -t 127.0.0.1`、看到首条 `TTL=` 回复、Job count 为 2、随后最多等待 5 秒。唯一变化为发送手段以及是否在 `CreateProcessW` 前清除继承的 Ctrl+C 忽略标志。退出 0 的用例同时核对 shell 后续命令与 Job residual 0。

| 发送手段 | 保留继承标志 | 创建 shell 前清除 |
| --- | --- | --- |
| 普通 ETX `0x03` | 101，active count 2 | 0 |
| Win32 CSI key down/up | 101，active count 2 | 0 |
| host `GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0)` | 101，active count 2 | 0 |
| host `CONIN$` 四条 key records | 101，active count 2 | 101，active count 2 |

复现差分时对 `pty_host.rs` 中 `configure_console` 的 `SetConsoleCtrlHandler(None, 0)` 进行单独开关，保留 per-process handler。每次重新构建 host，再跑下列回归。完整实验 stdout 和退出码见 [原生对照日志](../../../log/windows-reuse/windows-ctrl-c-experiments-20261229.log)。

```powershell
cargo build --bins
cargo test --bin myserver session::tests::native_conpty_cmd_ctrl_c_stops_foreground_command_and_preserves_shell -- --exact --nocapture
```

选用原有 xterm → WebSocket `input` → `Session::write` → portable-pty writer。平台差异收敛在 host 创建 shell 前的 console 初始化。移除了实验用的 WebSocket interrupt 消息、host 请求线程和键盘记录注入。xterm 与 portable-pty 依赖版本沿用原实现。MSVC 的全量结果、浏览器覆盖及手工场景列在最终报告。


## 2026-12-29 执行结果

Windows/MSVC 最终全量 103 个服务端测试、11 个 host 测试通过。CMD、Windows PowerShell 5.1、PowerShell 7.4.13 与 Git Bash 输出拆分构造的中文标记，原生 resize 后的 PTY 尺寸为 120×40，清理后各自 Job residual 为 0。CMD Ctrl+C、20 轮后代回收、自然退出、host/server 故障均通过。[MSVC 日志](../../../log/windows-reuse/windows-msvc-rust-20261229.log)

用户工作区位于 HOME 外，浏览器测试用现有本机 API 授权独立的 Windows 验收快照。xterm 5.5 的 Ctrl+V 走浏览器默认 paste，复用 xterm 的 paste listener。真实 Chromium 已覆盖 ConPTY ready、无选区 Ctrl+C、一次粘贴和复制。Linux 对应测试通过。[Windows 浏览器](../../../log/windows-reuse/windows-browser-20261229.log) [Linux 门禁](../../../log/windows-reuse/linux-gates-20261229.log)

阶段 1 的 B01–B11 在冻结的 13 项中全部计入。完整功能的手工项与跨阶段结果见 [最终验收](final-acceptance-20261229.md)。
