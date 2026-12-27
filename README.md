# myserver — 本机浏览器终端

Rust 在本机创建一个真实 PTY shell，Vue + TypeScript + Vite 提供浏览器界面。命令、Codex 和 Git 都在本机运行，浏览器只负责显示终端与转发按键。所有 HTTP 与 WebSocket 连接统一使用 HTTPS / WSS。

## 一键启动

需要 Rust、Node.js/npm 和本机可用的 shell（Unix 使用 `$SHELL`，Windows 使用 `%COMSPEC%`）。在仓库根目录执行：

```sh
./start.sh
```

Windows 下双击 `start.bat`，或在 PowerShell 中执行：

```powershell
.\start.ps1
```

脚本会编译并启动 Rust HTTPS 服务，同时在固定端口 `8888` 启动 Vite HTTPS 开发服务器。打开 `https://127.0.0.1:8888`。按 `Ctrl+C` 会同时停止前后端。

Rust 后端默认使用 `https://127.0.0.1:3000`；如果该端口已被占用，脚本会自动寻找 `3000-3099` 中的空闲端口，并同步给 Vite 代理。也可通过 `MYSERVER_BACKEND_PORT=端口 ./start.sh` 指定后端端口；PowerShell 下可执行 `$env:MYSERVER_BACKEND_PORT = '3001'; .\start.ps1`。

首次启动会生成本地 CA 和 HTTPS 服务器证书。Vite 会复用 Rust 服务生成的同一张证书，因此单独运行开发服务器前需要先启动一次 Rust 后端。

## 开发时运行

```sh
# 终端 A：Rust WebSocket 服务（首次运行同时生成本地 CA 与开发证书）
cargo run

# 终端 B：Vue + Vite HTTPS 开发服务器
cd frontend
npm install
npm run dev
```

打开 `https://127.0.0.1:8888`。Vite 会把 `/ws`、`/api` 和 `/ca.crt` 代理到 `https://127.0.0.1:3000`；后端端口不同时可执行 `MYSERVER_BACKEND_PORT=3001 npm run dev`，并确保两端使用相同的 `MYSERVER_CONFIG_DIR`（如已设置）。

## 单服务运行

```sh
cd frontend
npm install
npm run build
cd ..
cargo run --release
```

访问 `https://127.0.0.1:3000`。可用 `--listen 127.0.0.1:端口` 修改本机监听端口；本机工作台只允许绑定回环地址，局域网监听由应用设置控制。

## 局域网远程终端

- 服务启动时生成一个五位数字 PIN，并显示在启动窗口中。
- 在本机工作台打开“设置”，开启“局域网访问”开关。服务会立即在 `0.0.0.0:3443` 启动独立的 HTTPS / WSS 监听，并列出可用的局域网地址。
- 开关状态会保存到本机配置目录；默认关闭。关闭开关会立即停止 LAN 监听、断开远程 WebSocket，并吊销所有远程会话令牌，但不会结束既有 PTY。
- 手机首次访问前，可先在不信任提示中继续一次，下载 `/ca.crt` 并在系统中安装、信任本地 CA。信任后 HTTPS 与 WSS 不再显示证书警告。
- 手机访问 `https://<电脑局域网 IP>:3443/remote`，输入电脑启动窗口中的五位数字 PIN。PIN 只在首次配对请求中发送一次，成功后换取 256 位随机会话令牌；后续 API 和 WebSocket 只使用令牌。
- PIN 每次服务启动都会重新生成。同一来源 IP 连续输错 5 次后配对锁定 60 秒；达到全局失败上限时暂停新增配对。服务重启后 PIN 和所有令牌都会失效。
- 局域网开关、Git、目录选择等桌面能力只能由本机回环监听上的本机会话使用；远程令牌只能读取在线终端、附加既有 PTY、申请控制权并发送终端输入。

## 会话行为

- 点击“连接终端”后，Rust 才在当前用户主目录启动 shell 的 PTY（Unix 为 `$SHELL`，Windows 为 `%COMSPEC%`）。
- 关闭或刷新页面只会断开 WebSocket；shell 继续运行在本机，重新连接会恢复最近 128 KiB 输出。
- 点击“结束终端”会终止当前 shell；再次连接会创建新终端。
- 同一 PTY 同时只允许一个连接输入和 resize。其他连接保持只读，申请接管时需要当前控制者确认；控制连接断开或 45 秒无心跳后自动释放控制权。
- 远程客户端始终附加既有 session，不能在手机端创建或结束 shell；失效 session 必须重新选择，不会静默启动新 shell。
- 提交图可按本地分支、远程分支和 tag 多选过滤，也支持“仅第一父提交”；选择按仓库保存在浏览器中，HEAD 变化会自动刷新。
- 终端会自动采用程序通过 OSC 0/2 发送的标题（例如 Codex 当前任务状态）；手动重命名后固定显示，可在终端右键菜单中恢复自动标题。
- 右侧终端列表可拖动排序，顺序按项目保存；聚焦终端行后可用 Alt+↑/↓ 微调位置。
- 右侧“终端列表”与“新建终端”区之间可拖动分隔条调整高度，双击恢复默认；列表超出可用高度时内部滚动。
- 设置中可调整终端字体大小（12–28 px），终端正文和右侧终端名称会同步更新，设置保存在当前浏览器。
- 设置中可选择本地图片作为终端壁纸；图片保存在当前浏览器的 IndexedDB 中，启用后终端、侧边栏、顶栏和底栏统一使用半透明毛玻璃，遮罩透明度与高斯模糊半径可在设置中调整，移除壁纸后恢复纯色界面。
- 配对成功后，浏览器只在当前标签页的 `sessionStorage` 中保存随机会话令牌，不保存 PIN。
- 远程终端横屏沿用原页面，竖屏使用单独的移动布局和底部拇指键区。
- 服务会校验 Host、HTTPS Origin 和会话令牌，不接受外部域名或跨源页面连接。

进入 shell 后即可正常执行 `codex`、`git status`、`cd` 等命令。
