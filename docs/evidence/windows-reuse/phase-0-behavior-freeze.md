# Windows 复用基线与阶段验收计划

## 冻结记录

- 基线提交为 `9816f61` 的父提交 `e0f1235`。
- 本清单在本轮第一方生产代码修改前冻结。验收后不得增删行为 ID 或改变分母。
- 复用率的分母为 13 个可观察、可独立验收的既有跨平台行为单元。达到 80% 至少需要 11 项。
- 某项只有在同一份父提交共享实现仍被 Windows 和 Linux 调用，且两端对应行为测试均通过时，才进入分子。
- Windows 专属实现、测试、文档、vendor、构建脚本、CI 和生成物不进入行为分子或分母。
- 行为复用率不表示代码行复用率。第一方生产代码的新增、删除、保留和共享调用情况另行按 Rust/Vue 源码统计，测试、vendor、文档、脚本和 CI 分开报告。

## 冻结行为清单

| ID | 可观察场景 | 父提交符号或路径 | 当前调用路径 | 对应测试证据 |
| --- | --- | --- | --- | --- |
| B01 | 新建终端使用请求项目目录并启动交互 shell | `Session::spawn`、`SessionManager::create` | `/ws handle_socket` → `SessionManager::create` → 共享 `Session::spawn` → PTY | `session::tests::a_desktop_create_request_reuses_its_session_after_reconnect`；Windows `native_conpty_shells_echo_resize_and_clean_their_job_trees` |
| B02 | 输入字节写入同一 PTY，shell 输出可被客户端观察 | `Session::write`、`ws::handle_socket` | WebSocket `input` → `Session::write` → PTY writer | `ws::tests::attaching_an_existing_session_does_not_create_another_shell`；Windows 原生 shell 回显用例 |
| B03 | 新客户端按输出序号恢复历史，并只接收游标后的增量 | `OutputRing::snapshot`、`OutputRing::snapshot_since`、`Session::attach` | WebSocket attach → session history snapshot → sequence event stream | `ring_keeps_chunks_in_order_and_tracks_sequence`、`ring_returns_only_output_after_cursor` |
| B04 | 超出预算时输出历史按字节上限裁剪且保留顺序 | `OutputRing::trim` | PTY reader → `OutputRing::push` → snapshot | `ring_trims_old_output_to_byte_budget` |
| B05 | 本机视口优先，多远端尺寸不会压缩本机终端，断开后选择有效尺寸 | `ViewportSet`、`Session::set_viewport` | WebSocket resize/close → session viewport | `local_viewport_is_not_reduced_by_remote_clients_and_falls_back_on_detach`、`any_attached_client_can_write_without_remote_clients_shrinking_the_local_viewport` |
| B06 | 相同创建请求在重连后返回仍存活的原会话 | `SessionManager::create_for_request` | WebSocket create request ID → lifecycle registry | `a_desktop_create_request_reuses_its_session_after_reconnect` |
| B07 | 并发重复创建只注册一个 PTY 和一个 Upsert | `SessionManager::spawn_and_register` | 并发 WebSocket create request → lifecycle registry | `duplicate_create_requests_only_publish_one_upsert` |
| B08 | shell 自然退出后从清单移除并广播单调递增修订 | `remove_session_from_lifecycle`、`SessionManager::snapshot` | child monitor → lifecycle registry → WebSocket event | `natural_shell_exit_removes_the_session_and_broadcasts_removal`、`session_lifecycle_has_monotonic_revisions_for_create_rename_and_end` |
| B09 | 显式结束可重复调用并返回一致清理结果 | `Session::end`、`SessionManager::end` | local end API → session end → lifecycle removal | `concurrent_end_calls_return_the_same_completed_cleanup_report`、`local_end_api_is_idempotent_and_remote_tokens_are_forbidden` |
| B10 | 连接已有 session 不会再启动 shell，关闭端点时远程连接结束 | `ws::handle_socket`、`ws::endpoint_watch` | authenticated WebSocket attach → shared session event stream | `attaching_an_existing_session_does_not_create_another_shell`、`public_websocket_attaches_to_an_existing_pty_and_closes_on_disable` |
| B11 | 会话快照、创建、改名和结束事件在客户端按修订收敛 | `SessionManager::subscribe_and_snapshot`、`ws::send_session_snapshot`、`ws::send_session_lifecycle_event` | `/ws/events` → shared lifecycle snapshot and events | `session_lifecycle_has_monotonic_revisions_for_create_rename_and_end`、`local_session_names_are_shared_with_remote_session_lists` |
| B12 | 仓库相对路径接受 Windows 分隔符并拒绝绝对路径、越界和 `.git` | `normalize_repo_path`、`resolve_file` | Git file API → `open_repo` → shared path resolver | `resolves_only_paths_inside_repository`、`normalizes_windows_separators_before_passing_paths_to_git`、`rejects_symlink_escape` |
| B13 | 嵌套文件经 Git revision 语法读回，提交统计与 Git oracle 一致 | `read_git_object`、`commit_diff_stats`、`diff_payload` | Git API → shared Git subprocess and diff parser | `nested_paths_round_trip_through_git_revision_syntax`、`diff_stats_match_git_oracle_for_root_empty_rename_binary_and_merges` |

