# myserver Windows 原生执行矩阵与终端支持规格

> 状态：2026-12-29 已在 Windows 11/MSVC 完成自动原生门禁，桌面与网络人工项按验收记录跟踪
>
> 基线：`myserver` 当前 Rust + Vue 架构；参考 `ZCode` 的终端、进程隔离和 Windows 测试实现。
>
> 范围：Windows 10 22H2 / Windows 11 x64；运行时最低要求 ConPTY 可用的 Windows 10 1809 或更新版本。MSVC 是权威发布目标，`x86_64-pc-windows-gnullvm` 只作 Linux 侧交叉回归门禁。ARM64、Server、Windows 10 早期版本暂不承诺。

代码复用、真实 Windows 运行与待验项见 [2026-12-29 验收记录](evidence/windows-reuse/final-acceptance-20261229.md)。原生运行覆盖 CMD、Windows PowerShell 5.1、PowerShell 7 和 Git Bash 的 ConPTY 输入输出、resize、Job accounting、进程故障、项目授权和启动产物。历史基线记录于 [阶段 0](evidence/windows-reuse/phase-0-behavior-freeze.md)。

Windows runner 执行 `.github/workflows/windows-native.yml`。真实机器的基础探针命令为：

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows-native-probe.ps1 -SkipBuild
```

桌面交互选择器需在可交互会话中执行：

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows-native-probe.ps1 -SkipBuild -InteractivePicker
```

