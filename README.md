# myserver — 本机浏览器终端

Rust 在本机创建一个真实 PTY shell，Vue + TypeScript + Vite 提供浏览器界面。命令、Codex 和 Git 都在本机运行，浏览器只负责显示终端与转发按键。本机回环工作台默认使用 HTTP / WS，免去自签证书每次都要点击“继续前往”的麻烦；局域网远程入口仍默认使用 HTTPS / WSS（本地 CA + 短期服务器证书）。需要本机也走 HTTPS 时设置 `MYSERVER_HTTPS=1`；仅开发排障时可设置 `MYSERVER_HTTP=1` 强制局域网退回明文。

## 一键启动

需要 Rust、Node.js/npm 和本机可用的 shell。Unix 默认使用 `$SHELL`，Windows 按 `pwsh.exe → powershell.exe → %COMSPEC% → cmd.exe` 探测。Windows 设置可在“默认终端 shell”中选择 CMD、Windows PowerShell、PowerShell 7 或完整安装的 Git Bash。

```sh
./start.sh
```

Windows 下双击 `start.bat`，或在 PowerShell 中执行：

```powershell
.\start.ps1
```

脚本会编译并确认 `myserver.exe` 与 `myserver-pty-host.exe` 均已生成，再启动 Rust 服务和 Vite。默认打开 `http://127.0.0.1:8888`。关闭时先请求 Rust 收口终端 Job，再按进程树结束 Vite 和后端兜底进程。

Rust 后端默认使用 `http://127.0.0.1:3000`；如果该端口已被占用，脚本会自动寻找 `3000-3099` 中的空闲端口，并同步给 Vite 代理。也可通过 `MYSERVER_BACKEND_PORT=端口 ./start.sh` 指定后端端口；PowerShell 下可执行 `$env:MYSERVER_BACKEND_PORT = '3001'; .\start.ps1`。需要本机 HTTPS 时执行 `MYSERVER_HTTPS=1 ./start.sh`（PowerShell 下先设置 `$env:MYSERVER_HTTPS = '1'`）。

服务首次启动仍会为局域网 HTTPS 生成本地 CA 和服务器证书；本机默认 HTTP 不依赖证书。只有设置 `MYSERVER_HTTPS=1` 时 Vite 才复用 Rust 服务生成的同一张证书，此时单独运行开发服务器前需先启动一次 Rust 后端。

## 开发时运行

```sh
# 终端 A：Rust WebSocket 服务（首次运行同时生成本地 CA 与 LAN 服务器证书）
cargo run

# 终端 B：Vue + Vite 开发服务器
cd frontend
npm install
npm run dev
```

打开 `http://127.0.0.1:8888`。Vite 会把 `/ws`、`/api` 和 `/ca.crt` 代理到 `http://127.0.0.1:3000`；后端端口不同时可执行 `MYSERVER_BACKEND_PORT=3001 npm run dev`。如需本机 HTTPS，在启动 Rust 后端和 Vite 前都设置 `MYSERVER_HTTPS=1`，并确保两端使用相同的 `MYSERVER_CONFIG_DIR`（如已设置）。

## 单服务运行

```sh
cd frontend
npm install
npm run build
cd ..
cargo run --release
```

访问 `http://127.0.0.1:3000`。可用 `--listen 127.0.0.1:端口` 修改本机监听端口；本机工作台只允许绑定回环地址，局域网监听由应用设置控制。`--https`（或 `MYSERVER_HTTPS=1`）可让本机也启用 HTTPS；`--http`（或 `MYSERVER_HTTP=1`）会强制局域网也使用明文 HTTP / WS，仅限可信网络。

## 局域网远程终端