## 阶段 0 基线范围

本轮代码基线已确认以下提交统计。

| 提交 | 范围 | 统计 |
| --- | --- | --- |
| `9816f61` | Windows 原生执行支持 | 33 文件，`+4,793/-336`。含 README、生产代码、测试、spec、CI 和脚本 |
| `9da8e1d` | portable-pty vendor 接入 | 13 文件，`+2,610/-14`。其中 vendor 10 文件，`+2,600/-0` |

`9da8e1d` 的逐文件统计如下。

| 类别 | 文件 | 统计 |
| --- | --- | --- |
| 项目实现 | `src/session.rs` | `+7/-12` |
| 依赖配置 | `Cargo.toml`、`Cargo.lock` | 合计 `+3/-2` |
| vendor | `Cargo.toml`、`LICENSE.md`、`src/cmdbuilder.rs`、`src/lib.rs`、`src/serial.rs`、`src/unix.rs`、`src/win/conpty.rs`、`src/win/mod.rs`、`src/win/procthreadattr.rs`、`src/win/psuedocon.rs` | 合计 `+2,600/-0` |

后续 `9743349` 修改了共享 session label/lifecycle 路径（`src/main.rs`、`src/session.rs`、`src/ws.rs` 和前端），不是 Windows 平台实现提交，但必须纳入当前行为调用路径。`9da8e1d` 是 `9816f61` 后直接的 Windows startup/vendor follow-up。其它后续 UI 提交按其 diff 分类，没有额外 Windows backend 文件变更。

对 `9816f61` 以文件类别复算为：Rust 源及内联测试 17 文件 `+3,393/-301`；Vue/TS/SCSS 生产文件 6 个 `+348/-14`；前端测试 3 个 `+177/-6`；matrix 文档 1 个 `+467/-0`；workflow 1 个 `+154/-0`；脚本 2 个 `+214/-8`；Cargo manifest/lock 2 个 `+16/-0`；README 1 个 `+24/-7`。这些精确值按文件类别报告，不等同“生产代码”。Rust `#[cfg(test)]` 区块估算约 `+716/-62` 后，Rust 第一方生产区块约 `+2,677/-239`。因此 `9816f61` 第一方 Rust/Vue 生产区块粗估合计 `+3,025/-253`。Rust 测试块归类方法会把块内 helper 一并计入，前端测试归类按 `frontend/tests/` 路径完成。

### portable-pty 来源与本地差异

