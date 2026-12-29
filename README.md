# Lazy Coding

Lazy Coding 是一个运行在本机的浏览器终端。Rust 服务在项目目录中启动真实 shell 和 PTY，Vue、TypeScript 与 xterm.js 提供终端界面。命令和 Git 操作都在运行服务的电脑上执行。

## 功能

- 在浏览器中管理多个项目和终端会话
- 支持本机 shell、终端重连和多标签页会话同步
- 提供 Git 状态、提交历史和差异查看
- 可通过局域网连接手机、平板和其他电脑
- 支持固定 `3397` 端口的公网 HTTPS / WSS 入口，并可由 HTTPS 反向代理在标准 `443` 提供公网远程访问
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
- `target/release/myserver` 是服务程序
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
| `MYSERVER_PUBLIC_PORT` | `3397` | 仅用于测试或并行实例覆盖公网固定端口；不写入用户设置，也没有界面选项 |

上述端口环境变量主要用于开发启动脚本。直接运行 release 服务时，使用 `--listen 127.0.0.1:端口` 修改本机端口。

`MYSERVER_HTTPS=1` 或 `--https` 会为本机工作台启用 HTTPS。`MYSERVER_HTTP=1` 或 `--http` 会让本机和局域网入口使用 HTTP / WS；公网入口始终使用 HTTPS / WSS。

本机工作台只监听 IPv4 回环地址。局域网入口由工作台设置单独启停，默认端口为 `3443`；公网入口由工作台设置单独启停，固定监听 IPv4 `0.0.0.0:3397`，也可由同机 HTTPS 反向代理转发这个固定上游。

## 远程访问

### 局域网

在本机工作台的设置中开启“局域网访问”。服务会显示可用的局域网地址和 `/remote` 链接，远程设备首次连接时需要输入工作台显示的五位 PIN。局域网访问默认使用 HTTPS / WSS，远程设备需要安装并信任服务提供的本地 CA 证书。Windows 防火墙可能还需要允许 TCP `3443` 入站。

关闭局域网访问会断开远程连接并撤销远程会话令牌。远程用户可以连接和创建允许范围内的终端，但不能从远程页面结束终端或修改本机访问设置。

### 公网

在工作台设置中只填写公网域名或 IPv4 地址并开启“公网远程访问”。服务会固定监听 IPv4 `0.0.0.0:3397`，使用 HTTPS / WSS 提供 `/remote`、远程静态资源、允许的远程 API、终端 `/ws` 和 session-event `/ws/events`。设置中没有可配置的端口或代理字段。

配置域名时，界面生成 `https://<domain>/remote`，可由 Nginx 等 HTTPS 反向代理在标准 `443` 转发到固定 `3397` 上游；代理需要保留 `Host`、写入 `X-Real-IP` 并转发 WebSocket Upgrade。IPv4 地址仍生成 `https://<address>:3397/remote`，也可直接访问该固定端口。

公网服务器证书由 myserver 本地 CA 签发，SAN 包含配置的公网域名或 IPv4 地址。直连 `3397` 时，远程设备可先打开 `https://<address>:3397/remote`，按浏览器提示继续一次并下载 `/ca.crt`，安装信任 CA 后即可无警告连接；通过标准 `443` 反向代理访问时，浏览器验证的是反向代理的证书。公网配对限速在直连时使用 TCP 对端地址，只有 TCP 对端为本机回环地址（同机反向代理）时才使用单个 `X-Real-IP`，并且始终忽略 `X-Forwarded-For`。公网入口默认关闭；开启后 12 位一次性配对码显示在本机设置中，5 分钟后过期。关闭入口会立即停止监听、断开公网 WebSocket 并撤销公网令牌。

## 安全与数据

- 本机服务仅绑定回环地址，局域网和公网分别使用独立监听、停用与令牌作用域
- 远程配对成功后使用随机会话令牌，PIN 不会作为后续请求的凭据
- 远程访问受已打开项目和在线终端范围限制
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
- [公网远程访问规格](docs/public-remote-access-spec.md)
- [Windows 原生执行验证矩阵](docs/windows-native-execution-matrix-spec.md)
