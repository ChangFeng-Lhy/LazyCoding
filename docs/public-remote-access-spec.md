# 通过已有服务器地址访问远程终端

## 文档状态

- 日期为 2026-12-27。
- 状态为需求与技术规格草案，尚未开始实现。
- 本文依据当前仓库源码与既有的局域网远程终端规格整理。
- 目标地址沿用用户已有的服务器地址，示例为 https://<existing-server-address>/remote。

2026-12-28 更新说明。本文的 draft 标签和“尚未开始实现”反映 2026-12-27 新建文档时的状态。后续代码已加入独立 public endpoint、短期一次性 challenge、endpoint-scoped token、trusted proxy 校验和 disable/revoke 流程。可定位实现包括 `src/main.rs::configure_public_access`、`src/main.rs::public_api_route_allowed`、`src/public_access.rs`、`src/pairing.rs` 与对应 Rust tests。公网生产证书、实际反向代理和外部网络实连仍按本文部署范围单独验收。

## 规格范围

myserver 远程终端通过用户已有的服务器地址支持局域网以外访问。远程浏览器连接运行 myserver 的主机上已有的 PTY。浏览器承载终端视图和输入，Rust 服务管理 PTY、配对与访问控制。

## 现有系统约束

| 位置 | 当前行为 | 对公网访问规格的影响 |
| --- | --- | --- |
| src/main.rs | 本机入口绑定回环地址。LAN 服务开启后另在 0.0.0.0:3443 提供服务。本机入口禁止绑定非回环地址。 | 公网入口需要独立启停状态和路由边界，不能通过放宽本机绑定检查开放桌面管理 API。 |
| src/ws.rs | Host 目前只接受 localhost 或 IP。LAN 端点只接受回环或私网 IP。端口和 Origin scheme 也按当前端点校验。 | 公网域名和公网 IP 目前会被拒绝。公网模式需要精确配置允许的 authority 和 origin。 |
| src/tls.rs | 服务用本地 CA 签发带 localhost、回环地址和当前 LAN IP 的证书。 | 当前证书不能覆盖任意服务器域名。公网浏览器入口必须以对访问地址有效且受客户端信任的证书提供 HTTPS/WSS。 |
| frontend/src/components/RemoteTerminal.vue | API 和 WebSocket 地址由当前页面的 protocol 与 host 推导。远程终端和会话事件连接使用同一 origin。 | 可以使用一个 canonical origin 承载静态页面、HTTP API 和 WebSocket。代理需要同时转发 /remote、静态资源、/api、/ws 和 /ws/events。 |
| src/pairing.rs | 当前远程配对码为五位数字，进程启动时生成，按连接来源 IP 限制连续失败次数并设置全局失败上限。成功后生成 32 字节随机令牌。 | 五位、长生命周期的启动码面向 LAN 设计。公网入口应使用随机、短时有效且一次消费的配对挑战，并将可信客户端地址送入现有限速边界。 |
| src/main.rs、src/ws.rs | 远程角色受 Bearer token 和 WebSocket 首条认证消息保护。本机文件夹选择、打开项目同步、设置修改和结束终端仍按入口与角色限制。 | 新入口应明确为远程 endpoint，并沿用远程角色。所有路由仍需要服务端逐项授权。 |
| src/main.rs、src/state.rs | 关闭 LAN 入口会停止监听、结束相应 WebSocket 并吊销远程令牌。 | 公网入口也要有独立关闭路径、活动连接撤销和对应令牌撤销。 |

前端当前采用同源地址是有利现状。当前 Host 与 TLS 规则会拒绝尚未配置的公网 authority。单纯开放防火墙或转发现有 3443 端口不足以形成可用公网入口。

部署时须提供并验证实际服务器地址、证书状态、TLS 入口、代理配置和主机防火墙。完成部署验收前，公网可达性、生产浏览器证书信任和真实设备体验均为待验证状态。

## 功能与技术规格

### 目标

