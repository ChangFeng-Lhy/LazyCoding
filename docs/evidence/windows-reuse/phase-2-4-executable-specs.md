# Windows 项目、网络与发布阶段验收规格

本文件按现有 Windows matrix 中的阶段顺序冻结后续验收范围。每项功能独立达标，阶段门禁没有运行时记为 Pending。Windows 原生验证目标使用用户提供的 `Administrator@10.1.215.160` 和 `D:\code\lazycoding-native-test`。不得清理远端既有 `acceptance-logs` 或 `manual-test-config`。

## 阶段 2 项目路径、选择器与 Git

### 目标与需求 ID

- W2-PATH-01：HOME 外项目只有经本机明确授权后可访问，包含 `D:\code`、Unicode/空格目录、UNC 和映射盘。
- W2-PATH-02：本机手工路径输入支持规格要求的 HOME 变量展开，稳定拒绝不存在、越界和不可访问路径。
- W2-PICK-01：Windows 原生选择器返回 canonical path，取消返回 204，PowerShell picker 退出后无 helper 残留。
- W2-GIT-01：Git for Windows 和 MinGit 从支持来源发现，缺 Git 时返回安装指引。
- W2-GIT-02：Git 文件 API 使用仓库相对路径，支持 Windows separator/case 规则并拒绝 `.git`、短名别名和仓库外 junction。
- W2-GIT-03：Git 子进程有 timeout 和可诊断错误，测试不改写用户 Git 配置。

### 涉及模块与复用路径

- `src/state.rs` 管项目根授权和远端 allowlist。
- `src/main.rs` 管本机路径解析、picker API 和选择器响应。
- `src/platform/windows_path.rs` 提供路径 containment 与 Git metadata 识别。
- `src/platform/shell.rs` 提供 Git/Git Bash 可执行文件发现。
- `src/git.rs` 继续共享 repo 解析、Git 命令、diff/parser 和 API 行为。
- Vue 项目选择器继续消费已有 `/api/local/projects` 和 `/api/local/project-path/resolve`。

### API 与数据兼容

保持既有 JSON field、HTTP status、WebSocket cwd 和 Git file path 格式。既有 `projectRoots` 与 `shellId` 配置缺失时按当前默认兼容。Windows 路径序列化给 Git revision 时统一 `/`，本机文件 IO 使用原生 `PathBuf`。

### 输入、成功与拒绝场景

- 选择 `D:\code` 后确认授权，再打开其下含空格和中文的仓库。
- 用 `C:\Users\用户 名\repo`、UNC 和映射盘执行解析并实际创建 session。
- 手工输入 `..` 越界、未授权盘符、失效 shell、`.git.`、`GIT~1`、junction escape。
- picker 选择、取消、含 `'`、`&`、括号和 Unicode 的路径。
- Git 位于 PATH、Program Files、注册表和明确支持的包管理目录时调用真实状态/提交图/差异。
- Git 缺失和命令超过 deadline 时返回明确错误并结束拥有的子进程。

### 负向测试

- 未授权 HOME 外路径必须拒绝。
- 远端 token 不得增加 projectRoots 或打开新的任意路径。
- `.git` 元数据、目录穿越、绝对路径和 junction 外逃必须拒绝。
- 文件路径无效不得通过拼接 shell command 执行。
- Git hang timeout 后不遗留 Git 进程。

### 可复制命令

Linux 与交叉编译

```sh
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
cargo check --all-targets --target x86_64-pc-windows-gnullvm
```

Windows/MSVC

```powershell
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows-native-probe.ps1 -SkipBuild -InteractivePicker
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows-native-probe.ps1 -SkipBuild -ProjectRoot 'D:\code'
```

probe 未执行 `-InteractivePicker` 时 picker 记为 `Manual-real pending`。路径/Git 自动用例只证明注入 fixture 和 API 行为，不能替代真实 UNC、映射盘或外部 Git 安装布局。

### 退出条件与失败诊断

W2-PATH-01–02、W2-PICK-01 和 W2-GIT-01–03 的负向/正向用例通过。失败需记录输入 path、canonical path、授权决策、Git executable 来源、退出码、stderr 与进程结束结果。UNC/映射盘及桌面 picker 未实测项标为 Manual-real。

## 阶段 3 IPv4 LAN、TLS、Firewall 与 ACL

### 目标与需求 ID

