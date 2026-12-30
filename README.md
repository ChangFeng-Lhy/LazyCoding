# Lazy Coding

Lazy Coding 是一个运行在本机的浏览器终端。Rust 服务在项目目录中启动真实 shell 和 PTY，Vue、TypeScript 与 xterm.js 提供终端界面。命令和 Git 操作都在运行服务的电脑上执行。

## 功能

- 在浏览器中管理多个项目和终端会话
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
| `MYSERVER_PUBLIC_PORT` | `3397` | 公网工作台固定端口；测试或并行实例可覆盖。`myserver-relay` 默认监听该端口 |
| `MYSERVER_PUBLIC_RELAY_URL` | 未设置 | 仅用于测试或把本机连接指向自定义转发地址；正常使用由公网地址自动生成 WSS 地址 |
| `MYSERVER_PUBLIC_RELAY_CA` | 未设置 | 可选：指定本机连接信任的自定义 CA PEM；也可把 `relay-ca.pem` 放入配置目录。使用公网 CA 时不需要设置 |

上述端口环境变量主要用于开发启动脚本。直接运行 release 服务时，使用 `--listen 127.0.0.1:端口` 修改本机端口。

`MYSERVER_HTTPS=1` 或 `--https` 会为本机工作台启用 HTTPS。`MYSERVER_HTTP=1` 或 `--http` 会让本机和局域网入口使用 HTTP / WS。

本机工作台只监听 IPv4 回环地址。局域网入口由工作台设置单独启停，默认端口为 `3443`，页面保持 `/remote`。公网服务器独立部署，只托管正常本地工作台前端并转发请求；本机 `myserver` 不开放公网入站端口，而是在设置中启用公网远程后主动连接公网服务器。

## 远程访问

### 局域网

在本机工作台的设置中开启“局域网访问”。服务会显示可用的局域网地址和 `/remote` 链接，远程设备首次连接时需要输入工作台显示的五位 PIN。局域网访问默认使用 HTTPS / WSS，远程设备需要安装并信任服务提供的本地 CA 证书。Windows 防火墙可能还需要允许 TCP `3443` 入站。

关闭局域网访问会断开远程连接并撤销远程会话令牌。远程用户可以连接和创建允许范围内的终端，但不能从远程页面结束终端或修改本机访问设置。

### 公网

公网服务器只提供正常本地工作台的前端页面和请求/WebSocket 转发；所有 API、终端、Git、项目和权限处理仍在本地 Rust 服务执行。

先构建前端和二进制，然后在公网服务器运行 `myserver-relay`。公网服务器需要提供覆盖公网 IP 的有效 HTTPS 证书；下面是直接监听 `3397` 的示例：

```sh
./target/release/myserver-relay \
  --listen 0.0.0.0:3397 \
  --web-root frontend/dist \
  --public-origin https://159.75.109.124:3397 \
  --cert /path/to/ip-cert.pem \
  --key /path/to/ip-key.pem
```

如果由 Nginx 等外层 HTTPS 反向代理终止 TLS，可以省略 `--cert`/`--key`，但代理必须保留 Host 和 WebSocket Upgrade，并把 `--public-origin` 设为浏览器访问的规范地址。

在本机工作台设置中填写公网地址（例如 `159.75.109.124`）并开启“公网远程访问”。本机会主动连接 `wss://159.75.109.124:3397/__myserver/tunnel`，不需要在本地监听或暴露 `3397`。访问 `https://159.75.109.124:3397/` 后看到的是正常本地工作台，不是 `/remote`。

如果已有正在运行的本地 `myserver` 不能重启，也可以单独运行 connector，把已有进程接到公网 relay：

```sh
./target/release/myserver-connector \
  --relay-url wss://159.75.109.124:3397/__myserver/tunnel \
  --upstream 127.0.0.1:8088 \
  --local-origin http://127.0.0.1:8088
```

使用自签/本地 CA 时，可额外传入 `--ca /path/to/relay-ca.pem`。

公网访问不要求设备连接密钥、账号或访问密码；只要本机公网开关在线，任何知道公网地址的人都能操作完整本地工作台。这是当前确认并接受的风险。公网服务器不得记录 token、请求体、终端内容或 WebSocket 数据。

局域网入口保持独立，仍使用本地直连和 `/remote` 页面；关闭公网远程不会关闭局域网入口。

## 安全与数据

- 本机工作台仅绑定回环地址；公网访问由本机主动连接公网转发服务器，不需要本地公网入站端口
- 公网服务器只托管前端和转发，业务状态与本地终端保留在本机 Rust
- 公网访问没有密码和本机身份校验，按确认方案直接进入完整本地工作台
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