- 服务启动时生成一个五位数字 PIN，同时显示在启动窗口和本机工作台顶部；本机工作台会自动建立本机会话，**不需要输入 PIN**。
- 在本机工作台打开“设置”，开启“局域网访问”开关。服务只显示 IPv4 私有地址，并在 `0.0.0.0:3443` 启动独立的 HTTPS / WSS 监听。设置页提供单行 PowerShell 防火墙放行命令，不会自动提权改系统规则。仅开发排障时可通过 `MYSERVER_HTTP=1` 或 `--http` 强制局域网退回 HTTP。
- 开关状态会保存到本机配置目录；默认关闭。关闭开关会立即停止 LAN 监听、断开远程 WebSocket，并吊销所有远程会话令牌，但不会结束既有 PTY。
- 远程设备首次访问前，可下载 `/ca.crt` 并按设备系统说明导入 CA。本机 Windows 设置提供“在本机信任 CA”按钮，确认后通过 `certutil.exe -f -user -addstore Root` 安装到当前用户证书存储。
- 手机、平板或电脑访问 `https://<电脑局域网 IP>:3443/remote`，输入电脑本机工作台顶部显示的五位数字 PIN。只有远程终端需要输入 PIN；PIN 只在首次配对请求中发送一次，成功后换取 256 位随机会话令牌，后续 API 和 WebSocket 只使用令牌。
- 远程设备按**手机 / 平板 / 电脑**三类识别，仅用于界面区分；远程终端连接后可以直接输入，不再需要申请或确认控制权。
- PIN 每次服务启动都会重新生成，只返回给本机回环监听上的本机会话。同一来源 IP 连续输错 5 次后配对锁定 60 秒；达到全局失败上限时暂停新增配对。服务重启后 PIN 和所有令牌都会失效。
- 本机默认允许访问 `%USERPROFILE%`（Unix 为 `$HOME`）。本机用户可在选择文件夹或输入路径后，明确授权其他磁盘目录、UNC 路径或映射盘。远程令牌仍只能读取已打开项目或在线终端项目，并不能授权新的项目根、调用本机 CA 信任或结束终端。
- 设置页只显示真实局域网网卡的访问链接，自动隐藏 Docker、网桥和虚拟机网卡；移动端点击终端不会自动弹出输入法，使用“键盘”按钮按需唤起软键盘。
- 远程页顶部显示电脑当前打开的项目文件夹；选择项目后，下方终端下拉框只列出该项目的终端，并可直接切换终端或选择“新建终端”，不再另设“切换终端”按钮。
- 手机竖屏与平板（横竖屏）使用左侧抽屉；抽屉内联“终端”和“Git”两个视图，Git 显示当前项目的源代码管理内容和只读差异。首次打开默认终端，并在当前页面内存中记住上次选择。顶部 header 不使用安全区 padding，固定保留 `margin-top: 8px`，用于规避 vivo 自带浏览器的顶部偏移问题。

## 会话行为