CA 信任探针需由用户明确触发，并会写入当前用户的 Root 证书存储：

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows-native-probe.ps1 -SkipBuild -TrustCa
```

原生发布门禁仍包括四种 shell 的真实输入输出、中文与 resize、20 轮后代进程清理、host/server 崩溃、Windows runner 全量测试，以及规格矩阵中标为 Native-real/Manual 的项目。

## 1. 决策与优先级

目标不是“能交叉编译”，而是让 Windows 用户能完成真实工作流：打开项目、启动可交互终端、运行命令和 Git、结束终端时不遗留子进程、通过 IPv4 局域网连接远程终端。

按用户可感知影响排序：

1. **P0 终端与进程生命周期**：shell 可启动、输入输出正确、resize 后不覆盖行、结束/退出/服务关闭后不遗留进程。
2. **P0 项目与 Git**：原生选择器或手工路径可用；Git for Windows 可发现；中文、空格、CRLF 和 Windows 路径语义正确。
3. **P1 远端 IPv4 可用性**：局域网只支持 IPv4；显示有效地址、防火墙指引、CA 显式信任流程和 IP 变化后的证书更新。
4. **P1 shell 体验**：自动探测、显式选择 CMD / Windows PowerShell / PowerShell 7 / Git Bash，并允许用户覆盖默认值。
5. **P2 安全与发布质量**：私钥 ACL、启动脚本收口、原生产物检查、完整 Windows CI 矩阵。

**IPv6 明确不支持。** 不设计双栈监听、IPv6 LAN 地址、IPv6 SAN 或 IPv6 Host/Origin 兼容；只保留清晰的拒绝与负向测试。WSL/Cygwin/MSYS2 不作为托管终端后端，公共互联网反向代理不在本规格内。

## 2. 从 ZCode 借来的具体机制

| 问题 | ZCode 原始证据 | 对 myserver 的迁移 | 不迁移 |
|---|---|---|---|
| ConPTY 终端后端 | `packages/services/src/terminal/terminalService.ts:256-284` 显式 `useConpty: true`，只对特定 `conpty.dll` 加载错误做受限回退；`resolveTerminalShell()` 在 `287-309` 校验 shell | 保留 `portable-pty` 作为 PTY 所有者；区分 ConPTY 加载、shell 不存在、spawn 失败；启动时报告 Windows build 与 `backend: conpty` | 不把 node-pty、Electron 或 Node 原生模块重建引入 Rust 服务 |
| Windows shell 与 Git Bash 发现 | `packages/services/src/system/integratedTerminalShells.ts` 由后端产生可用 shell 列表；`packages/shared/src/node/windowsGitBashDiscovery/discovery.ts` 校验 `bin/bash.exe + cmd/git.exe + git-bash.exe`，扫描 PATH、固定目录、注册表、Scoop/Chocolatey | 建立可注入、可单测的 Rust shell/Git resolver；所有列表 ID 由后端拥有；默认 shell 与可选 shell 分开处理 | 不引入 ZCode 的 provider/RPC/settings 协议 |
| ConPTY 与 xterm 兼容数据 | `packages/ui/src/terminal/TerminalSession.tsx:570-586,908-925` 将后端 `windowsPty` 写入 xterm；`terminalDataTransform.ts` 仅在 PowerShell 的重绘模式下把 ANSI `40m` 改为默认背景 | `/ws` ready 返回 `pty: { backend, buildNumber? }`；本地和远端 xterm 在写入 backlog 前设置 `windowsPty`；移植窄范围 PowerShell redraw 归一化 | 不复制 React 组件和 ZCode 的会话保活 registry |
| 进程归属与收口 | `scripts/windows-runtime-host/main.cpp` 先创建 Job，子进程以 suspended 创建后加入 Job 再恢复；`docs/desktop/agent-shutdown-latency.md` 与 `packages/services/src/windows-runtime-host/CONTRACT.md` 规定 Job 清空才是成功；`docs/windows-agent-process-cleanup-state-machine.md` 规定 PID 不是所有权、必须有 deadline 和 residual | 引入独立的 Windows PTY host；server 持有唯一长期 Job handle；Job `ActiveProcesses == 0` 作为树回收成功信号；服务退出显式 `end_all` | 不照搬 ZCode 的 CLI named-pipe 协议、CIM/taskkill 推断路径或 Electron helper 打包 |
| Windows 原生测试规则 | `vitest.setup.ts` 在 Windows 调整 PATH、固定 Git/CRLF 配置；`docs/windows-test-compatibility.md` 记录 CRLF、路径、exec 位、句柄锁定、named pipe、skip 必须标注原因等规则 | 建立真实 Windows runner 矩阵；Git 测试必须提供 Git for Windows/MinGit；测试 teardown 先终止再等进程退出再删 cwd；平台 skip 必须带理由 | 不把 Wine 结果冒充真实 Windows ConPTY/权限/桌面验证 |

ZCode 有两个不同的 shell 层，不能混为一谈：`terminalService.ts` 的自动启动顺序是 `pwsh.exe → powershell.exe → ComSpec → cmd.exe`；`integratedTerminalShells.ts` 暴露的选项列表则是 CMD 加完整安装的 Git Bash。本规格把“自动选择顺序”和“用户可选列表”分别建模。

## 3. 当前必须解决的 Windows 功能缺口

| 缺口 | 当前证据 | 功能影响 |
|---|---|---|
| 未验证的 `%COMSPEC%` 直接启动 | `src/main.rs::default_shell` 只读取 COMSPEC 或回退 `cmd.exe` | 环境变量过期时终端创建失败；无法选择 PowerShell/Git Bash |
| Windows 只结束 PTY root | `src/session.rs::Session::end` 的 Unix 前台进程组分支被 `cfg(unix)` 排除，Windows 走 `ChildKiller::kill()` | `cmd.exe` 被强杀后，`node`、Python、开发服务器等后代可能残留 |
| 服务退出没有显式 session 总收口 | `src/main.rs` 的 Ctrl+C 分支只停 LAN/本机监听，依赖 Drop 释放 Session | 退出顺序不确定，后台任务可能比 server 活得久 |
| xterm 没有 ConPTY 兼容元数据 | `App.vue`、`RemoteTerminal.vue` 创建 xterm 时未设置 `windowsPty` | PowerShell/PSReadLine 在 ConPTY resize 后可能按旧坐标重绘，覆盖上一行 |
| 项目根目录硬限 `%USERPROFILE%` | `src/main.rs:1059`、`src/git.rs:366`、`src/ws.rs:259` | Windows 常见的 `D:\code`、UNC、映射网络盘无法打开；这是功能限制，不只是安全设定 |
| 文件夹选择器依赖动态 PowerShell 源码 | `src/main.rs:1113-1149` 把路径插入 `-Command` 字符串 | 特殊字符、编码、PROFILE/AutoRun、Windows PowerShell 被禁用时会失败，且没有手工回退 |
| Git 发现范围不一致 | `src/git.rs::git_program` 只查 PATH、Program Files、LocalAppData | 注册表/Scoop/Chocolatey/非标准安装会漏检；Git Bash 与 Git CLI 使用不同发现结果 |
| LAN 能力面仍含 IPv6 | `lan_addresses`/`ws::is_private_lan_address` 接受 ULA；TLS SAN 含 `::1`；监听只绑 IPv4 | 设置页可能展示实际打不开的 IPv6 URL，证书 SAN 与监听能力不一致 |
| 防火墙和 CA 信任缺少明确引导 | 3443 监听成功后无防火墙状态/指引；`/ca.crt` 只支持下载 | 手机连接超时或浏览器不信任证书时，用户无法判断是服务、网络还是证书问题 |
| 私钥权限仅 Unix 生效 | `src/tls.rs:230-254` 的 `0o600/0o700` 在 Windows 被忽略 | 依赖 `%LOCALAPPDATA%` 默认 ACL；若改到共享目录，CA/服务器私钥可能被其他用户读取 |
| 没有 Windows 原生执行网 | 12 个用例 `#[cfg(unix)]`；仓库没有 Windows workflow | 交叉编译无法证明 ConPTY、进程回收、选择器、ACL、Git 和桌面交互 |
| `session_directory` Windows 标签错误 | `src/ws.rs:597-603` 两个分支都返回 `$HOME` | WebSocket 事件与本地/REST 的 `%USERPROFILE%` 文案不一致 |
| 启动脚本只杀两个直接 PID | `start.ps1` 的 finally 只 `Stop-Process` backend/frontend | Vite 子进程和 PTY 后代没有统一收口路径 |

### 关于 Ctrl+V 的修正