- 远程设备可通过用户已有的 HTTPS 服务器地址打开 /remote，附加服务器上正在运行的终端。
- 浏览器页面、静态资源、HTTP API、终端 WebSocket 和 session-event WebSocket 使用一个 exact HTTPS origin。
- 复用现有 SessionManager、PTY、远程页面和浏览器终端协议。
- 公网入口由用户显式开启。关闭后新访问、已配对令牌和现存远程 WebSocket 立即失效。
- remote endpoint 与 local、LAN 入口共享所需 session 状态，并保留各自身份与访问控制边界。

### 用户流程

1. 用户在本机工作台填写已有服务器地址并检查 HTTPS 证书、Host 与 Origin。
2. 用户从本机工作台显式开启 public access。设置页显示当前入口状态与公开地址。
3. 外部设备通过该地址打开 /remote。第一次使用时输入仍在有效期内的公网一次性配对挑战。
4. 配对成功后，远程标签页保存带 public endpoint scope 的高熵令牌，从服务端读取允许的项目和 session 并附加现有 PTY。
5. 用户关闭 public access 后，服务端断开公网终端与 session-event WebSocket，撤销相应令牌并拒绝新访问。

### 部署架构与推荐

用户已有地址是 public origin 的部署输入。该 origin 的 DNS/IP、HTTPS 证书和入口网络共同提供可达性。公网设备使用 WSS 连接终端与事件通路。

第一阶段推荐复用已存在且受用户控制的 HTTPS 入口。入口对外持有适配用户地址的浏览器信任证书，将 /remote、页面资源、/api、/ws 和 /ws/events 转发到 myserver 的 remote endpoint。Rust upstream 只从 loopback 或受控私网可达。代理执行额外身份策略时，应用的配对和角色授权仍然保留。

如果用户地址直接指向 Rust 服务，direct mode 只有在服务能够加载与 exact public authority 匹配的浏览器可信证书、支持所需网络栈，且主机防火墙只开放所需端口时才满足规格。现有 local CA 和 LAN 服务器证书不能作为公网证书使用。

无论 TLS 终止点为何，公网 HTTP 必须升级至 HTTPS，浏览器建立 WSS。路径根必须与当前构建产物和 location.host 的同源解析相符。路径前缀部署列为待验证能力，不作为默认约定。

### 入口配置与生命周期

- Public remote access 有独立于 LAN 的设置状态，默认关闭，服务重启后默认关闭。用户从本机工作台显式开启或关闭。
- 配置保存用户的唯一 external origin 和拓扑相关必需参数。允许的 scheme 固定为 HTTPS。authority 校验采用规范化 hostname/IP 和显式 port，并与明确的允许集合匹配。
- TLS edge 需要在 remote endpoint 启动前具备有效证书与完整链。证书不匹配或过期时报告启动失败，不进入在线状态。
- Host、HTTP/2 authority 和 Origin 必须落在已配置的同一 origin。拒绝未知域名、错误 port、跨 scheme Origin、null Origin、空 Origin、用户信息、路径、query 与 fragment 变体。
- reverse proxy 模式只信任管理员配置的 proxy peer 地址段。只有连接实际来自这些地址时才读取转发客户端地址，并且只从指定的规范化 header 和受信任 hop 解析。直接连接忽略客户端自带的 forwarded header。多层代理的可信 hop 数必须明确。
- 关闭动作先阻止新 HTTP/WebSocket 访问，再发送 close reason、关闭已建立 socket、撤销该 endpoint 的远程凭据并更新持久化开关状态。
- 入口启停失败时返回准确的状态错误。服务重启后公网站点不能静默重新开放。

### 配对认证与令牌

#### LAN 保持现有流程

本规格不改变 LAN 现有五位数字 PIN 和 TLS 设计。

#### 公网配对