`9da8e1d` 锁定 portable-pty `0.9.0`，父提交 crates.io archive checksum 为 `b4a596a2b3d2752d94f51fac2d4a96737b8705dddd311a32b9af47211f08671e`。解包 Cargo cache 中的同版本 `.cargo_vcs_info.json` 指向 WezTerm git commit `f8921727a11b9f8b073e8c24821d72fd41283500` 的 `pty` 目录。`vendor/portable-pty/Cargo.toml` 为该版本，`LICENSE.md` 为 Wez Furlong 2018 MIT license。

将仓库 vendor 文件和本机 Cargo 缓存的 crates.io `portable-pty-0.9.0` 逐字节比较，Rust 源唯一差异为 `src/win/psuedocon.rs`。vendor 删除 `PSUEDOCONSOLE_INHERIT_CURSOR = 0x1`，创建 ConPTY 时只传 `PSEUDOCONSOLE_RESIZE_QUIRK | PSEUDOCONSOLE_WIN32_INPUT_MODE`，相对上游为 1 行增加、4 行删除。其余 vendor Rust 文件一致。Cargo registry packaging metadata/examples/lock 未 vendor。该差异用于 ConPTY 创建兼容性，属于 vendor patch，不应算成项目共享 PTY 实现或代码复用。

可复核命令

```sh
git show --stat --oneline 9816f61
git show --stat --oneline 9da8e1d
git show 9da8e1d^:Cargo.lock
cat vendor/portable-pty/Cargo.toml vendor/portable-pty/LICENSE.md
python3 - <<'PY'
from pathlib import Path
local = Path('vendor/portable-pty')
upstream = next(Path('/home/lihy/.cargo/registry/src').glob('*/portable-pty-0.9.0'))
for path in sorted(local.rglob('*')):
    if path.is_file():
        peer = upstream / path.relative_to(local)
        if not peer.exists() or path.read_bytes() != peer.read_bytes():
            print(path.relative_to(local), 'differs from Cargo cache')
PY
```

比较结果为 `src/win/psuedocon.rs` 一项差异。Cargo cache `.cargo_vcs_info.json` 指向上游 git commit `f8921727a11b9f8b073e8c24821d72fd41283500`，路径 `pty`。

### WezTerm 固定版本设计比较

以下均直接读取 commit `5bd1a6af071cb65279e1bd0bd2aa2b455adb0050` 的指定源文件，行号按该 commit 文件计算。

| 文件与符号 | 源码证据 | 对 lazycoding 的适用性与边界 |
| --- | --- | --- |
| `pty/src/lib.rs`，`MasterPty`、`SlavePty`、`PtySystem` | `MasterPty` 在 90–104 定义共同 resize/reader/writer API，`SlavePty::spawn_command` 在 165–168，`PtySystem::openpty` 在 265–270 | 共同 API 由前端无关的 session 使用，后端可以各自保留 OS 专属实现。lazycoding 的 `portable-pty` 同样走共享 `MasterPty`/`SlavePty` API。 |
| `pty/src/win/conpty.rs`，`ConPtySystem::openpty`、`ConPtyMasterPty`、`ConPtySlavePty` | 12–38 创建 ConPTY master/slave pair，84–107 实现共享 master API，111–117 通过 slave spawn command | 证明 resize 和输入输出 API 可以一致，同时底层 `PseudoCon` 与句柄所有权仍由 Windows 实现管理。没有证明 lazycoding 的 host/Job 方案或本机兼容性。 |
| `pty/src/unix.rs`，`UnixPtySystem`、`UnixSlavePty`、`UnixMasterPty` | 70–78 构造 Unix pair，334–340 spawn，343–380 resize、reader/writer 与 process group | 与 ConPTY 按相同接口实现相同调用形状，但 Unix process group 保持在 Unix backend。这支持复用 Session PTY 调用路径、保留窄平台资源边界。 |
| `mux/src/lib.rs`，`Mux`、`send_actions_to_mux`、`Mux::add_pane` | `Mux` 在 102–109 以 `dyn Pane`/`dyn Domain` 持共享 collections，122–137 把 pane 输出 action 送入共享通知路径，782–805 通过 pane API 注册并消费 reader | Mux 在 PTY/Domain 抽象上复用 pane registry、output parser/notification 和调用层行为。lazycoding 可以借鉴“PTY 平台实现 + 共享 Session history/WS/frontend”的边界。Mux 的 pane/domain、parser 和分布式功能不属于 lazycoding 需求，不能照搬。 |

