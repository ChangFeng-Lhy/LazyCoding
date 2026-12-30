# Windows 复用重构验收记录

验收日期为 2026-12-29。改动前的功能基线是 `e0f1235`，工作区补丁以 `3860d24` 为起点。验收期间仓库另有通知功能提交 `67deaca`，当前文本差异以该提交为参照。Windows 原生验收使用 Windows 11 build 26200.9457、rustc 1.101.0 `x86_64-pc-windows-msvc` 和 Git for Windows 2.56.1。验收快照位于 `D:\code\lazycoding-native-20261229`，使用独立构建缓存、临时配置和测试端口。

## 代码为何增长

| 来源 | 核对结果 | 对应需求 |
| --- | --- | --- |
| `9816f61` | 33 文件，+4,793/-336。Rust 生产 +2,677/-239，前端生产 +348/-14，Rust 测试 +716/-62，前端测试 +177/-6，文档及 README +491/-7，脚本 +214/-8，CI +154/-0，依赖 +16/-0 | Windows 原生执行、项目与 Git、IPv4/TLS/ACL、发布验证 |
| Windows 平台实现 | `src/platform/windows/` 五个文件增加 919 行，含内联测试；host 入口增加 26 行。另有 Job 状态机、shell 探测、路径和选择器适配。共享文件内还有部分 Windows 分支 | suspended create、Job assignment/accounting、ready/resume、故障回收、Windows shell 和路径语义 |
| 共享扩展 | `session.rs`、`main.rs`、`state.rs`、`ws.rs`、`git.rs`、`tls.rs` 接入平台资源和既有调用者。xterm 接收 ConPTY 元数据并规整 PowerShell 特定重绘 | 保留同一个 session registry、history、viewport、协议、Git 视图与本地/远端入口 |
| `9da8e1d` | 13 文件，+2,610/-14。其中 portable-pty vendor 10 文件、+2,600/-0。其余为 Cargo 和 Session 接入 | portable-pty 0.9.0、MIT、上游 `f8921727a11b9f8b073e8c24821d72fd41283500`。本地 Rust patch 只改 ConPTY 创建 flags |
| 验证与发布 | 规格矩阵、Windows MSVC CI、探针、启动脚本、两个 PE 产物检查和浏览器测试分别承担发布成本 | 交叉检查覆盖 cfg；原生 Windows 才能验收 ConPTY、Job、桌面与主机状态 |

逐文件统计、vendor 差异和固定 WezTerm 源文件见[阶段 0](phase-0-behavior-freeze.md)。Windows Job/host 适配承担挂起、归属、恢复和清理，复用边界位于其上。原生对照实验支持保留现有 ETX 数据通路，修正 host 创建 shell 前继承的 Ctrl+C 忽略标志。[架构与原型](phase-1-architecture-decision.md)

### 第一方生产代码保留

同一路径的原始文本按行匹配。Rust 拆出 `#[cfg(test)]` 和 `#[cfg(all(windows, test))]` 块后统计。前端范围是 `frontend/src` 中 Vue、TS、JS、SCSS、CSS。项目标签拖拽的工作区变更取 `67deaca` 中的文本，另计 `App.vue` 的本轮 Ctrl+V 补丁。该拖拽功能的两个未跟踪文件排除。README 用户修改单列。空行和注释都在文本口径内，跨文件移动计原路径删除和新路径增加。可用 Python `difflib.SequenceMatcher(None, old.splitlines(), new.splitlines(), autojunk=False)` 按文件汇总 matching blocks。