- Public endpoint 不使用进程运行期间长期有效的五位数字 PIN。
- 每个公网配对挑战由密码学随机数生成、有效期短、成功后一次消费，并在本机工作台受保护界面或启动状态中提供。
- 公网配对使用 12 位随机十进制挑战，5 分钟有效期，成功后一次消费。现有实现以固定起点的 60 秒窗口累计失败次数，单 IP 累计 5 次或全局累计 50 次失败后冷却 60 秒，任何成功配对都会重置全局失败状态。公网入口对每个可信来源 IP 每 60 秒最多允许 5 次失败，全局每 60 秒最多允许 50 次失败，各自达到上限后冷却 60 秒。一次成功配对只清除此来源的失败状态，不重置全局失败状态。
- 代理模式按可信代理验证后的 client IP 执行来源限速。代理地址本身不能成为所有远程用户共同的身份桶。
- 配对请求使用 POST body。挑战不得写入 URL、浏览历史、Cookie、localStorage、sessionStorage、Referrer 或日志。
- 配对成功后签发 32 字节或更长密码学随机 bearer token。token 按入口范围授权，只存于当前浏览器标签页的 sessionStorage，不在 query string 中使用。
- WebSocket 在有限时间内必须收到首条认证消息。无效、过期、被撤销或错误入口作用域的 token 都关闭连接。
- 服务端不向 remote role 返回 PIN 或挑战。任何响应和错误都不区分“challenge 接近正确”或“token 曾经有效”等细节。
- 日志可以记录请求类别、来源的受信任 IP、拒绝类别和 request ID，不记录 challenge、token、PTY 数据或 session 敏感详情。

额外 Identity Provider、VPN、企业 SSO 或网络准入策略由用户按预期使用者范围决定。已部署的可信 identity-aware access policy 可用于 edge，同时仍须执行应用级配对和 token 授权。

### API 与操作权限

Public endpoint 按现有 remote role 提供终端体验，其路由清单须由逐路由测试证明。

- 允许读取现有 remote 会话清单和项目状态。
- 允许使用 /ws 附加会话或在已同步的打开项目中创建终端，并接收既有 PTY backlog 与实时输出。
- 允许现有远程终端页面必需的 Git 状态、timeline、commit 和文件差异只读查询。路径限制使用服务端 canonical path 和现有 remote-project allowlist。
- 继续拒绝目录扫描、HOME 任意路径访问、远程文件选择、修改服务设置、远程结束 PTY 和其他桌面管理操作。
- POST /api/local/session 在 local endpoint 以外返回拒绝且不创建 Local role token。
- /api/local/projects、本机 session 名称和结束 API、/api/pick-folder、remote settings 修改以及所有未列入 remote allowlist 的 API 均由 server-side guard 拒绝。
- /ws/events 与 /ws 使用同强度的 Host、Origin、endpoint-scope token 和关闭撤销规则。
- static remote app 不携带嵌入式 access secret。状态响应禁止被共享缓存。反代不得缓存授权状态、配对成功响应或 session 数据。

同一 PTY 的多端输入与尺寸协商沿用现有 remote-session 行为。公网接入只复用既有协定，不建立另一条命令执行或 shell 创建 API。

### 代理 WebSocket、网络与运行状态

- 反向代理保留 HTTP/1.1 WebSocket Upgrade 语义，或使用等效受支持的代理能力完成 Upgrade。
- Edge idle timeout 大于客户端 10 秒 heartbeat interval 和预定网络抖动窗口。入口还须配置可以恢复断线的连接限制。
- 验证代理会转发 101 handshake、双向文本与二进制 frame、Close frame、正常 PTY backlog 和 session-event resync。
- 监控证书有效期、public endpoint 健康状态、认证拒绝、限速触发、代理 upstream 错误、WSS 断开与重连率。
- 对 DNS 和主机端口规则逐项检查。只将部署地址实际支持的公网 IPv4 和 IPv6 路径标记为已验收。
- 关闭入口时停止 endpoint 服务任务或拒绝该 endpoint 的所有后续请求。不可遗留绕过入口开关的 direct upstream 路径。

