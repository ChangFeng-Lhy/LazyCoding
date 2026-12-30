# Lazy Coding

Lazy Coding 是一个运行在本机的浏览器终端。Rust 服务在项目目录中启动真实 shell 和 PTY，Vue、TypeScript 与 xterm.js 提供终端界面。命令和 Git 操作都在运行服务的电脑上执行。

## 功能

- 在浏览器中管理多个项目和终端会话
- 支持可配置的终端、项目与聚焦快捷键，每个动作可保存两个等价组合键
- 支持本机 shell、终端重连和多标签页会话同步
- 提供 Git 状态、提交历史和差异查看
- 可通过局域网连接手机、平板和其他电脑
- 支持由公网服务器托管正常本地工作台页面并转发请求，本机 `myserver` 主动连接，公网访问等同于正常本地工作台（无密码直通）
- Windows 使用 ConPTY，支持 CMD、Windows PowerShell、PowerShell 7 和 Git Bash

## 环境要求

- Rust stable 工具链，需支持 Rust 2024 edition
- Node.js 22 或更新版本，以及 npm
- Git
- 系统中至少有一个可用 shell

Windows 原生构建使用 x64 MSVC Rust 工具链。Git Bash 作为 shell 使用时需要安装 Git for Windows。

## 快速启动

在项目根目录运行启动脚本。脚本会构建 Rust 开发版服务，并启动 Vite 前端。首次运行时会安装前端依赖。

### Linux 和 macOS

```sh
./start.sh
```

### Windows

可双击 `start.bat`，也可以在 PowerShell 中运行

```powershell
.\start.ps1
```

打开 `http://127.0.0.1:8888`。按 `Ctrl+C` 停止服务。

## 键盘快捷键

打开「设置」→「键盘快捷键」，点击任一动作的两个键位槽之一后直接按下包含 Ctrl、Alt 或 Meta 的组合键，或按 F1–F24 即可修改。`Esc` 取消录制，`Backspace` / `Delete` 清空槽位；若组合键已被其他动作使用，可明确选择替换或取消。

默认绑定如下：

| 动作 | 默认快捷键 |
| --- | --- |
| 上一个项目 | `Ctrl+←` |
| 下一个项目 | `Ctrl+→` |
| 上一个终端 | `Ctrl+↑` |
| 下一个终端 | `Ctrl+↓` |
| 新建终端 | `Alt+N` |
| 退出当前终端 | `Ctrl+Q` |
| 下一个焦点区域 | `F6` |
| 上一个焦点区域 | `Shift+F6` |
| 终端上移 / 下移 | `Alt+Shift+↑` / `Alt+Shift+↓` |

焦点区域按「更改 → 终端 → 终端列表 → 项目」循环，反向为「项目 → 终端列表 → 终端 → 更改」。切换项目会保留当前焦点区域和该项目上次选择的终端；空终端列表仍会停留在可聚焦的空状态锚点。快捷键保存在当前浏览器的本地存储中，旧版 `myserver.shortcuts.v1` 配置会自动迁移。命中快捷键时事件不会写入终端 PTY，未绑定的裸方向键与普通按键继续由终端处理；清空绑定后按键会恢复原生终端或浏览器行为。部分浏览器或操作系统会在网页收到事件前处理保留组合键，`Ctrl+Q`、`F6`、`Shift+F6` 等绑定是否可用取决于实际运行环境，可为同一动作设置第二个槽位作为替代。

## 开发运行

也可以分别启动后端和前端。先在项目根目录启动 Rust 服务

```sh
cargo run
```

再在另一个终端启动 Vite

```sh
cd frontend
npm ci
npm run dev
```

Vite 默认运行于 `127.0.0.1:8888`，并将 `/api`、`/ws` 和 `/ca.crt` 请求转发到 `127.0.0.1:3000`。

如需本机 HTTPS，在启动 Rust 服务和 Vite 前都设置 `MYSERVER_HTTPS=1`。使用自定义 `MYSERVER_CONFIG_DIR` 时，两个进程需要设置为相同目录。