| 比较 | 范围 | 基线行 | 当前行 | 同文件保留行 | 增加 | 删除 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `e0f1235` → 当前 | Rust 生产 | 6,083 | 8,630 | 5,828 | 2,802 | 255 |
| `e0f1235` → 当前 | 前端生产 | 16,251 | 17,130 | 16,097 | 1,033 | 154 |
| `67deaca` → 当前 | Rust 生产 | 8,568 | 8,630 | 8,389 | 241 | 179 |
| `67deaca` → 当前 | 前端生产 | 17,121 | 17,130 | 17,120 | 10 | 1 |
| `67deaca` → 当前 | 内联 Rust 测试和 fixture | 3,892 | 3,985 | 3,830 | 155 | 62 |
| `67deaca` → 当前 | 前端测试 | 3,287 | 3,347 | 3,256 | 91 | 31 |
| `67deaca` → 当前 | 启动及验收脚本 | 542 | 593 | 522 | 71 | 20 |
| `67deaca` → 当前 | portable-pty vendor | 2,600 | 2,600 | 2,600 | 0 | 0 |
| `67deaca` → 当前 | CI | 154 | 154 | 154 | 0 | 0 |

`session.rs` 生产区从 1,000 到 875 行。新平台 adapter 有 179 行生产代码、15 行 Windows 测试入口。净增加 62 行 Rust 生产代码包括 adapter、Git containment 和 host 修正。与父提交相比，共保留 21,925 / 22,334 行同文件第一方生产文本（98.17%）。实际跨平台调用的证据按冻结行为表核对。Cargo 和锁文件无本轮变更。规格、阶段报告和日志位于 `docs`。编译产物及前端 `dist` 只用于验收。Windows 生成的 PE 文件尺寸记在原生输出。README 和标签拖拽变更属于已有用户工作。

## 冻结行为复用

以阶段 0 冻结的 B01–B13 为分母，共 13 项。**计入 13 项，13/13，100%**。目标 80% 需要至少 11 项。逐项计入依据为父提交的共同路径仍跨平台调用，且 Linux 和 Windows/MSVC 分别通过右列测试。B01 与 B07 加强断言后的结果以最终 Rust 日志为准。

| ID | 当前仍由两端调用的父提交路径 | 两端日志中的通过用例 |
| --- | --- | --- |
| B01 | `SessionManager::create_for_request` → `spawn_and_register` → `Session::spawn` 的 PTY 创建与工作目录。平台 spawn 负责 shell 句柄 | `a_desktop_create_request_reuses_its_session_after_reconnect` 检查 cwd 和实际 shell 输出 |
| B02 | WS input → `Session::write` → writer，reader → history/WS output | `public_websocket_attaches_to_an_existing_pty_and_closes_on_disable` 检查 WS input 和二进制输出。Windows 原生 shell 专项补充 ConPTY 边界 |
| B03 | `OutputRing::snapshot`、`snapshot_since` → `Session::attach` | `ring_keeps_chunks_in_order_and_tracks_sequence`、`ring_returns_only_output_after_cursor` |
| B04 | `OutputRing::push/trim` | `ring_trims_old_output_to_byte_budget` |
| B05 | `ViewportSet` 与 `Session::set_viewport/detach` 的本机优先及回退规则 | `local_viewport_is_not_reduced_by_remote_clients_and_falls_back_on_detach`、`any_attached_client_can_write_without_remote_clients_shrinking_the_local_viewport` |
| B06 | 请求 ID → `SessionManager::create_for_request` → registry 已有会话 | `a_desktop_create_request_reuses_its_session_after_reconnect` |
| B07 | `spawn_and_register` 二次去重与 Upsert | `duplicate_create_requests_only_publish_one_upsert` 同步起跑并检查唯一注册与唯一 Upsert |
| B08 | child wait → lifecycle removal → revision/广播 | `natural_shell_exit_removes_the_session_and_broadcasts_removal`、`session_lifecycle_has_monotonic_revisions_for_create_rename_and_end` |
| B09 | `Session::end` 的共享 alive 门控和关闭路径，`SessionManager::end` 延伸至 `end_with_status` | `concurrent_end_calls_return_the_same_completed_cleanup_report`、`local_end_api_is_idempotent_and_remote_tokens_are_forbidden` |
| B10 | `ws::handle_socket` attach 与 `endpoint_watch` | `attaching_an_existing_session_does_not_create_another_shell`、`public_websocket_attaches_to_an_existing_pty_and_closes_on_disable` |
| B11 | `SessionManager::subscribe_and_snapshot` → WS snapshot/lifecycle sender | `session_lifecycle_has_monotonic_revisions_for_create_rename_and_end`、`local_session_names_are_shared_with_remote_session_lists` |
| B12 | `normalize_repo_path` 的共享组件解析与 `resolve_file` 的逐段验证。Windows 调用组件级 containment 适配 | `resolves_only_paths_inside_repository`、`rejects_symlink_escape`。Windows 另通过 `normalizes_windows_separators_before_passing_paths_to_git` |
| B13 | `read_git_object`、`commit_diff_stats`、`diff_payload` 的共享 Git 执行和解析 | `nested_paths_round_trip_through_git_revision_syntax`、`diff_stats_match_git_oracle_for_root_empty_rename_binary_and_merges` |