- 点击“连接终端”后，Rust 才在当前项目目录启动 PTY。Windows 使用 ConPTY，后端通过 ready/resume 协议确认 shell 已加入每会话 Job Object 后再恢复进程。
- 关闭或刷新页面只会断开 WebSocket；shell 继续运行在本机，重新连接会恢复最近 128 KiB 输出。
- 点击“结束终端”会清理整个进程树；Job API 不可用时以有界 `taskkill /T /F` 降级，并返回 `treeCleanup=degraded` 与残留数。服务关闭并发收口所有会话，整体 deadline 为 5 秒。
- 同一 PTY 的所有已配对连接都可以直接输入；本机工作台附加时共享 PTY 始终采用本机视口，远端接入不会压缩本机 Codex CLI 的高度或宽度。仅在没有本机连接时，才由远端连接中的最小行列数决定共享尺寸。
- 远程页可在电脑当前打开的项目文件夹中新建终端；失效 session 需要重新选择或新建，不会在未知目录静默启动 shell。结束终端仍只允许在电脑本机工作台执行。
- 服务端 `SessionManager` 是在线会话集合的唯一事实源：创建、显式结束、PTY 自然退出和改名都在同一把生命周期锁下分配 `epoch + revision`，并向 `/ws/events` 发布 `session_snapshot`、`session_upsert`、`session_removed`。`/api/remote/sessions` 返回同一版本的完整快照。
- 本机工作台和远程页都通过服务端 session ID 幂等合并；`createRequestId` 把本地创建占位项绑定到同一服务端会话。事件重复、乱序、结束后的迟到 upsert 不会生成重复项或幽灵项；检测到修订号缺口、重连或服务重启（epoch 变化）时立即用快照修复，可见页面另有每 10 秒一次的安全快照。
- 远程在电脑当前项目创建终端后，本机已有标签页无需刷新即可在列表看到它；当前实现不自动切换、不聚焦、不弹提示，也不重排已有终端顺序（这些产品偏好见 `docs/evidence/session-lifecycle/README.md` 待确认项）。
- 提交图可按本地分支、远程分支和 tag 多选过滤，也支持“仅第一父提交”；选择按仓库保存在浏览器中，HEAD 变化会自动刷新。
- 终端会自动采用程序通过 OSC 0/2 发送的标题（例如 Codex 当前任务状态）；手动重命名后固定显示，可在终端右键菜单中恢复自动标题。
- 终端名称由服务端统一保存并通过版本化事件实时同步；本机自动标题、手动重命名、其他本机标签页和远程页最终显示同一个名称。
- 右侧终端列表可拖动排序，顺序按项目保存；聚焦终端行后可用 Alt+↑/↓ 微调位置。
- 右侧“终端列表”与“新建终端”区之间可拖动分隔条调整高度，双击恢复默认；列表超出可用高度时内部滚动。
- 设置中可调整终端字体大小（12–28 px），终端正文和右侧终端名称会同步更新，设置保存在当前浏览器。
- 设置中可选择本地图片作为终端壁纸；图片保存在当前浏览器的 IndexedDB 中，启用后终端、侧边栏、顶栏和底栏统一使用半透明毛玻璃，遮罩透明度与高斯模糊半径可在设置中调整，移除壁纸后恢复纯色界面。
- 配对成功后，远程浏览器只在当前标签页的 `sessionStorage` 中保存随机会话令牌，不保存 PIN；本机工作台自动获取本机会话令牌。
- 手机横屏与电脑远程页沿用顶部项目/终端栏；手机竖屏和平板使用左侧抽屉及独立移动布局。
- 服务会校验 Host、同源 Origin 和会话令牌，不接受外部域名或跨源页面连接。

## 验证

Windows 支持面向 x64 Windows 10 22H2 / Windows 11，MSVC 是原生验收目标。Linux 上的 `x86_64-pc-windows-gnullvm` 检查只覆盖 Windows 条件编译和类型，不证明 ConPTY、Job Object、PowerShell 桌面选择器、ACL、证书存储或防火墙可用。

当前 Windows 原生验收状态为 **Native-real pending**。Linux 可执行的代码、测试和交叉检查已经配置，真实 Windows/MSVC 结果仍是发布门禁。`.github/workflows/windows-native.yml` 在 Windows runner 上执行 Rust、前端、ConPTY/Job 和浏览器剪贴板测试。Windows 机器可执行：

```powershell
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
npm --prefix frontend ci
npm --prefix frontend test
npm --prefix frontend run build
pwsh .\scripts\windows-native-probe.ps1 -SkipBuild
```

探针要求 PowerShell 7（`pwsh.exe`）。交互式文件夹选择器需要桌面会话，可运行 `pwsh .\scripts\windows-native-probe.ps1 -SkipBuild -InteractivePicker`。显式 CA 信任探针会修改当前 Windows 用户的 Root 证书存储，可用 `-TrustCa` 单独触发。防火墙放行、第二用户 ACL、真实 WLAN/IP 切换和手机 WSS 配对需要按规格人工验收。

```sh
cargo test
npm --prefix frontend test
npm --prefix frontend run build
MYSERVER_E2E_SKIP_BUILD=1 MYSERVER_E2E_OUTPUT=docs/evidence/session-lifecycle/e2e-result.json npm --prefix frontend run test:e2e
```

`test:e2e` 会启动隔离的 Rust 服务、两个本机 Chromium 标签页和一个 LAN `/remote` 页面，覆盖远程创建、本机重命名/结束、重复创建请求、事件 WebSocket 断开重连和跨标签页收敛。复现证据与候选原型数据见 `docs/evidence/session-lifecycle/`。

进入 shell 后即可正常执行 `codex`、`git status`、`cd` 等命令。