- W3-IPV4-01：LAN socket、URL、SAN、Host/Origin 仅按规格提供 IPv4。
- W3-IPV6-NEG-01：IPv6 listen、Host/Origin 和 ULA interface 不进入 endpoint、URL 或 SAN。
- W3-TLS-01：本机 CA 和 leaf 生命周期稳定，IPv4 地址变化更新 leaf SAN，CA 指纹稳定。
- W3-FW-01：显示可复制的入站防火墙规则提示，不自动提权或静默改系统策略。
- W3-ACL-01：Windows private key 和配置目录 ACL 失败可见，第二低权限用户不能读取私钥。
- W3-WLAN-01：真实无线网卡切换后 endpoint 地址与证书 SAN 收敛。

### 涉及模块与共享路径

- `src/main.rs` 负责 listener、LAN endpoint 开关、地址更新及 firewall 提示。
- `src/ws.rs` 负责 Host/Origin/endpoint scope 的共同拒绝语义。
- `src/tls.rs` 负责 CA/leaf、SAN 和平台 ACL hook。
- `src/state.rs` 负责 endpoint lifecycle，不改变 session owner。
- `frontend/src/lanAccess.ts` 继续解析和展示服务端 IPv4 URL。

### API 与数据兼容

保持既有 settings、remote info、CA 下载与配对 API schema。LAN 默认关闭、远端 endpoint 独立监听和 token scope 不变。证书更新不吊销既有共享 Session。

### 输入、成功与拒绝场景

- LAN 开关关闭/开启、端口占用、可用私有 IPv4 多网卡、虚拟 adapter 过滤。
- 当前 CA 下载和显式当前用户信任。
- Wi-Fi IPv4 地址切换后相同 CA 指纹和新 leaf SAN。
- 非授权 Host/Origin、IPv6 literal、IPv6 ULA、IPv4 loopback/非私有地址。
- 创建 TLS/key 目录并用第二低权限账户验证 ACL。
- firewall 命令复制后由用户手动执行，验证网络可达性。

### 负向测试

- 不得绑定 IPv6 fallback，不得生成 IPv6 LAN URL 或 SAN。
- 外部 Host/Origin 和未授权 token 必须拒绝。
- ACL 设置失败不能记录为 key 已保护。
- LAN disable 必须停止 endpoint 并撤销 endpoint token，已有 PTY 按规格保留。
- 端口被占用时报告具体地址和端口，不伪报 endpoint enabled。

### 可复制命令和门禁含义

Windows 自动 probe

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows-native-probe.ps1 -SkipBuild
```

显式 CA 写入当前用户 Root store 的单独门禁

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows-native-probe.ps1 -SkipBuild -TrustCa
```

Linux 与 Windows 自动测试按统一门禁执行。它们能证明 parser、接口拒绝、TLS 文件流程和条件编译。只有 probe `-TrustCa` 能覆盖当前用户 CA store 写入。ACL 第二用户、真实 Firewall 放行和 WLAN 切换分别标为 `Manual-real`，不能由 runner 自动测试替代。

### 退出条件与失败诊断

W3-IPV4-01、W3-IPV6-NEG-01、W3-TLS-01 的自动验收通过，CA trust probe 实际执行并记录。W3-FW-01、W3-ACL-01 和 W3-WLAN-01 需有真机执行人、绝对日期、操作、输出和失败情况，或明确保留 Manual-real pending。日志包括 interface 名/地址、endpoint state、leaf/CA fingerprint、SAN、Win32 ACL command/status 和拒绝的 Host/Origin。

## 阶段 4 启动、发布、CI 与最终矩阵

### 目标与需求 ID

- W4-START-01：`start.ps1`、`start.bat` 能发现 Rust/Node、选端口、验证 debug/release 产物并显示可访问地址。
- W4-STOP-01：正常 Ctrl+C、后端异常退出和前端退出均按顺序收口 backend session tree 与 frontend child tree。
- W4-ARTIFACT-01：Windows debug/release 都产生 `myserver.exe` 与 `myserver-pty-host.exe`，单服务启动不依赖 Node。
- W4-CI-01：Windows workflow 覆盖 rustfmt、clippy、build、release build、Rust tests、frontend tests/build、browser e2e 和 probe。
- W4-EVIDENCE-01：每条 gate 都有实际运行状态、证明边界、日志路径和 pending owner。

### 涉及模块与共享路径