## 命令与实际门禁

| 平台 | 已执行 | 结果和能证明的范围 |
| --- | --- | --- |
| Linux | `cargo fmt --all --check`、`cargo build --bins`、`cargo test --all-targets`、`cargo clippy --all-targets -- -D warnings` | 退出 0，Rust 96 项通过 |
| Linux → Windows | `cargo check --all-targets --target x86_64-pc-windows-gnu` 与 `x86_64-pc-windows-gnullvm` | 退出 0，覆盖两个目标的编译与 cfg |
| Linux 前端 | `npm --prefix frontend test`、`npm --prefix frontend run build`、`npm --prefix frontend run test:e2e` | 退出 0，122 项、生产构建及 Chromium e2e。通知功能提交后的 Chromium 重跑另附日志。Vite 有 bundle 体积提示 |
| Windows MSVC | `cargo fmt --all --check`、`cargo check --all-targets`、`cargo clippy --all-targets -- -D warnings`、`cargo build --bins`、`cargo test --all-targets -- --nocapture`、`cargo build --release --bins` | 退出 0，server 103 项、host 11 项。真实 ConPTY、Job、路径、Git、API 与 Windows 构建 |
| Windows 前端 | `npm.cmd --prefix frontend ci`、`npm.cmd --prefix frontend test`、`npm.cmd --prefix frontend run build` | 退出 0，122 项及生产构建 |
| Windows HTTPS 探针 | `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File scripts/windows-native-probe.ps1 -SkipBuild -Port 3347 -ProjectRoot D:\code` | PowerShell 5.1 和 7 两次退出 0。探针解析 `%USERPROFILE%`、授权 `D:\code`、经 HTTPS 调用 shutdown。第二次报告四种 shell |
| Windows IPv6 负向 | `myserver.exe --listen [::1]:3398` | 退出 1，明确拒绝 IPv6 回环 |
| Windows Chromium | `MYSERVER_E2E_SKIP_BUILD=1`，指定 `CHROME_PATH`，运行 `npm.cmd --prefix frontend run test:e2e` 对应的 `node frontend/tests/e2e/sessionLifecycle.e2e.mjs` | 退出 0，真实 Windows 浏览器＋ConPTY，剪贴板、共享会话、重连及生命周期通过 |
| Windows 启动脚本 | `start.ps1`、`start.bat`，临时配置和独立端口 | 启动、前端端口占用拒绝、双向异常退出收口通过 |

执行证据为 [Linux 命令输出](../../../log/windows-reuse/linux-gates-20261229.log)、[Windows Rust 命令输出](../../../log/windows-reuse/windows-msvc-rust-20261229.log)、[Windows 前端与 HTTPS 探针](../../../log/windows-reuse/windows-frontend-probe-20261229.log) 和 [Windows 启动探针](../../../log/windows-reuse/windows-start-20261229.log)。浏览器重跑另见 [Windows 浏览器](../../../log/windows-reuse/windows-browser-20261229.log) 和 [Linux 浏览器](../../../log/windows-reuse/linux-browser-20261229.log)。Rust lint、PowerShell 5.1 TLS 回调、Windows Chromium 路径与 HOME 外项目 fixture 均在修复后重跑。首次浏览器在 Ctrl+V 处观测到 xterm 接管按键。最终改为保留浏览器默认 paste，断言同一个 marker 只进入 PTY 一次。

