> 状态说明：本规格描述旧的“本地 myserver 直接监听公网 3397”模型，已被 [公网页面与本地工作台转发规格](remote-relay-access-spec.md) 取代。当前公网模式由 `myserver-relay` 提供前端和转发，本机 `myserver` 主动连接，不再直接绑定公网端口。

# 公网远程访问规格

## 状态与范围

- 日期：2026-12-29。
- 状态：已实现，按本文的公网直连入口和标准 HTTPS 反向代理入口验收。
- 目标：由 myserver 提供公网网页、API、事件和终端转发，复用现有 SessionManager、PTY 与远程终端协议。
- 公网入口只设置地址和启停状态；监听端口固定为 IPv4 `0.0.0.0:3397`，域名可由同机 HTTPS 反向代理转发到该固定上游。

## 架构决策

采用固定公网 endpoint，并允许同机 HTTPS 反向代理转发。公网监听器绑定 `0.0.0.0:3397`，终止 TLS 后直接挂载现有 Axum 路由，路由状态使用 `EndpointKind::Public`。域名场景下，反向代理在标准 `443` 终止浏览器 TLS，再把请求转发到同一个固定 `3397` HTTPS 上游。本机、局域网和公网三个入口共享同一份 session、PTY、配对和授权运行时。

不增加单独的 loopback upstream 端口、代理生命周期或代理配置字段。反向代理直接复用到固定公网 endpoint，从而复用同一套 router、鉴权与停用监听器时的 WebSocket 关闭机制。

## 配置与兼容

持久化设置只包含公网地址和启用状态：

```json
{
  "publicAccess": {
    "address": "remote.example",
    "enabled": true
  }
}
```

- `address` 接受公网域名、IPv4 地址，以及迁移场景中的完整 HTTPS origin，例如 `https://remote.example:3397`。保存时规范化为域名或 IPv4 主机会话。
- 端口不属于用户配置。输入中若带端口，只接受当前固定端口；错误端口、IPv6、路径、查询参数和非 HTTPS scheme 均拒绝。
- 旧 `settings.json` 中的 `origin`、`trustedProxyPeers` 和 `trustedProxyHops` 可以加载：`origin` 映射到地址，已删除的 proxy 字段被忽略，地址不会丢失。
- 测试或并行实例可用内部环境变量 `MYSERVER_PUBLIC_PORT` 覆盖固定端口，默认值始终为 `3397`。HTTP 与界面不会暴露可编辑端口。

## TLS 与可访问性

- 公网监听器始终使用 HTTPS / WSS，不受本机或局域网 `--http` 设置影响。
- 服务器叶证书继续由 myserver 本地 CA 签发，SAN 包含当前配置的公网域名或 IPv4 地址，并保留当前局域网 IPv4 SAN。
- 直连 `3397` 时，本地 CA 可从 `/ca.crt` 下载。远程页面向浏览器提示证书信任流程，并允许在同一公网入口下载 CA；信任后浏览器可按配置地址和 SAN 验证证书。
- 域名通过标准 `443` 反向代理访问时，浏览器验证反向代理证书；代理再验证 myserver 本地 CA 签发的上游证书。远程页面在标准 HTTPS 端口不显示下载本机 CA 的提示。
- 公网入口固定绑定 IPv4 wildcard 地址。开启失败时返回明确端口冲突错误，包含固定端口和 `0.0.0.0:<port>` 地址。

## 路由边界

公网入口提供：

- `GET /remote` 与远程页面静态资源：`/assets/*`、`/fonts/*`、`/favicon.svg`
- `GET /ca.crt`
- `GET /api/pair/info`、`POST /api/pair`、`GET /api/remote/sessions`
- 远程 Git 只读接口：`/api/git`、`/api/git/diff`、`/api/commit/file`、`/api/timeline`、`/api/head`、`/api/commit`
- `GET /ws`（升级为 WebSocket）和 `GET /ws/events`（升级为 WebSocket）

以下边界保持关闭：

- `/`、`/index.html`、本机工作台静态入口和其他未列出的静态路径返回 `404`。
- 未列入公网 allowlist 的 API 返回 `403`。
- `/api/local/*`、`/api/public/*`、文件夹选择、远程设置修改等本机管理 API 只能由本机入口和本机角色调用。
- 公网 token 仅对 `EndpointKind::Public` 有效，局域网 token、本机 token 和错误 endpoint scope 的 token 均不能访问公网资源。

## 安全边界

### Host 与 Origin