xterm.js 5.5 已在 `textarea` 和终端元素上安装 `paste` 监听。该版本还会把 Ctrl+V 编码为 `0x16` 并取消默认按键。ConPTY 元数据就绪后，两个终端的键盘回调跳过 xterm 的 Ctrl+V 编码，浏览器继续派发 `paste`。验收检查粘贴一次、无 `0x16`，并验证 Ctrl+C 无选区时发出 ETX。

## 4. 目标架构

### 4.1 模块边界

```text
src/
  main.rs                 // 路由、CLI、配置；调用 platform 能力
  session.rs              // 会话协调、revision、PTY 历史；不直接写 Win32 FFI
  ws.rs                   // ready.pty 元数据、IPv4 Host/Origin 检查
  tls.rs                  // IPv4 SAN、证书生命周期；调用 ACL 钩子
  git.rs                  // Git 命令与路径安全；调用共享 Git resolver
  platform/
    mod.rs                // ShellChoice/ShellLaunch/PickOutcome/CleanupPolicy
    unix.rs               // 保持现有 process group、picker 行为
    windows/
      mod.rs
      shell.rs            // PATH/PATHEXT、PowerShell、COMSPEC、Git Bash
      gitbash.rs          // ZCode 风格完整安装布局发现
      process.rs          // Job Object RAII、accounting、terminate/wait
      pty_host.rs         // Windows-only host 二进制逻辑
      acl.rs              // identity/key 当前用户 ACL
      version.rs          // RtlGetVersion 读取 Windows build
      net.rs              // IPv4-only LAN 选择和防火墙提示
frontend/src/
  lanAccess.ts            // 仅 IPv4 URL 校验/展示
  terminalClipboard.ts    // 不重复处理 Ctrl+V；补 e2e
  terminalDataTransform.ts // 移植窄范围 PowerShell redraw 归一化
  App.vue                 // 本地终端 windowsPty、shell 选择、手工路径回退
  components/RemoteTerminal.vue // 远端终端同样设置 windowsPty
```

`Cargo.toml` 增加 `myserver-pty-host` 二进制和仅 Windows 的 `windows-sys` 依赖。`cargo build` 必须同时产生 `myserver.exe` 和 `myserver-pty-host.exe`，`cargo build --release` 也一样。

### 4.2 核心类型

```rust
enum ShellDialect { PowerShell7, WindowsPowerShell, Cmd, GitBash }

struct ShellChoice {
    id: String,              // 由后端生成的稳定 ID，例如 "git-bash:C:\\Program Files\\Git\\bin\\bash.exe"
    dialect: ShellDialect,
    program: PathBuf,
    display: String,
    source: ShellSource,     // System / Path / Registry / User
}

struct ShellLaunch {
    choice: ShellChoice,
    args: Vec<OsString>,
    working_dir: PathBuf,
}

enum CleanupPolicy {
    Unix,
    WindowsJob { job: ProcessJob, root: OwnedChild },
    WindowsTaskkill { root: OwnedChild }, // 仅降级 fallback
}
```

`SessionManager` 不再只保存一个 `program: String`；它保存已解析的 `ShellLaunch`。Windows 每个 Session 有独立 Job，不能使用全局 Job。

### 4.3 Shell 解析与发现

后端产生所有 shell 选项，前端只展示和提交 ID。

1. 解析 Windows 环境变量名时大小写不敏感。
2. 可执行文件检查：绝对/相对路径要求是文件且不是目录；单个名字按 `PATH` 和 `PATHEXT` 顺序尝试；Windows 不要求 POSIX `X_OK`。
3. 自动候选顺序（ZCode 方案，实验后确认默认值）：
   `pwsh.exe → %SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe → %COMSPEC% → %SystemRoot%\System32\cmd.exe → PATH cmd.exe`。
4. 可选列表：CMD、Windows PowerShell、PowerShell 7、认证过的 Git Bash。
5. Git Bash 发现规则：
   - `%ProgramFiles%\Git\bin\bash.exe`、`%ProgramFiles(x86)%\...`；
   - 每个 PATH `git.exe` 的 `..\bin\bash.exe` / `..\..\bin\bash.exe`；
   - `ProgramFiles`、`ProgramFiles(x86)`、`ProgramW6432`、`GIT_INSTALL_ROOT`；
   - HKCU/HKLM `Software\GitForWindows\InstallPath`；
   - 有明确线索的 Scoop/Chocolatey 根；
   - 仅接受同时存在 `bin/bash.exe`、`cmd/git.exe`、`git-bash.exe` 的完整安装。
6. `GET /api/local/shells` 返回 `{ selected, selectionAvailable, shells[] }`；`PUT /api/local/shells` 只允许本机 token 和本机 endpoint。`settings.json` 增 `shellId`，缺失/失效时保留旧值并标记 `selectionAvailable=false`，不静默覆盖。
7. 进程只接受 argv 数组，不把用户配置拼成 shell 字符串。Git Bash 直接执行 `bash.exe`，不通过 `cmd /c`。
8. `cwd` 必须存在且通过路径策略。不要像 ZCode 那样对“用户明确选择的项目”静默回退 HOME；回退只适用于“没有项目、新建默认终端”的场景。

### 4.4 Windows 进程托管：推荐的 host + Job 方案

推荐结构：