复核源文件使用的固定 raw 文件：

- `https://github.com/wez/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/pty/src/lib.rs`
- `https://github.com/wez/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/pty/src/win/conpty.rs`
- `https://github.com/wez/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/pty/src/unix.rs`
- `https://github.com/wez/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/mux/src/lib.rs`

测试行估算按 Rust `#[cfg(test)]` 区块识别，暂记 `9816f61` 约 `+716/-62`。该算法会把测试模块中的辅助代码一起计入，也无法覆盖前端测试，因此只作分类初值。阶段 0 完成时需按文件和区块复核，不把该估算称作项目生产代码膨胀。

当前 Windows 原生检查记录来自 `Administrator@10.1.215.160`，Windows 11 build 26200，Rust 1.101 MSVC。2026-12-28 的改动前 Rust 全量测试为 91 passed、11 failed。失败包括四个 shell fixture 在 Windows 上用 `SystemTime` Debug 文本组成非法路径，五个 endpoint/session 测试因测试 shell 以裸 `cmd.exe` 传入 host 而未创建进程，一个 Git 路径用例返回 403，以及一个 ConPTY CMD Ctrl+C 后紧跟输入的场景未观察到标记。Job 后代清理、host 崩溃和 server 退出清理的 20 轮原生用例通过。上述记录是改动前证据，不计入改动后验收。

改动前 Linux 门禁记录为 fmt、Rust 测试、clippy、Windows GNU 交叉 target check、前端测试和构建通过。前端测试为 105 passed。构建有既存 bundle 体积提示。Windows 构建当时被正在运行的 `myserver.exe` 文件占用阻断，Windows 没有 Node 或 PowerShell 7。远端 Rust 登录 shell 也没有默认加载已安装的 Cargo 路径，验收脚本需要显式补充 PATH。Native probe 已调整为兼容系统自带的 Windows PowerShell 5.1，仍保留 `pwsh` 兼容入口。后续 Windows 编译使用独立 `CARGO_TARGET_DIR`，不得结束现存服务进程。

## 阶段 0 可执行规格

### 目标

逐项核对 `docs/windows-native-execution-matrix-spec.md`、`docs/remote-terminal-spec.md`、`docs/public-remote-access-spec.md`、`9816f61` 父提交及后续 Windows 提交。归因新增 Rust 生产代码、测试、vendor、文档、脚本与 CI，并建立需求、行为 ID、实现边界和验收证据映射。

### 只读范围

- `src/main.rs`、`src/session.rs`、`src/platform`、`src/git.rs`、`src/ws.rs` 和相关前端终端代码。
- `Cargo.toml`、`Cargo.lock`、Windows workflow、Windows probe、`vendor/portable-pty` 及其对应上游版本。
- README 当前有用户修改，禁止格式化、覆盖或还原。
- 远端 `D:\code\lazycoding-native-test\acceptance-logs` 和 `manual-test-config` 为已有数据，禁止清理。

### 阶段 0 输出

- 本文冻结的 B01–B13 行为清单及复用率口径。
- 逐文件膨胀归因表，区分项目生产代码、vendor、测试、spec、CI、脚本和生成物。
- Windows 已验证、交叉编译已验证、Native-real pending、Manual-real 四种证据状态。
- 固定 WezTerm commit 的四个源文件、符号或行范围及适用边界。
- 每条事实附可复现命令或可定位源码/提交。

### 退出条件