公网请求的 HTTP authority / `Host` 必须匹配配置的公网主机。域名入口接受标准 HTTPS 443 形式（省略端口或显式 `:443`），也接受固定端口形式 `:3397`。IPv4 远程链接固定使用 `:3397`。

所有 WebSocket 和修改类 API 要求 HTTPS Origin。`Host` 与 `Origin` 必须使用相同主机和相同端口，不能把 `:443` 与 `:3397` 混用。错误 scheme、错误主机、错误端口、`null`、空值和其他来源均拒绝。HTTP/2 authority 同样检查，不能只依赖 `Host` header。

### 客户端 IP

公网配对限速在直连时使用 TLS/TCP 连接的 `ConnectInfo<SocketAddr>`。只有该 TCP 对端是本机回环地址时（即同机反向代理），才采用单个 `X-Real-IP` header 作为客户端 IP；缺失、重复或无效时回退到回环地址。`X-Forwarded-For`、`X-Forwarded-Proto` 或其他转发 header 不参与身份判断。非回环直连客户端伪造 `X-Real-IP` 不会影响限速结果。

### 配对与令牌

- 公网配对使用 12 位数字、5 分钟有效、成功即消费的一次性 challenge。
- challenge 只在本机工作台显示，可手动重新生成。
- 失败受按客户端 IP 和全局窗口限制；成功签发 32 字节随机 token，并绑定 `EndpointKind::Public` 与 `ClientRole::Remote` 角色。
- token 只通过受保护请求的 `Authorization` header 或 WebSocket 首条认证消息传递，不进入 URL。

### PTY 复用与授权

公网终端和 session-event WebSocket 使用与局域网相同的 `SessionManager`、PTY、项目范围和会话生命周期逻辑。远程角色只能在当前本机已打开项目或已有在线终端目录中创建终端，并可在同一运行时中附着既有终端、接收输出和同步 session 事件。

## 生命周期与错误处理

- 启用：校验地址，生成包含公网 SAN 的叶证书，绑定 `0.0.0.0:<fixed-port>`，启动 HTTPS/WSS 服务并创建新 challenge。
- 端口冲突：保持公网关闭，撤销公网 token 和 challenge，返回包含端口与绑定地址的冲突错误，并持久化非启用状态。
- 修改地址：关闭旧监听器、断开旧 WebSocket、撤销旧公网 token 和 challenge，生成新 SAN 证书并重新监听，然后创建新 challenge。
- 关闭：停止监听器，通知现存公网终端与 session-event WebSocket 断开，只撤销公网 token 和 challenge；局域网与本机状态不受影响。
- 异常退出：监听任务意外结束或返回错误时，自动将公网状态置为关闭、通知连接并撤销公网凭据。
- 重启：保存的 `enabled=true` 会在启动时恢复监听；恢复失败则记录错误并持久化为关闭，避免配置与实际状态不一致。旧设置缺少 `enabled` 时默认为关闭。

## 验证矩阵

| 验证 | 预期结果 |
| --- | --- |
| 固定监听 | 开启公网后只绑定 IPv4 `0.0.0.0:3397`；测试覆盖端口时可改用内部环境变量 |
| 反向代理入口 | 标准 HTTPS 443 的 `Host`/`Origin` 可经反向代理到达固定 `3397` 上游，WebSocket 可升级 |
| 最小配置 | 持久化、HTTP API 与界面只配置 `address` 和 `enabled`；无代理 CIDR/hop/upstream 字段 |
| 旧设置加载 | 含 `origin`/`trustedProxyPeers`/`trustedProxyHops` 的旧 JSON 能加载且保留地址 |
| TLS 身份 | 使用配置域名或 IPv4 作为 SNI 时，本地 CA 链和 SAN 验证通过 |
| 网页与资源 | HTTPS `/remote`、`/assets/*`、`/fonts/*`、`/favicon.svg` 可用，`/ca.crt` 可下载 |
| WebSocket 转发 | HTTPS 升级后的 `/ws` 与 `/ws/events` 连接同一 PTY/session 运行时 |
| Host/Origin | 443/3397 端口混用、错误主机、错误端口、错误 scheme、未知 Origin、缺失修改请求 Origin 均被拒绝 |
| 客户端 IP | 非回环直连忽略代理 header；回环反向代理按单个 `X-Real-IP` 限速 |
| 路由边界 | 公网只开放列出的远程路由，local/public 设置与本机管理 API 保持拒绝 |
| 停用与冲突 | 关闭立即释放端口、断开 socket 并撤销公网凭据；端口占用返回明确错误 |