### 可执行验证计划

| 验证 | 输入或操作 | 正确结果 |
| --- | --- | --- |
| public HTTPS identity | 使用用户填写的 authority 访问 /remote | 浏览器信任证书与 hostname/IP SAN 完全匹配，页面无证书绕过步骤 |
| same-origin routing | 页面请求静态资源、remote API 和两条 WebSocket | 请求落在一个 canonical HTTPS origin，WSS 返回成功 Upgrade 且没有 mixed-content 请求 |
| Host boundary | 构造未知 Host、未知端口、伪造 HTTP/2 authority | request guard 拒绝且不返回敏感内容 |
| Origin boundary | 对比 exact HTTPS Origin、错误 host/port/scheme、无 Origin、null 和跨站 Origin | 仅预期浏览器 origin 被接受，所有 WebSocket 与携带 Origin 的敏感 HTTP 请求表现一致 |
| reverse proxy identity | 通过 trusted proxy 请求，再由外部连接附加伪造 forwarded IP header | trusted proxy 请求按解析所得 client IP 计限速，伪造 header 不能改变 client identity |
| pairing challenge | 首次有效使用、错码、过期、重复使用和跨 endpoint 重放 | 仅有效期内正确挑战的首次请求换取远程 token，其余请求均拒绝 |
| route permissions | 无令牌、remote token、伪造 Local token 和错误 endpoint scope 请求 route matrix | 只开放指定 remote 功能，local 和桌面管理 API 一律拒绝 |
| token storage and logs | 在浏览器存储、URL、Referrer 和服务日志中检查配对与重连 | token 只出现在当前 tab sessionStorage 与必要的受保护请求/WS auth 消息中，不产生日志泄露 |
| live terminal | 从非 LAN 浏览器连接现存 session，输入普通文本和终端控制键并观察 shell | 输入与输出端到端正确，执行位置为原服务器 PTY |
| reconnect | 移动网络切换、短断网、浏览器恢复前台后重新附加 | 状态反馈准确，已结束或已撤销 token 不会静默恢复 |
| public disable | 在本机关闭 public access，同时维持一条远程 socket | 现存 public socket 被关闭，endpoint token 被撤销，后续访问拒绝，LAN 和本机路径遵守各自状态 |
| independent review | 由不了解实现过程的审阅者执行上述测试并复核权限矩阵 | 报告只将实际观察到的结果标为通过 |

### 待确认的产品决策

| 决策 | 推荐起点 | 用户决定的部分 |
| --- | --- | --- |
| 用户已有地址的准确值 | 单一 exact https authority | 确切域名/IP、port 和是否需要 path prefix |
| 现有入口形态 | 复用用户已管理的 HTTPS edge，upstream 只走 loopback/受控私网 | 没有现存 edge 时，是否选择 direct TLS listener、VPN 或增加入口设施 |
| 配对挑战的跨网传递方式 | 本机工作台生成短时一次性挑战，由用户通过自己的受信渠道传递 | 是否接受手动传递，是否需要扫码或 identity provider |
| 挑战长度与过期时间 | 采用 12 位随机挑战、5 分钟过期和成功配对不重置的全局失败节流 | 用户更看重移动端录入易用还是更高抗猜测余量 |
| 额外用户身份层 | 已有 identity-aware gateway 时复用既有策略 | 是否要求特定用户、团队或设备身份作为连接前置条件 |
| 对公网开放的默认策略 | public access 默认关闭，本机显式开启，重启后关闭 | 是否需要额外确认、通知或运维审批流程 |

### 实现约束

实现复用现有 SessionManager、PTY 和远程终端协议，按本文增加公网 endpoint、authority/TLS 配置、公网配对、可信 proxy 地址、逐路由授权与入口撤销。用户尚未指定的服务器地址、身份范围和配对挑战传递方式列为部署决策。测试逐项覆盖本文列出的访问边界与验收条件。公网连通性、生产证书和移动端结果须在实际部署后验证。