## 完整功能矩阵

状态同时说明自动测试、原生运行和桌面覆盖。对照 [Windows 执行矩阵](../../windows-native-execution-matrix-spec.md)、[远程终端规格](../../remote-terminal-spec.md)、[公网访问规格](../../public-remote-access-spec.md) 和 [阶段 2–4](phase-2-4-executable-specs.md)。手工项由具备目标桌面或网络的操作者执行，记录日期、命令、观察与退出码。

| 需求 | 结果与证据 |
| --- | --- |
| W1-PTY-01 Shell 启动、ready/resume、中文、resize | CMD、Windows PowerShell 5.1、PowerShell 7.4.13 和 Git Bash 在真实 ConPTY 中从同一 Session 流程启动、输出中文、调整到 120×40、最终 Job residual 0。PowerShell 7 归档校验后仅在独立验收目录解包。[归档运行证据](../../../log/windows-reuse/windows-pwsh-provisioning-20261229.log)。PSReadLine 中文复杂重绘和桌面 resize 的视觉检查为 Manual-real pending |
| W1-PTY-02 输入、历史、远端重连、viewport | 两端 B02–B05、B10、B11；本机优先、同 PTY、多端和状态修订由共享测试验证 |
| W1-PTY-03 Ctrl+C 与剪贴板 | Windows 原生 CMD 专项证明前台 ping 退出，Job active count 回到 1，shell 接受后续输入，end 后 residual 0。Windows 原生 Chromium 合成按键验证 Ctrl+V/Shift+Insert 各发送一次，Ctrl+C 发 ETX、Ctrl+Insert 复制。桌面物理键、Ctrl+C 带选区、移动快捷球为 Manual-real pending |
| W1-LIFE-01 重复/并发 end 与后代 | 两端 B09，原生 Windows 20 轮 shell 后代归零。用例实际后代是 CMD/ping，Node/Python 代表性应用的手工路径 pending |
| W1-LIFE-02 自然退出 | `native_shell_exit_cleans_its_remaining_job_descendants` 与两端移除修订测试通过 |
| W1-LIFE-03 host/server 崩溃 | `native_host_crash_is_detected_and_terminates_the_job_tree`、`native_host_cleans_shell_descendants_after_server_exit` 通过 |
| W1-LIFE-04 有序关闭 | `end_all_removes_sessions_and_reports_tree_cleanup_results` 覆盖两个会话。HTTPS probe 证明主进程接受 shutdown 并退出。桌面 Ctrl+C 有两个活跃子进程的完整人为顺序 pending |
| W1-SHELL-01 缺失和配置过期 | 两端 shell 探测 fixture 验证回退、保留已保存失效 ID；未改写真实机器的系统安装与配置来模拟缺失 |
| W2-PATH-01/02 cwd、工作目录授权、解析 | 实际授权并解析 `D:\code`，两端共享 cwd 与权限测试通过。真实 UNC、映射盘、特殊账户目录和删除中的 cwd pending |
| W2-PICK-01 选择、取消、特殊路径 | picker path/输出 parser fixture 通过。交互选择/取消、特殊字符目录、PowerShell disable 和 helper 进程采样 Manual-real pending |
| W2-GIT-01 Git/MinGit 与 Bash 发现 | Git for Windows 与 Git Bash 实机启动通过。安装布局 fixture 通过。实际 MinGit/注册表/Scoop/Chocolatey 以及无 Git 环境 pending |
| W2-GIT-02 路径、CRLF、大小写、junction、短名 | 原生 Git 测试、junction 拒绝、POSIX symlink 拒绝、分隔符和 diff oracle 通过。真实 8.3 alias 是否已被文件系统生成、CRLF 配置变化和 Unicode/空格组合另验 |
| W2-GIT-03 timeout 与失败 | Git 命令执行和错误用例通过；真实 Windows 卡住 Git 的 10 秒截止和子进程观察 pending |
| W3-IPV4-01 LAN、接口过滤和端口 | 两端 IPv4 filter、LAN endpoint 与拒绝用例通过。真实 WLAN/防火墙可达性独立待验 |
| W3-IPV6-NEG-01 IPv6 bind、Host/Origin、ULA、SAN | 真机 CLI 拒绝，Rust `ipv6_is_rejected_for_lan_addresses_hosts_and_origins` 与 `server_san_filter_never_adds_ipv6_addresses` 通过 |
| W3-TLS-01 CA、leaf、HTTPS、IPv4 变化 | 两端 CA/leaf fixture，以及真实 Windows HTTPS 启动和 API 请求通过。当前用户 Root store Import 和实际 WLAN 地址变更待验 |
| W3-FW-01 防火墙 | 服务端有可复制入站命令。防火墙未放行/手工放行后另一设备可达为 Manual-real pending |
| W3-ACL-01 私钥保护 | 原生 TLS 初始化执行既有 Windows ACL 路径。第二低权限用户读私钥、显式权限失败和重启复用按场景待验 |
| W3-WLAN-01 WLAN | 自动地址与 SAN 用例通过，物理网卡切换 Manual-real pending |
| W4-START-01/W4-STOP-01 启动与异常退出 | 真机拒绝被占用的前端端口。`start.ps1` 在前端异常退出后停止后端，`start.bat` 在后端异常退出后停止前端，两次均观察到双监听进程退出。物理 Ctrl+C 和活跃 session 树的手工跟踪 pending |
| W4-ARTIFACT-01 Windows 发布 | MSVC Debug/Release 均构建双 exe，release 静态前端回环入口启动和 shutdown 已执行 |
| W4-CI-01 CI | 核对 workflow 的 Windows 与 Linux 门禁，本机复跑主要门禁。GitHub 托管运行和 artifact 上传 pending |
| W4-EVIDENCE-01 teardown 和产物 | Rust 测试覆盖 Job 清理、session end 前后。测试目录与工具放在 Windows 独立验收目录。运行输出中的临时 PIN 已遮盖 |
| LAN Remote / Public Remote | endpoint scope、配对、同 PTY attach、禁用/撤销与跨端生命周期由 Rust/浏览器覆盖。真实 iOS/Android 和生产反向代理部署 pending |
| 明确非目标 | IPv6 只验拒绝。WSL、Cygwin 后端、POSIX signal 等价语义、远端结束本机会话与公网反代部署沿用各自规格边界 |

