# myserver — 本机浏览器终端

Rust 在本机创建一个真实 PTY shell，Vue + TypeScript + Vite 提供浏览器界面。命令、Codex 和 Git 都在本机运行，浏览器只负责显示终端与转发按键。

## 一键启动

需要 Rust、Node.js/npm 和本机可用的 shell（Unix 使用 `$SHELL`，Windows 使用 `%COMSPEC%`）。在仓库根目录执行：

```sh
./start.sh
```

Windows 下双击 `start.bat`，或在 PowerShell 中执行：

```powershell
.\start.ps1
```

脚本会编译并启动 Rust 服务，同时在固定端口 `8888` 启动 Vite 开发服务器。打开 `http://127.0.0.1:8888`，按 `Ctrl+C` 会同时停止前后端。

Rust 后端默认使用 `127.0.0.1:3000`；如果该端口已被占用，脚本会自动寻找 `3000-3099` 中的空闲端口，并同步给 Vite 代理。也可通过 `MYSERVER_BACKEND_PORT=端口 ./start.sh` 指定后端端口；PowerShell 下可执行 `$env:MYSERVER_BACKEND_PORT = '3001'; .\start.ps1`。

## 开发时运行

```sh
# 终端 A：Rust WebSocket 服务
cargo run

# 终端 B：Vue + Vite 开发服务器
cd frontend
npm install
npm run dev
```

打开 `http://127.0.0.1:8888`。Vite 会把 `/ws` 和 `/api` 代理到 `127.0.0.1:3000`；后端端口不同时可执行 `MYSERVER_BACKEND_PORT=3001 npm run dev`。

## 单服务运行

```sh
cd frontend
npm install
npm run build
cd ..
cargo run --release
```

访问 `http://127.0.0.1:3000`。Rust 默认只监听 `127.0.0.1:3000`，也可用 `--listen 127.0.0.1:端口` 修改；非回环地址会被拒绝。

## 会话行为

- 点击“连接终端”后，Rust 才在当前用户主目录启动 shell 的 PTY（Unix 为 `$SHELL`，Windows 为 `%COMSPEC%`）。
- 关闭或刷新页面只会断开 WebSocket；shell 继续运行在本机，重新连接会恢复最近 128 KiB 输出。
- 点击“结束终端”会终止当前 shell；再次连接会创建新终端。
- 提交图可按本地分支、远程分支和 tag 多选过滤，也支持“仅第一父提交”；选择按仓库保存在浏览器中，HEAD 变化会自动刷新。
- 终端会自动采用程序通过 OSC 0/2 发送的标题（例如 Codex 当前任务状态）；手动重命名后固定显示，可在终端右键菜单中恢复自动标题。
- 右侧终端列表可拖动排序，顺序按项目保存；聚焦终端行后可用 Alt+↑/↓ 微调位置。
- 右侧“终端列表”与“新建终端”区之间可拖动分隔条调整高度，双击恢复默认；列表超出可用高度时内部滚动。
- 设置中可调整终端字体大小（12–28 px），终端正文和右侧终端名称会同步更新，设置保存在当前浏览器。
- 设置中可选择本地图片作为终端壁纸；图片保存在当前浏览器的 IndexedDB 中，启用后终端、侧边栏、顶栏和底栏统一使用半透明毛玻璃，遮罩透明度与高斯模糊半径可在设置中调整，移除壁纸后恢复纯色界面。
- 服务启动时生成新的随机配对码；浏览器只在当前标签页的 `sessionStorage` 中记住成功验证过的配对码。
- WebSocket 校验回环 Origin 和配对码，不接受来自远端网页的连接请求。

进入 shell 后即可正常执行 `codex`、`git status`、`cd` 等命令。