```text
myserver.exe (Job handle 的唯一长期 owner)
  └─ portable-pty ConPTY
       └─ myserver-pty-host.exe
            ├─ Open existing named Job
            ├─ Create chosen shell with CREATE_SUSPENDED
            ├─ AssignProcessToJobObject(job, shell)
            ├─ control pipe: ready <shellPid>
            ├─ wait for "resume"
            ├─ ResumeThread(shell)
            ├─ close its Job handle       // server 保持唯一长期 handle
            └─ wait shell exit, report exit code, then exit
```

生命周期：

```text
create
  ├─ 生成随机 Job 名和控制管道名
  ├─ CreateJobObjectW + JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
  ├─ 在 ConPTY 中启动 myserver-pty-host；传入 Job 名、控制管道名和随机 token
  ├─ host 打开现有 Job，创建 shell 并保持 suspended，assign 成功后发送 ready
  ├─ server 查询 Job：ActiveProcesses >= 1，才允许 host 恢复 shell
  ├─ host ResumeThread，关闭自己的 Job handle
  └─ 只有 ready + accounting 通过才向浏览器发 session ready

end / server shutdown / natural shell exit
  ├─ 停止接受输入
  ├─ TerminateJobObject（若 shell 已自然退出但 Job 仍有成员，也必须清空剩余成员）
  ├─ QueryInformationJobObject 轮询 ActiveProcesses == 0，最多 2s
  ├─ 关闭 Job handle，再结束仍存活的 host root
  └─ 超时返回 treeCleanup=degraded + residualCount，不能谎报成功
```

关键不变量：

- **Job 在 shell 恢复前建立归属**。不能把 spawn 后再 `AssignProcessToJobObject` 作为正常路径，ZCode 的 MCP 原型已明确说明该方案存在派生竞态。
- **shell 恢复后 host 释放 Job handle，server 只保留一个长期 handle**。这样 server 崩溃时最后一个 handle 关闭，`KILL_ON_JOB_CLOSE` 会终止 shell 及其后代；host 崩溃时由 server 检测 host 进程/控制管道 EOF，主动调用 `TerminateJobObject`。
- **host 的控制权不靠 PID 数字**。ready 必须带随机 token，并核对 Job accounting；PID 只用于诊断。
- **不按进程名或全局进程表强杀**。只有 Job API 不可用或被用户明确允许降级时，才使用已持有 root handle 的 `taskkill.exe /PID <owned-pid> /T /F`，超时 2 秒并报告 residual。
- **host 自身处理 Ctrl+C 但 shell 正常接收**：host 安装每进程 console ctrl handler；不要设置会影响子进程继承的全局忽略标志。用户在终端按 Ctrl+C 不应杀掉 host。
- **Ctrl+C 输入**在 host 创建 shell 前调用 `SetConsoleCtrlHandler(NULL, FALSE)` 清除子进程可继承的忽略标志，再为 host 自身注册处理器。本地和远端 xterm 继续经 WebSocket `input` 发送 ETX。原生 CMD 验收检查前台进程退出、Job 成员数回到 1、下一条命令输出与最终 Job 归零。
- **server 关闭先显式调用 `SessionManager::end_all()`**，并发收口所有 Session，总 deadline 5 秒；随后再退出进程。`start.ps1` 对 backend 的 `Stop-Process` 只能作为最后防线，真正的 PTY 清理由 server Job handle 完成。

并行实验结论与门禁：

- 已在一个 scratch Job Object 原型中（Wine，非原生 Windows）观察到 `cmd.exe + ping.exe` 时 `ActiveProcesses=2`，`TerminateJobObject` 后为 `0`。这支持 API 形状，**不证明 ConPTY 继承或原生 Windows 行为**。
- Phase 0 必须在真实 Windows/MSVC 上跑一个 ConPTY 内的 `myserver-pty-host` 原型，覆盖：host 启动、Job open、suspended shell、assign、ready/resume、中文输出、resize、Ctrl+C、shell 自然退出、杀 host、杀 server、Job active process 归零。
- 如果真实 Windows 证明“ConPTY 内 host 再创建 shell”无法可靠继承控制台，备选方案是为 `portable-pty` 的 Windows spawn 增加 `PROC_THREAD_ATTRIBUTE_JOB_LIST` / suspended-resume 能力；不能退回 post-spawn attach。

### 4.5 ConPTY 与 xterm 协议

1. `Session::spawn` 产生 `WindowsPtyInfo { backend: "conpty", build_number: Option<u32> }`；build number 用 `RtlGetVersion` 获取，失败时省略。
2. `/ws` 的 `ready` 增加：
   ```json
   { "pty": { "backend": "conpty", "buildNumber": 22631 } }
   ```
3. `App.vue` 与 `RemoteTerminal.vue` 在写入 backlog 前设置：
   ```ts
   term.options.windowsPty = { backend: 'conpty', buildNumber }
   ```
4. 前端仅在服务端 shell 是 PowerShell/`pwsh` 且数据满足 ZCode `normalizePowerShellReadlineRedraw` 的窄条件时，把该行编辑重绘中的 ANSI `40m` 改成 `49m`；普通命令输出不改写。
5. ConPTY 上 Ctrl+V 通过浏览器原生 paste 事件和 xterm 的现有监听。有选区时本机 Ctrl+C 复制，无选区时 Ctrl+C 发出 ETX。