阶段 1 文件为 `src/session.rs`、`src/platform/{mod.rs,session_process.rs,windows/process.rs,windows/pty_host.rs}`。阶段 2 修改 `src/git.rs` 的 Windows containment，`src/main.rs` 和 `src/platform/shell.rs` 更新跨平台 fixture。阶段 3、4 的探针适配位于 `scripts/windows-native-probe.ps1`，ConPTY Ctrl+V 复用已有 paste 处理。接入文件为 `frontend/src/{App.vue,components/RemoteTerminal.vue,terminalClipboard.ts}`。Windows 浏览器识别、超时诊断、测试目录授权和剪贴板断言位于 `frontend/tests/e2e/sessionLifecycle.e2e.mjs`。阶段 2–4 的逐项命令、负向条件和诊断见 [可执行规格](phase-2-4-executable-specs.md)。


## 工作区核对

开始和结束均检查了 `git status --short`。README 内容哈希两次均为 `533debe5335868881de85757939af6ce85f0f320bde29abd22f4cb49b0570595`。项目标签拖拽的原有工作区修改继续保留，`App.vue` 此轮只接入 ConPTY Ctrl+V 处理。最终 `git diff --check` 退出 0。Windows 验收期间启动的旧浏览器探针通过各自进程树收口。

两端工作区的 122 项前端测试含既有项目标签拖拽的两项测试。提交前用 `git checkout-index` 导出本轮暂存快照，Linux 前端测试 120 项通过，前端构建与 Chromium e2e 均退出 0。
