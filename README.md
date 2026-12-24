# myserver — 本机浏览器终端

Rust 在本机创建一个真实 PTY shell，Vue + TypeScript + Vite 提供浏览器界面。命令、Codex 和 Git 都在本机运行，浏览器只负责显示终端与转发按键。

## 开发时运行

需要 Rust、Node.js/npm 和本机可用的 `$SHELL`。

```sh
# 终端 A：Rust WebSocket 服务
cargo run

# 终端 B：Vue + Vite 开发服务器
cd frontend
npm install
npm run dev
```

打开 Vite 输出的 `http://127.0.0.1:5173`，输入终端 A 中显示的随机配对码。Vite 会把 `/ws` 代理到 `127.0.0.1:3000`。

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

- 点击“连接终端”后，Rust 才在当前用户主目录启动 `$SHELL` 的 PTY。
- 关闭或刷新页面只会断开 WebSocket；shell 继续运行在本机，重新连接会恢复最近 128 KiB 输出。
- 点击“结束终端”会终止当前 shell；再次连接会创建新终端。
- 服务启动时生成新的随机配对码；浏览器只在当前标签页的 `sessionStorage` 中记住成功验证过的配对码。
- WebSocket 校验回环 Origin 和配对码，不接受来自远端网页的连接请求。

进入 shell 后即可正常执行 `codex`、`git status`、`cd` 等命令。