- `start.ps1`、`start.bat`、`.github/workflows/windows-native.yml` 与 `scripts/windows-native-probe.ps1`。
- `src/main.rs` shutdown path 调用 `SessionManager::end_all()`。
- backend session cleanup 继续调用共享 `Session::end` 和 platform process adapter。
- frontend e2e 保持现有 xterm/WebSocket 输入输出通路。

### API 与数据兼容

不改变 CLI、HTTP/WS、设置或 session schema。debug/release 二进制名保持 matrix 约定。脚本停止顺序保留正常服务端 shutdown API，强杀只用作最后兜底。

### 输入、成功与拒绝场景

- `start.ps1`、`start.bat` 一键启动和 `Ctrl+C`。
- backend/frontend PID 树、端口冲突、构建失败、产物缺失和对端提前崩溃。
- Rust debug/release binaries 与 frontend dist。
- Windows workflow 的 Git Bash 能力、Playwright browser 能力和 artifact 上传。
- Linux fmt/test/clippy、Windows target check、frontend test/build。

### 负向测试

- backend 仍在有存活 session 时脚本不得先杀 host 再结束 Job。
- 缺少 host artifact 时启动失败并列出路径。
- frontend 启动失败时不得遗留 backend/PTY。
- Windows workflow 某个门禁失败时上传可用诊断 artifact。
- 未运行的真实 Firewall、ACL、picker、CA trust 或 WLAN 门禁不得标记通过。

### 可复制统一门禁

Linux

```sh
cargo fmt --all --check
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
cargo check --all-targets --target x86_64-pc-windows-gnullvm
npm --prefix frontend test
npm --prefix frontend run build
npm --prefix frontend run test:e2e
```

Windows/MSVC

```powershell
cargo fmt --all --check
$env:CARGO_TARGET_DIR = 'D:\code\lazycoding-native-test\target-codex-final'
cargo build --bins
cargo clippy --all-targets -- -D warnings
cargo build --release --bins
cargo test --all-targets
npm ci --prefix frontend
npm test --prefix frontend
npm run build --prefix frontend
npm run test:e2e --prefix frontend
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows-native-probe.ps1 -SkipBuild
```

Rust commands prove native Windows APIs compile and tests run under MSVC. Frontend commands prove frontend behavior/build. probe proves its explicit shell discovery, endpoint and shutdown coverage. Script start/stop, UI picker, CA trust, Firewall, second-user ACL and WLAN require their corresponding real/manual action.

### 退出条件與 failure evidence

W4-START-01–W4-CI-01 的自动 gates 全部通过。W4-EVIDENCE-01 对 matrix 每一项注明 `passed`, `failed`, `pending` 或 `manual-real`，且每条 `passed` 附真实输出。最终报告分别列出功能矩阵、行为复用率的冻结分子/分母、第一方源码增删和 vendor/test/docs/generated/scripts/CI 规模。未完成项保留准确状态、原因和复现命令。


## 2026-12-29 执行结果

| 阶段 | 实际修改 | 已通过 | 未关闭的验收 |
| --- | --- | --- | --- |
| 2 | `src/git.rs` 复用 Windows 路径 containment，`src/platform/shell.rs` 与 `src/main.rs` 修正跨平台 fixture。探针接受 `-ProjectRoot` | 原生解析与授权 `D:\code`，Git for Windows 与 Git Bash，嵌套 revision、分隔符、junction 拒绝。共享 B12–B13 两端通过 | 交互 picker、实际 UNC/映射盘、其他 Git 安装布局、真实 Git timeout |
| 3 | `scripts/windows-native-probe.ps1` 兼容系统 PowerShell 5.1 和 PowerShell 7，使用隔离配置 | 真实 Windows HTTPS/API、CA/leaf 初始化、IPv6 CLI 拒绝。两端通过 IPv4 过滤、IPv6 Host/Origin 与 SAN 负向 | 当前用户 CA 导入、第二账号 ACL、Firewall 与 WLAN 切换 |
| 4 | 探针支持 `CARGO_TARGET_DIR`，浏览器测试适配 Windows 可执行路径和 HOME 外工作区 | 两个目标的 Linux 交叉检查，MSVC 全量测试和双 debug/release PE，前端测试与构建、真实 Windows Chromium e2e，两个启动入口的异常退出收口 | GitHub 托管运行、桌面 Ctrl+C 与存活 session 的人工合验 |

总分母保持 13。每项上游共享路径与两端证据、命令退出码、失败过程和完整验收状态见 [最终验收](final-acceptance-20261229.md)。