### 4.6 项目根目录、Windows 路径与选择器

默认仍以 `%USERPROFILE%` 为起始/默认工作区，但不要把“HOME 内”作为唯一可用位置：

- `settings.json` 增 `projectRoots: []`。为空时默认只有 `%USERPROFILE%`；用户在本机选择器/手动路径中选中 HOME 外的目录时，明确询问是否把该目录（或其父目录）加入 `projectRoots`。
- 远程 token 仍不能选择任意目录，只能使用已打开项目或已有终端的项目目录；远程 Git 读取继续走“打开项目/在线会话”白名单。
- 本地 UI 应支持 `D:\repo`、UNC `\\server\share\repo`、映射网络盘；默认拒绝 `\\.\` 设备命名空间、root drive 本身作为项目（除非用户明确添加）和越界输入。
- 路径比较使用组件级 Windows 语义：盘符大小写不敏感、反斜杠/正斜杠等价、canonicalize 后再比较；不要把普通字符串前缀当安全边界。
- `.git` 保护检查最终路径每个已有组件和短名别名（例如 `GIT~1`、尾随点/空格形式），防止绕过。
- 选择器仍可保留 PowerShell/WinForms，但必须改为：
  - 使用 `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe` 绝对路径；
  - 常量脚本用 `-EncodedCommand`，起始路径通过环境变量 `MYSERVER_PICKER_START` 传入，不把路径嵌入脚本源码；
  - `-NoProfile -NonInteractive -STA`，UTF-8 输出，设超时；
  - 取消返回 204，失败返回稳定 `picker_unavailable`。
- 增加本机手工路径入口/API：`POST /api/local/project-path/resolve`，只用 argv/环境变量，不做 shell 拼接；输入支持 `~`、`%USERPROFILE%`、`%HOME%`，canonicalize 后按 `projectRoots` 规则返回。
- 修复 `src/ws.rs::session_directory`：Windows 主目录返回 `%USERPROFILE%`，不要返回 `$HOME`。

### 4.7 Git for Windows

- 抽出一个共享 `GitInstallation` resolver：
  - `PATH` + `PATHEXT`，先验证文件而不是只信任路径字符串；
  - `%ProgramFiles%\Git\cmd\git.exe`、`%ProgramFiles(x86)%\Git\cmd\git.exe`、`%LOCALAPPDATA%\Programs\Git\cmd\git.exe`；
  - `HKLM/HKCU Software\GitForWindows\InstallPath`；
  - Scoop/Chocolatey 明确线索；
  - Git Bash 与 Git CLI 共用安装 root 发现，但分别校验 `cmd/git.exe` 与 `bin/bash.exe`。
- `run_git` 继续使用 argv、`-C`、`GIT_OPTIONAL_LOCKS=0`、`GIT_TERMINAL_PROMPT=0`、`GIT_EDITOR=:`、超时和独立 stdout/stderr reader；超时要等待进程结束并返回稳定错误。
- Windows 测试环境必须显式把 Git for Windows/MinGit 放到 PATH。没有 Git 时测试失败原因应是“缺少 Git”，不能让 6 个 Git 测试以 `program not found` 混在业务失败中。
- UI 在缺 Git 时给安装/加 PATH 指引；服务端启动不应因未安装 Git 直接退出。

### 4.8 LAN IPv4、防火墙、TLS、CA 与 ACL

**IPv4-only：**

- `--listen` 只接受 IPv4 loopback；拒绝 IPv6 listen。
- `lan_addresses()` 只返回非 loopback 的 IPv4 RFC1918 地址，过滤 Docker/Hyper-V/WSL/网桥/VPN 等虚拟接口。
- `ws::is_private_lan_address(IpAddr::V6(_))` 固定返回 `false`；`host_is_reachable` 拒绝 IPv6 Host/Origin。
- `tls.rs` 的 SAN 只有 `localhost`、`127.0.0.1` 和当前 LAN IPv4 地址；不加入 `::1`，不把 IPv6 地址写进证书。
- 设置页、`remote_service_payload`、二维码和复制链接都不生成 IPv6 URL。

**防火墙：**

- 开启 LAN 后服务只报告本机监听 IPv4 地址和端口，不自动提权修改系统防火墙。
- 设置页给出单行、可直接复制的 PowerShell 放行命令（不要混用 CMD `^` 续行符）并明确“需要管理员权限/用户确认”。例如：
  ```powershell
  New-NetFirewallRule -DisplayName 'myserver LAN terminal' -Direction Inbound -Action Allow -Protocol TCP -LocalPort 3443
  ```
- 连接失败时 UI 应区分：监听失败、监听成功但可能被防火墙阻断、证书不受信任、PIN/令牌错误。

**TLS/CA：**

- CA 保留 `/ca.crt`；增加本机 token 独占、显式用户触发的 `POST /api/local/ca/trust`：
  - 使用 `%SystemRoot%\System32\certutil.exe -f -user -addstore Root <ca-cert.pem>`，argv 调用、10 秒超时；
  - 远程 token 永远不能调用；
  - 不静默安装，只展示“安装到当前用户受信任根证书”按钮和手动导入说明；
  - 安装失败保留下载/指纹路径与 stderr，不阻断本地终端或 HTTPS 直连绕过。
- LAN IPv4 地址变化时，在同一 CA 下重新签发 server leaf 并原子重启 LAN listener；保留已有 PTY 和 remote token。设置页显示 CA 指纹。
- 私钥 ACL：`identity`、`ca-key.pem`、`server-key.pem` 创建后尝试用 `icacls.exe` 移除继承并只授予当前用户、SYSTEM、Administrators（使用 SID 避免本地化问题）。ACL 设置失败时：本地终端继续可用，LAN HTTPS 给明确安全错误或需用户明确接受降级，不能假装私钥已受保护。

### 4.9 启动脚本和发布产物

- `start.ps1` 在构建后检查 `target\debug\myserver.exe` 和 `target\debug\myserver-pty-host.exe` 都存在；缺失时启动失败。
- 脚本退出时：
  - 先让 backend 接收 Ctrl+C/退出信号，让其 `end_all()` 收口 Job；
  - 对 Vite/frontend 使用 `taskkill.exe /PID <frontend_pid> /T /F` 兜底，防止 Node/esbuild 后代残留；
  - 最后才停止 backend root。
- `cargo build --release` 产物必须同时包含两个 Windows PE 可执行文件；单服务模式不需要 Vite/Node 才能运行。
- 修正现有 Rust warning（未使用 `OpenProject` import、未使用 `subscribe_lifecycle`/`api_json_request_for`），这样 Windows CI 才能启用 `clippy -D warnings`。

## 5. Windows 原生执行矩阵

状态：**Auto** = Windows/Linux 自动运行；**Native-real** = 真实 Windows 主机/桌面交互；**Manual** = 有明确脚本的人工验收；**Negative** = 预期拒绝；**Skip** = 有理由的非目标。

| 层 | 场景 | 执行方式 | 验收标准 |
|---|---|---|---|
| 编译门禁 | Windows x64 MSVC `fmt + clippy + check + test + release` | Auto，真实 Windows runner | 两个 PE 产物存在；无 compile/clippy warning；测试报告写入 artifact |
| 交叉门禁 | Linux `x86_64-pc-windows-gnullvm` `cargo check --all-targets` | Auto，Linux runner | 通过；仅证明 cfg/类型/依赖，不能替代 Native-real |
| 交叉说明 | `x86_64-pc-windows-gnu` | Auto/可选 | 只做 `cargo check`；若测试链接缺 `libgcc_eh/libgcc`，记录为工具链缺失，不记产品失败 |
| Rust 单测 | shell 发现、PATHEXT、Git Bash 完整布局、路径 containment、IPv4 filter、Job 状态机、CA/TLS 文件 | Auto | 注入 fixture 全通过；不存在 `cfg(unix)` 隐藏共享逻辑 |
| PTY 集成 | CMD / Windows PowerShell 5.1 / pwsh 7 / Git Bash 分别创建终端 | Native-real/Manual | prompt 出现；`echo`/中文/空格路径/输入输出正确；shell label 正确 |
| ConPTY 显示 | resize 前后滚动、PowerShell/PSReadLine 输入、远程重连 | Native-real + Browser e2e | `windowsPty` 在输出前设置；无旧坐标重绘；`normalizePowerShellReadlineRedraw` 只命中目标 redraw |
| 剪贴板 | Ctrl+C 有选区/无选区、Ctrl+V、Ctrl+Insert/Shift+Insert | Browser e2e | 复制、SIGINT、一次粘贴；不重复发送 Ctrl+V |
| 生命周期 | shell → node/python 孙进程 → end；重复 end；并发 end | Native-real，20 轮 | `ActiveProcesses=0`；无残留进程；每个 session 一次终态事件 |
| 自然退出 | 输入 `exit`，后台仍有子进程 | Native-real | 先移除 session，再清理 Job 剩余成员；无孤儿 |
| 服务退出 | 两个 session + 子进程，Ctrl+C backend | Native-real/Manual | LAN/HTTP 停止后 `end_all()`，5 秒内 Job 归零；日志记 residual |
| Host 崩溃 | 杀 `myserver-pty-host.exe` | Native-real | server 检测 EOF/child exit，调用 `TerminateJobObject`；无 shell 残留 |
| Server 崩溃 | 杀 `myserver.exe` | Native-real | host 检测父死/控制断开并清理，或最后 Job handle 关闭触发 `KILL_ON_JOB_CLOSE`；无孤儿 |
| Shell 缺失 | `pwsh`/PowerShell/Git Bash 分别不存在或路径过期 | Auto fixture + Native-real | 自动回退到下一候选；用户选中的失效 shell 给明确错误，不静默改选 |
| 工作目录 | `C:\Users\用户 名\repo`、`D:\repo`、UNC、映射盘、目录被删 | Auto + Native-real | 允许根内路径准确启动；失效/越界目录稳定报错；不静默启动到 HOME |
| 选择器 | 选择/取消、Unicode、含单引号/`&`/括号路径、Windows PowerShell 禁用 | Native-real/Manual | 选择返回 canonical path；取消 204；无 PowerShell 子进程残留；手工路径可用 |
| Git | PATH、Program Files、注册表、Scoop/Chocolatey 安装；无 Git；非 repo；10 秒挂起 | Auto + Native-real | 所有 Git 视图可用；无 Git 有安装指引；超时进程树被收口 |
| Git 路径语义 | Unicode/空格、CRLF/autocrlf、大小写、junction、8.3、`.git.`/`GIT~1` | Auto + Native-real | 路径正确显示/打开；`.git` 别名/逃逸被拒绝；不修改用户 Git 配置 |
| IPv4 LAN | IPv4-only 开关、端口占用、虚拟网卡过滤、同机第二进程、真机 WLAN | Auto + Native-real | 只出现 IPv4 RFC1918 URL；绑定/地址选择正确；端口冲突明确 |
| IPv6 负向 | 启动 `--listen [::1]`、IPv6 Host/Origin、IPv6 ULA 接口 | Negative，Auto | 全部拒绝/隐藏；不生成 IPv6 URL、SAN、socket fallback |
| 防火墙 | 首轮开启、规则未放行、管理员放行后 | Manual-real | UI 给出单行可复制命令；不自动提权；用户确认真机可达 |
| CA/IP 变化 | 下载 CA、显式导入、Wi-Fi 切换 IP | Native-real/Manual | 同一 CA 指纹稳定；server SAN 更新；旧 token/session 保留；证书错误有提示 |
| 私钥 ACL | 新建 identity、重启复用、第二低权限账户读取 | Native-real/Manual | 非授权账户不可读；ACL 设置失败可见，不假报安全 |
| 启动脚本 | `.\start.ps1`、`.\start.bat`、Ctrl+C、backend/frontend 异常退出 | Native-real/Manual | 端口检查、构建产物检查、两个服务树全部停止，无 Node/PTY 残留 |
| 清理规则 | 测试子进程仍在 cwd、打开句柄、删除临时目录 | Auto | 先 terminate→wait→空 Job→删 cwd；只对瞬时锁做短重试，不用 sleep 掩盖活进程 |
| Skip 政策 | POSIX signal、WSL、IPv6、远程结束 session、公共互联网 | Skip + 说明 | 每条 skip 写明“Windows 无对应产品或明确非目标”；不能以 `cfg(unix)` 跳过共享功能 |

### 5.1 配置和环境事实

- 所有 Windows job 记录 `OS build / rustc / cargo / Node / Git / 配置目录 / shell 路径 / PTY backend`，作为 artifact。
- Windows 测试必须把 Git for Windows 的 `cmd` 目录或 MinGit 放到 PATH；否则 Git 测试按“runner 缺依赖”标红，而不是把 500 当业务结果。
- CRLF 源码断言先做 `\r\n → \n`；临时路径统一用 `PathBuf`/Windows 原生 API 构造。
- Windows 无法删除仍被进程作为 cwd 的目录；测试 teardown 必须检查进程已退出后再清理。
- Wine 只允许验证 PID/Job API 形状和纯逻辑；不得把 Wine ConPTY、Wine ACL、Wine 防火墙当作原生通过。

## 6. 分阶段实施与验收

### Phase 0：真实 Windows 探针（硬门禁）

在真实 Windows/MSVC 上完成并记录结果：

1. 复现当前 `cmd`/Windows PowerShell/PowerShell 7/Git Bash 启动、中文输出、resize、Ctrl+C、自然退出和 end；
2. 跑 `myserver-pty-host` 形状的 ConPTY 探针，验证 Job before resume、ready/resume、host 退出、server 崩溃和 Job accounting；
3. 跑 PowerShell picker 绝对路径、环境变量起始目录和手工回退；
4. 验证 xterm `windowsPty` 与 PowerShell redraw 归一化；
5. 建立 Windows x64 MSVC CI baseline。

门禁：只要 Job 归属、ConPTY 控制台继承或原生测试环境任一不稳定，就停在 Phase 0 调整架构，不把不稳定状态包装成“Phase 1 已完成”。

### Phase 1：终端核心与进程收口

- 落地 `platform/windows/shell.rs`、`process.rs`、`pty_host.rs`、`version.rs`；
- `SessionManager::end_all()`、显式 shutdown、Job 2 秒清空等待、degraded/residual 错误；
- `ready.pty`、本地/远端 `windowsPty`、PowerShell redraw 归一化；
- shell 可选 API、默认 shell 覆盖（产品决定见 §7）。

验收：

```powershell
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
npm --prefix frontend test
npm --prefix frontend run build
```

Native-real 门禁：4 种 shell 启动/退出，20 轮 shell→孙进程→end 零 residual，host/server 崩溃无 shell 残留。

### Phase 2：项目、选择器和 Git

- `projectRoots` 与 Windows 路径 containment；
- 绝对路径 + `-EncodedCommand` + 环境变量起始目录的 PowerShell picker；
- 本机手工路径解析 API/UI；
- 共享 Git/Git Bash resolver、MinGit 测试环境、Git timeout 收口。

验收：Phase 2 的路径/picker/Git 矩阵全部通过；`D:\repo`/UNC 在用户显式添加 root 后可打开，越界与 `.git` 别名负向测试通过。

### Phase 3：IPv4 LAN、TLS、防火墙与 ACL

- 移除 IPv6 能力面、SAN、Host guard；
- IPv4 private 地址枚举和虚拟网卡过滤；
- 显式当前用户 CA 信任按钮、IP 变化重签/重启 LAN listener；
- 私钥 ACL、防火墙单行指引、错误分层。

验收：真实 Windows + 手机 IPv4 WSS 配对和输入成功；IPv6 全部拒绝；CA 导入失败不泄漏远程能力；ACL 第二账户不可读；防火墙未放行时 UI 给出准确原因。

### Phase 4：发布与 CI 收口

- `start.ps1` 产物检查、Ctrl+C/finally 树收口；
- Windows MSVC CI、Linux gnullvm cross gate、真实 Windows 手工/自动化报告；
- release package 包含两个 exe，记录 OS build 和测试日志。

Windows 关键验收命令：

```powershell
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
npm --prefix frontend ci
npm --prefix frontend test
npm --prefix frontend run build
.\start.ps1
```

Linux 交叉门禁：

```sh
cargo fmt --all --check
cargo test --all-targets
cargo check --all-targets --target x86_64-pc-windows-gnullvm
(cd frontend && npm test && npm run build)
```

## 7. 明确排除与当前采用的推荐默认值

### 排除

- IPv6、dual-stack、IPv6 LAN URL/SAN/Host/Origin；
- WSL/Cygwin/MSYS2 作为内置终端后端；
- 远程 token 结束终端、选择任意 HOME 外目录、修改 CA 信任或防火墙；
- 自动管理员提权修改 Windows Firewall；
- 静默安装根证书；
- 公共互联网反向代理和 SSH 传输。

本轮未收到对产品默认值的单独确认，代码采用以下推荐值：

1. **默认 shell**：`pwsh → Windows PowerShell → ComSpec → CMD`，并保留本机用户覆盖。
2. **Job API 失败**：允许有界 `taskkill /T /F` 降级，报告 `treeCleanup=degraded` 和 residual。
3. **HOME 外项目**：启用本机用户明确授权的 `projectRoots`，远程 token 仍受打开项目/在线终端限制。
4. **CA 信任入口**：提供本机 token 独占、显式确认的当前用户 CA 信任按钮。
5. **Windows ARM64 / Server / 旧 Windows 版本**：本规格先承诺 x64 桌面 Windows 10 22H2/11。
6. **WSL 与远程 SSH**：留作独立能力，不纳入本轮范围。

## 8. 已观察到的实验结论与尚未证明的部分

已由当前实现/scratch 原型观察到：

- `cargo check --all-targets --target x86_64-pc-windows-gnu` 与 `x86_64-pc-windows-gnullvm` 均通过（check，不是 native runtime）。
- gnullvm 测试二进制在 Wine 中可见 46 个 Windows 测试；未提供 Git 时 40 通过/6 个因 `git` 缺失失败；注入 MinGit 后 46/46 通过（Wine，不是原生 Windows）。
- scratch Job Object 原型（Wine）`ActiveProcesses=2 → TerminateJobObject → 0`，支持 Job API 形状，但不证明 ConPTY/host 继承。
- xterm.js 5.5 源码已包含原生 `paste` 事件监听和 `windowsPty` 类型；因此不重复实现 Ctrl+V。

尚未证明、必须留待真实 Windows runner 验收：

- ConPTY 内 host 再创建 shell 的继承和 Ctrl+C 行为；
- 真实 Windows 上 Job accounting、host/server 崩溃与 `KILL_ON_JOB_CLOSE`；
- Windows PowerShell picker 的 STA/桌面表现与无残留退出；
- Windows ACL、Firewall、证书存储、Wi-Fi 切换后的 IPv4 leaf 更新；
- GitHub `windows-latest` 上是否有可用的交互式桌面和真实 Git/ConPTY 配置；没有时使用真实 Windows 机器补 Native-real 结果。

### 本轮 Linux 验证记录

截至 2026-12-27，本机 Linux 已执行以下命令：

- `cargo fmt --all --check` 通过。
- `cargo test --all-targets` 通过，95 项。
- `cargo clippy --all-targets -- -D warnings` 通过。
- `cargo check --all-targets --target x86_64-pc-windows-gnullvm` 通过。
- `cargo clippy --all-targets --target x86_64-pc-windows-gnullvm -- -D warnings` 通过。
- `npm --prefix frontend test` 通过，99 项。
- `npm --prefix frontend run build` 通过，Vite 报告现有大 bundle 提示。
- `MYSERVER_E2E_SKIP_BUILD=1 npm --prefix frontend run test:e2e` 通过 Linux Chromium 会话生命周期场景。该次运行使用 `pty.backend=native`，Windows clipboard 分支未运行。

这些结果验证共享行为、Windows 条件编译和前端回归。它们没有执行 ConPTY、Job Object、PowerShell picker、Windows ACL、证书存储或真实网络验收。