## 生产构建与启动

在项目根目录安装前端依赖并构建前端和 Rust release 二进制

```sh
npm --prefix frontend ci
npm --prefix frontend run build
cargo build --release --bins
```

构建产物如下

- `frontend/dist` 是前端静态文件目录
- `target/release/myserver` 是本地工作台服务
- `target/release/myserver-relay` 是公网页面与转发服务器
- `target/release/myserver-pty-host` 是 Windows PTY 宿主程序，需与服务程序放在同一目录

### Linux 和 macOS

```sh
./target/release/myserver
```

### Windows PowerShell

```powershell
.\target\release\myserver.exe
```

服务默认绑定 `127.0.0.1:3000` 并托管 `frontend/dist`。打开 `http://127.0.0.1:3000`。也可以通过参数指定监听端口和前端目录

```sh
./target/release/myserver --listen 127.0.0.1:3001 --web-root frontend/dist
```

## 端口与配置

| 配置 | 默认值 | 说明 |
| --- | --- | --- |
| `MYSERVER_APP_PORT` | `8888` | 一键启动脚本使用的 Vite 端口。端口被占用时启动失败 |
| `MYSERVER_BACKEND_PORT` | `3000` | 启动脚本和 Vite 使用的 Rust 服务端口。启动脚本未指定时会在 `3000–3099` 中寻找空闲端口 |
| `MYSERVER_HTTPS` | 未设置 | 设为 `1`、`true`、`yes` 或 `on` 后启用本机 HTTPS |
| `MYSERVER_HTTP` | 未设置 | 设为真值后强制本机和局域网入口使用 HTTP / WS |
| `MYSERVER_CONFIG_DIR` | 系统配置目录 | 指定证书和服务设置的存储目录 |
| `MYSERVER_PUBLIC_PORT` | `3397` | 以 IPv4 访问时的公网端口；测试或并行实例可覆盖。`myserver-relay` 默认监听 3397 |
| `MYSERVER_RELAY_TOKEN` | 未设置 | 本机与 relay 必须配置相同的独立随机连接凭据（至少 32 个字符），例如通过 `openssl rand -hex 32` 生成；不应写入仓库或传给浏览器 |
| `MYSERVER_PUBLIC_RELAY_URL` | 未设置 | 可选：覆盖本机连接地址；必须使用新路径 `/__myserver/remote-tunnel`，仅字面回环 IP 允许 `ws://` |
| `MYSERVER_PUBLIC_RELAY_CA` | 未设置 | 可选：指定本机连接信任的自定义 CA PEM；也可把 `relay-ca.pem` 放入配置目录。使用公网 CA 时不需要设置 |

上述端口环境变量主要用于开发启动脚本。直接运行 release 服务时，使用 `--listen 127.0.0.1:端口` 修改本机端口。

`MYSERVER_HTTPS=1` 或 `--https` 会为本机工作台启用 HTTPS。`MYSERVER_HTTP=1` 或 `--http` 会让本机和局域网入口使用 HTTP / WS。

本机工作台只监听 IPv4 回环地址。局域网入口由工作台设置单独启停，默认端口为 `3443`，页面保持 `/remote`。公网服务器独立部署，只提供远程终端页面和受限转发；本机 `myserver` 不开放公网入站端口，而是在设置中启用公网远程后主动连接公网服务器。

## 远程访问

### 局域网

在本机工作台的设置中开启“局域网访问”。服务会显示可用的局域网地址和 `/remote` 链接，远程设备首次连接时需要输入工作台显示的五位 PIN。局域网访问默认使用 HTTPS / WSS，远程设备需要安装并信任服务提供的本地 CA 证书。Windows 防火墙可能还需要允许 TCP `3443` 入站。

关闭局域网访问会断开远程连接并撤销远程会话令牌。远程用户可以连接和创建允许范围内的终端，但不能从远程页面结束终端或修改本机访问设置。

### 公网