所有既有规格和提交事实逐项核对，B01–B13 的分母保持 13，复用统计可由源码和测试命令复算，未运行的门禁明确标为 pending。

## 阶段 1 终端核心与进程生命周期规格

### 目标

保留 B01–B11 的共享行为，满足 Windows 原生 shell、ConPTY 输入输出与 resize、session 结束、进程树回收和崩溃清理要求。A 与 B 两种架构的比较和推荐以现有 MSVC 运行记录及最终原生结果为证据。

### 需求 ID

- W1-PTY-01–03 覆盖 shell、ConPTY、输入输出、resize、重连与 Ctrl+C。
- W1-LIFE-01–04 覆盖并发端点与 Job、自然退出、host/server 崩溃和有序 shutdown。
- W1-SHELL-01 覆盖 shell 缺失、自动回退和已保存配置。

### 架构候选

- A 由共享 session 协调创建和结束会话、处理 PTY 输入输出及协议事件。窄 Windows adapter 独占 Job、host pipe、host PID 和 Job accounting。
- B 由共享 session API 提供共同接口，Windows runtime 独立管理 PTY 和进程生命周期，共享上层协议及前端会话行为。

两种候选都要追踪 PTY、shell、host、Job、session registry、WebSocket 和 xterm 状态。报告每个状态的唯一 owner、调用方需要知道的细节、重复行为、API 面积、诊断质量与测试难度。原生可运行选择优先用实验裁定。

### 输入场景

- CMD、Windows PowerShell、PowerShell 7、Git Bash 的启动与正常命令输入输出。
- 中文输入输出、终端 resize、history attach 和多客户端 viewport。
- 创建请求重放、并发重复 end、shell 后代清理。
- PTY host 崩溃、server 退出、Job accounting 和 residual 检查。
- 错误 shell 路径、无效工作目录、host 启动失败和握手失败。

### 成功条件

- B01–B11 对应共享路径在 Linux 与 Windows 均被调用，行为测试通过。
- Windows 原生矩阵中四种 shell、中文、resize、进程树结束及故障注入达到其独立退出条件。
- 失败诊断保留 shell、host、Job accounting 和 residual 的可定位上下文。

### 拒绝条件与负向测试

- 正常路径在确认 ready 与非零 Job accounting 后才恢复 shell。保留现有 Job API 降级路径，返回 degraded 和 residual。
- 无权限远程 token 不得调用本机 end API。
- host/server 退出后仍有 Job 成员视为失败，PID 已消失不能单独算作成功。
- 重复 create/end 不得产生第二个有效会话或不同清理报告。

### 验收命令

阶段 1 完成后统一执行。实现期间不把既有改动前结果登记为阶段通过。

Linux 与交叉编译门禁

```sh
cargo fmt --all --check
cargo build --bins
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
cargo check --all-targets --target x86_64-pc-windows-gnullvm
npm --prefix frontend test
npm --prefix frontend run build
```

Windows/MSVC 门禁

```powershell
cargo fmt --all --check
$env:CARGO_TARGET_DIR = 'D:\code\lazycoding-native-test\target-codex-final'
cargo build --bins
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
cargo build --release --bins
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows-native-probe.ps1 -SkipBuild
```

各命令输出记录到阶段证据目录。Windows Rust 测试能证明原生 ConPTY、Job 和 Windows API 路径。probe 能证明其显式覆盖的系统能力。交叉检查只证明 target 编译，不证明 ConPTY、Job、ACL、CA、Firewall、WLAN 或桌面交互。

### 阶段 1 退出条件

- 代码修改完整后执行统一门禁并记录实际退出码、通过数、失败输出及主机环境。
- B01–B11 的逐项分子证据可复查。
- 四 shell、resize、中文、重复结束、后代清理、host/server 故障与 Job accounting 全部满足 matrix 对应验收。
- 无法在实验中裁定的用户偏好附证据、选项与推荐，再交用户选择。