公网根地址 `/` 跳转到 `/remote`，与局域网共用远程终端页面；完整工作台仍只在本机。公网 relay 托管静态页面，只转发配对、远程会话、允许项目的只读 Git 查询以及终端相关 WebSocket。本机离线时页面仍能打开并显示离线提示。

1. 先构建前端和二进制。给 relay 和本机 `myserver` 的进程分别配置同一个 `MYSERVER_RELAY_TOKEN`，建议使用独立的服务环境文件，不在命令行里传递密钥。公网服务器使用覆盖公网 IP 或域名的浏览器可信 HTTPS 证书。
2. 在公网服务器运行 `myserver-relay`。以下是直接使用 TLS 监听 `3397` 的示例：

   ```sh
   ./target/release/myserver-relay \
     --listen 0.0.0.0:3397 \
     --web-root frontend/dist \
     --public-origin https://159.75.109.124:3397 \
     --cert /path/to/ip-cert.pem \
     --key /path/to/ip-key.pem
   ```

   如果使用 Nginx 等 HTTPS 反向代理，在可信网络地址（优先 `127.0.0.1`）上运行 relay，可省略 `--cert` / `--key`。代理必须保留公网 Host 和 WebSocket Upgrade，并将 `--public-origin` 设置为浏览器访问的 HTTPS 地址。如果配置 `--trusted-proxy-ip 127.0.0.1`，Nginx 必须覆盖 `X-Real-IP`（例如 `proxy_set_header X-Real-IP $remote_addr;`），而不是沿用客户端头。
3. 在本机工作台填写公网地址并开启「公网远程访问」。本机主动连接 `/__myserver/remote-tunnel`，不需要本机入站端口，也不需要开启局域网访问。远端浏览器输入本机公网设置中显示的 **12 位一次性配对码**（有效期 5 分钟，已用或过期后可在本机重新生成）。局域网仍使用原有五位 PIN。
4. 公网配对只能获得公网远程权限：可以连接现有终端，或在允许的项目内创建终端；不能请求本机工作台会话令牌或更改本机设置。关闭公网访问时撤销公网令牌，不结束本机终端，也不关闭局域网访问。

从旧版本升级时，先停用会转发完整工作台的旧公网入口，再一起更新 relay、前端和本机服务；旧 `/__myserver/tunnel` 和指向本机工作台的独立 `myserver-connector` 不再支持。需要回退时保持公网关闭，不恢复免配对工作台。公网 TLS 在 relay 或反向代理终止，运营方不应记录配对码、访问令牌、请求正文或终端数据。

## 安全与数据

- 本机工作台仅绑定回环地址；公网访问由本机主动连接公网转发服务器，不需要本地公网入站端口
- 公网服务器只托管前端和转发，业务状态与本地终端保留在本机 Rust
- 公网隧道连接器必须认证；浏览器通过一次性公网配对码获得独立的远程令牌，不能进入完整工作台
- 局域网远程仍使用 PIN、独立令牌作用域和本地 CA 证书
- 服务证书及持久化设置保存在系统配置目录，可用 `MYSERVER_CONFIG_DIR` 更改

## 验证

Rust 格式检查、静态检查和测试

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

前端测试和生产构建

```sh
npm --prefix frontend ci
npm --prefix frontend test
npm --prefix frontend run build
```

浏览器端到端测试需要本机安装 Chromium 或 Chrome

```sh
npm --prefix frontend run test:e2e
```

Windows 原生探针需要 PowerShell 7，并且应先构建 Rust 程序和前端

```powershell
pwsh .\scripts\windows-native-probe.ps1 -SkipBuild
```

## 项目文档

- [局域网远程终端规格](docs/remote-terminal-spec.md)
- [公网页面与本地工作台转发规格](docs/remote-relay-access-spec.md)
- [旧公网直连规格（已被取代）](docs/public-remote-access-spec.md)
- [Windows 原生执行验证矩阵](docs/windows-native-execution-matrix-spec.md)
