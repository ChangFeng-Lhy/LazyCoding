mod git;
mod pairing;
mod platform;
mod public_access;
mod relay_client;
mod session;
mod state;
mod tls;
mod tunnel;
mod ws;

use std::{
    collections::HashSet,
    fs,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result};
#[cfg(target_os = "linux")]
use ashpd::{
    Error as AshpdError,
    desktop::{ResponseError, file_chooser::SelectedFiles},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, Query, RawQuery, Request, State},
    http::{
        HeaderMap, HeaderName, StatusCode,
        header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE},
    },
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use axum_server::{Handle, tls_rustls::RustlsConfig};
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::process::Command;
use tower_http::services::{ServeDir, ServeFile};
#[cfg(target_os = "linux")]
use url::Url;

use crate::{
    pairing::{ClientRole, PairError, PairingManager, generate_pin},
    public_access::{PublicAccessConfig, ValidatedPublicAccess},
    session::{SessionLabelSource, SessionManager, ShellSpec},
    state::{AppState, EndpointKind, OpenProject, Runtime, RuntimeConfig, Transport},
    tls::TlsMaterial,
    ws::{session_events_handler, websocket_handler},
};
use url::form_urlencoded;

#[derive(Parser)]
#[command(about = "本机与局域网浏览器终端")]
struct Args {
    #[arg(long)]
    listen: Option<SocketAddr>,
    #[arg(
        long,
        help = "强制本机与局域网都使用明文 HTTP / WS（不推荐，仅限可信网络）"
    )]
    http: bool,
    #[arg(long, help = "本机工作台也启用 HTTPS / WSS（默认本机使用 HTTP）")]
    https: bool,
    #[arg(long, default_value = "frontend/dist")]
    web_root: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SavedSettings {
    #[serde(rename = "lanEnabled", default)]
    lan_enabled: bool,
    #[serde(rename = "publicAccess", default)]
    public_access: PublicAccessConfig,
    #[serde(rename = "shellId", default)]
    shell_id: Option<String>,
    #[serde(rename = "projectRoots", default)]
    project_roots: Vec<PathBuf>,
}

#[derive(Deserialize)]
struct PairRequest {
    #[serde(default)]
    pin: String,
    #[serde(default)]
    code: String,
}

#[derive(Deserialize)]
struct LanSettingRequest {
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublicAccessRequest {
    enabled: bool,
    #[serde(default, alias = "origin")]
    address: String,
}

#[derive(Deserialize)]
struct OpenProjectsRequest {
    #[serde(default)]
    projects: Vec<OpenProjectRequest>,
    #[serde(rename = "activePath", default)]
    active_path: Option<String>,
}

#[derive(Deserialize)]
struct OpenProjectRequest {
    path: String,
}

#[derive(Deserialize)]
struct SessionNameRequest {
    #[serde(rename = "sessionId")]
    session_id: u64,
    label: String,
    #[serde(rename = "labelSource", default)]
    label_source: Option<String>,
}

#[derive(Deserialize)]
struct SessionEndRequest {
    #[serde(rename = "sessionId")]
    session_id: u64,
}

#[derive(Deserialize)]
struct ProjectRootRequest {
    path: PathBuf,
}

#[derive(Deserialize)]
struct ProjectPathRequest {
    path: String,
}

#[derive(Deserialize)]
struct ShellSelectionRequest {
    id: String,
}

const MAX_SESSION_LABEL_CHARS: usize = 120;

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let listen = args
        .listen
        .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 3000)));
    if !matches!(listen.ip(), IpAddr::V4(ip) if ip.is_loopback()) {
        anyhow::bail!("本机工作台只允许监听 IPv4 回环地址；IPv6 不受支持");
    }

    let home = resolve_home()?;
    let config_dir = tls::config_dir()?;
    let saved_settings = load_settings(&config_dir);
    let shell = default_shell(saved_settings.shell_id.as_deref())?;
    let sessions = Arc::new(SessionManager::new(ShellSpec {
        program: shell.program.to_string_lossy().into_owned(),
        home: home.clone(),
    }));

    let lan_ips = lan_usable_addresses();
    let force_http = args.http || env_flag("MYSERVER_HTTP");
    let local_https = !force_http && (args.https || env_flag("MYSERVER_HTTPS"));
    // 本机回环默认 HTTP：自签证书每次都会让浏览器停在“继续前往”警告页。
    // 局域网入口仍默认 HTTPS / WSS，只有 --http 或 MYSERVER_HTTP=1 才会退回明文。
    let mut local_transport = if local_https {
        Transport::Https
    } else {
        Transport::Http
    };
    let lan_transport = if force_http {
        Transport::Http
    } else {
        Transport::Https
    };
    let saved_public_host = saved_settings
        .public_access
        .enabled
        .then(|| {
            saved_settings
                .public_access
                .validate(state::configured_public_port())
                .ok()
                .map(|config| config.address().to_string())
        })
        .flatten();
    // 公网入口始终使用 TLS；即使本机和局域网被强制为 HTTP，也需要保留证书材料。
    let tls_material = match TlsMaterial::load_or_create(
        &config_dir,
        &lan_ips.iter().map(|(_, ip)| *ip).collect::<Vec<_>>(),
        saved_public_host.as_deref(),
    ) {
        Ok(material) => Some(Arc::new(material)),
        Err(error) => {
            eprintln!("TLS 证书暂不可用：{error:#}");
            local_transport = Transport::Http;
            None
        }
    };
    let pin = generate_pin()?;
    let pairing = PairingManager::new(pin.clone());

    let local_listener = std::net::TcpListener::bind(listen)
        .with_context(|| format!("无法监听本机地址 {listen}"))?;
    local_listener.set_nonblocking(true)?;
    let local_address = local_listener.local_addr()?;
    let dev_port = std::env::var("MYSERVER_APP_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(8888);
    let runtime = Arc::new(Runtime::new(RuntimeConfig {
        relay_token: std::env::var(tunnel::RELAY_TOKEN_ENV).ok(),
        pairing,
        sessions,
        home,
        config_dir: config_dir.clone(),
        tls: tls_material.as_ref().map(Arc::clone),
        local_transport,
        lan_transport,
        local_port: local_address.port(),
        dev_port,
        web_root: args.web_root.clone(),
    }));
    runtime.replace_project_roots(
        saved_settings
            .project_roots
            .iter()
            .filter_map(|root| dunce::canonicalize(root).ok())
            .filter(|root| root.is_dir() && !platform::windows_path::is_git_metadata_path(root))
            .collect(),
    );
    runtime
        .public
        .load_config(saved_settings.public_access.clone());

    if !args.web_root.is_dir() {
        eprintln!(
            "提示：未找到前端构建目录 {}，请先在 frontend 中运行 npm run build",
            args.web_root.display()
        );
    }

    let mut recovered_lan_enabled = saved_settings.lan_enabled;
    if recovered_lan_enabled && let Err(error) = start_lan_server(&runtime).await {
        eprintln!("无法恢复局域网监听：{error:#}");
        recovered_lan_enabled = false;
        let _ = save_settings(
            &config_dir,
            &SavedSettings {
                lan_enabled: false,
                public_access: saved_settings.public_access.clone(),
                shell_id: saved_settings.shell_id.clone(),
                project_roots: saved_settings.project_roots.clone(),
            },
        );
    }
    if saved_settings.public_access.enabled {
        let mut restored = saved_settings.public_access.clone();
        restored.enabled = true;
        if let Err(error) = configure_public_access(&runtime, restored.clone(), true).await {
            eprintln!("无法恢复公网监听：{error:#}");
            restored.enabled = false;
            let _ = save_settings(
                &config_dir,
                &SavedSettings {
                    lan_enabled: recovered_lan_enabled,
                    public_access: restored,
                    shell_id: saved_settings.shell_id.clone(),
                    project_roots: saved_settings.project_roots.clone(),
                },
            );
        }
    }
    let lan_address_monitor = tokio::spawn(monitor_lan_addresses(Arc::clone(&runtime)));

    println!("本机工作台：{}://{local_address}", local_transport.scheme());
    println!("配对 PIN：{pin}");
    println!(
        "本机传输：{}",
        if local_transport.is_https() {
            "HTTPS / WSS"
        } else {
            "HTTP / WS 明文（仅绑定回环地址）"
        }
    );
    println!(
        "局域网传输：{}",
        if lan_transport.is_https() {
            "HTTPS / WSS"
        } else {
            "HTTP / WS 明文（不推荐）"
        }
    );
    if let Some(material) = &tls_material {
        println!(
            "本地 CA 证书：{}（指纹 {})",
            material.ca_cert_path.display(),
            material.ca_fingerprint
        );
    }
    if let Some(public) = runtime
        .public
        .is_enabled()
        .then(|| runtime.public.validated_config())
        .flatten()
    {
        println!("公网远程访问：{}/", public.origin());
    }
    print_remote_access(&runtime, &lan_usable_addresses());

    let local_state = AppState {
        runtime: Arc::clone(&runtime),
        endpoint: EndpointKind::Local,
    };
    let app = build_router(local_state);
    let local_handle = Handle::new();
    let serve_task = if local_transport.is_https() {
        let material = tls_material
            .as_ref()
            .context("本机 HTTPS 已启用但未加载证书")?;
        let local_tls = RustlsConfig::from_pem_file(&material.cert_path, &material.key_path)
            .await
            .context("无法加载本机 HTTPS 证书")?;
        let server =
            axum_server::from_tcp_rustls(local_listener, local_tls)?.handle(local_handle.clone());
        tokio::spawn(async move {
            server
                .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                .await
        })
    } else {
        let server = axum_server::from_tcp(local_listener)?.handle(local_handle.clone());
        tokio::spawn(async move {
            server
                .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                .await
        })
    };

    let server_result = tokio::select! {
        result = serve_task => Some(result),
        _ = tokio::signal::ctrl_c() => None,
        _ = wait_for_shutdown(runtime.subscribe_shutdown()) => None,
    };
    stop_lan_server(&runtime).await;
    stop_public_server_for_shutdown(&runtime).await;
    lan_address_monitor.abort();
    shutdown_sessions(&runtime);
    local_handle.shutdown();
    if let Some(result) = server_result {
        result??;
    }

    Ok(())
}

async fn wait_for_shutdown(mut receiver: tokio::sync::watch::Receiver<bool>) {
    loop {
        if *receiver.borrow() || receiver.changed().await.is_err() {
            return;
        }
    }
}

fn shutdown_sessions(runtime: &Arc<Runtime>) {
    let sessions = Arc::clone(&runtime.sessions);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let report = sessions.end_all();
        let _ = sender.send(report);
    });
    let result = receiver.recv_timeout(Duration::from_secs(5));
    match result {
        Ok(report) if report.degraded == 0 && report.residual_count == 0 => {
            eprintln!("session shutdown complete: ended={}", report.ended);
        }
        Ok(report) => eprintln!(
            "session shutdown treeCleanup=degraded ended={} degraded={} residual={}",
            report.ended, report.degraded, report.residual_count
        ),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            eprintln!("session shutdown treeCleanup=degraded error=cleanup worker exited")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            eprintln!("session shutdown treeCleanup=degraded deadline=5s residual=unknown")
        }
    }
}

fn build_router(state: AppState) -> Router {
    let web_root = state.web_root.clone();
    Router::new()
        .route("/ws", get(websocket_handler))
        .route("/ca.crt", get(ca_certificate))
        .route("/api/local/ca/trust", post(trust_local_ca))
        .route_service("/remote", ServeFile::new(web_root.join("index.html")))
        .route("/api/pair", post(pair))
        .route("/api/pair/info", get(pair_info))
        .route(
            "/api/public/access",
            get(public_access_settings).put(update_public_access_settings),
        )
        .route(
            "/api/public/access/challenge",
            post(rotate_public_challenge),
        )
        .route("/api/local/session", post(create_local_session))
        .route("/api/local/shutdown", post(request_local_shutdown))
        .route("/api/local/projects", post(update_local_projects))
        .route("/api/local/project-roots", post(add_local_project_root))
        .route(
            "/api/local/project-path/resolve",
            post(resolve_local_project_path),
        )
        .route(
            "/api/local/shells",
            get(local_shells).put(update_local_shell),
        )
        .route("/api/local/sessions/name", post(update_local_session_name))
        .route("/api/local/sessions/end", post(end_local_session))
        .route("/api/remote/info", get(remote_info))
        .route(
            "/api/remote/settings",
            get(remote_settings).put(update_remote_settings),
        )
        .route("/api/remote/sessions", get(remote_sessions))
        .route("/api/pick-folder", post(pick_folder))
        .route("/api/git", get(git::git_status))
        .route("/api/git/diff", get(git::git_diff))
        .route(git::ACTION_ROUTE, post(git::git_action))
        .route(git::BATCH_ACTION_ROUTE, post(git::git_batch_action))
        .route("/api/commit/file", get(git::git_commit_file))
        .route("/api/timeline", get(git_timeline))
        .route("/api/head", get(git::git_head))
        .route("/api/commit", get(git_commit))
        .route("/ws/events", get(session_events_handler))
        .fallback_service(ServeDir::new(web_root).append_index_html_on_directories(true))
        .layer(middleware::from_fn_with_state(state.clone(), request_guard))
        .with_state(state)
}

fn lan_addresses() -> Vec<(String, IpAddr)> {
    let mut addresses: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| {
            let ip = interface.ip();
            is_supported_lan_address(ip).then_some((interface.name, ip))
        })
        .collect();
    addresses.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
    addresses.dedup();
    addresses
}

fn is_supported_lan_address(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(_)) && !ip.is_loopback() && ws::is_private_lan_address(ip)
}

fn is_virtual_lan_interface(interface: &str) -> bool {
    let name = interface.trim().to_ascii_lowercase();
    if name.is_empty() || name == "lo" || name.starts_with("lo0") || name.contains("loopback") {
        return true;
    }
    const VIRTUAL_PREFIXES: &[&str] = &[
        "docker",
        "br-",
        "br_",
        "virbr",
        "veth",
        "vmnet",
        "vboxnet",
        "vbox",
        "vethernet",
        "hyper-v",
        "wsl",
        "tailscale",
        "zerotier",
        "zt",
        "wireguard",
        "vpn",
        "ppp",
        "wg",
        "utun",
        "tun",
        "tap",
        "podman",
        "cni",
        "flannel",
        "kube",
        "lxc",
        "incus",
        "bridge",
        "awdl",
        "llw",
        "anpi",
        "bluetooth",
        "bnep",
        "dummy",
        "ifb",
        "vxlan",
        "geneve",
        "macvtap",
        "ip6tnl",
        "sit",
        "gre",
        "erspan",
        "bond",
        "team",
        "vlan",
    ];
    if VIRTUAL_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
    {
        return true;
    }
    let without_digits = name.trim_end_matches(|ch: char| ch.is_ascii_digit());
    if without_digits == "br" || without_digits == "virbr" {
        return true;
    }
    const VIRTUAL_KEYWORDS: &[&str] = &[
        "docker",
        "virtualbox",
        "vmware",
        "hyper-v",
        "vethernet",
        "loopback",
        "tailscale",
        "zerotier",
        "wireguard",
        "vpn",
        "ppp",
        "bridge",
        "virtual",
    ];
    VIRTUAL_KEYWORDS
        .iter()
        .any(|keyword| name.contains(keyword))
}

fn lan_interface_priority(interface: &str) -> u8 {
    let name = interface.trim().to_ascii_lowercase();
    if name.starts_with("wl")
        || name.contains("wlan")
        || name.contains("wifi")
        || name.contains("wi-fi")
        || name.contains("无线")
    {
        0
    } else if name.starts_with("en")
        || name.starts_with("eth")
        || name.contains("ethernet")
        || name.contains("以太")
        || name.contains("有线")
    {
        1
    } else {
        2
    }
}

/// 设置页只展示局域网里真实可访问的物理网卡地址，过滤 Docker、网桥和虚拟机网卡。
fn select_lan_addresses(addresses: Vec<(String, IpAddr)>) -> Vec<(String, IpAddr)> {
    let mut usable: Vec<_> = addresses
        .iter()
        .filter(|(interface, ip)| {
            is_supported_lan_address(*ip)
                && !is_virtual_lan_interface(interface)
                && !matches!(ip, IpAddr::V4(address) if address.is_link_local())
        })
        .cloned()
        .collect();
    usable.sort_by(|left, right| {
        lan_interface_priority(&left.0)
            .cmp(&lan_interface_priority(&right.0))
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.0.cmp(&right.0))
    });
    usable
}

fn lan_usable_addresses() -> Vec<(String, IpAddr)> {
    select_lan_addresses(lan_addresses())
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn print_remote_access(runtime: &Runtime, lan_ips: &[(String, IpAddr)]) {
    if !runtime.lan.is_enabled() {
        println!("局域网访问：已关闭（可在本机工作台的设置中开启）");
        return;
    }
    if lan_ips.is_empty() {
        println!(
            "局域网访问已开启，但未能枚举局域网地址；请从设置页确认本机 IP 和端口 {}",
            runtime.lan_port
        );
        return;
    }
    for (interface, ip) in lan_ips {
        println!(
            "远程终端（{interface}）：{}://{}/remote",
            runtime.lan_transport.scheme(),
            SocketAddr::new(*ip, runtime.lan_port)
        );
    }
}

// 本机回环监听上的工作台通过同源 POST 自动取得本机令牌，不需要输入 PIN。
async fn create_local_session(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只有本机工作台可以创建本机会话",
        ));
    }
    let token = state
        .pairing
        .issue_token_for(ClientRole::Local, EndpointKind::Local)
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "无法创建本机会话"))?;
    Ok(Json(json!({ "token": token })))
}

async fn request_local_shutdown(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local || !authorized(&headers, &state) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能由本机工作台请求服务关闭",
        ));
    }
    state.runtime.request_shutdown();
    Ok(Json(json!({ "shutdown": true })))
}

/// 本机工作台把当前打开的项目文件夹同步给服务，远程页按项目列出终端。
async fn update_local_projects(
    State(state): State<AppState>,
    Json(request): Json<OpenProjectsRequest>,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只有本机工作台可以同步打开的项目文件夹",
        ));
    }

    let active_path = request
        .active_path
        .as_deref()
        .and_then(|path| dunce::canonicalize(path).ok());
    let mut seen = HashSet::new();
    let mut projects = Vec::new();
    for item in request.projects {
        let Ok(path) = dunce::canonicalize(&item.path) else {
            continue;
        };
        if !state.runtime.is_local_project_path(&path)
            || !path.is_dir()
            || !seen.insert(path.clone())
        {
            continue;
        }
        let active = active_path.as_ref().is_some_and(|active| active == &path);
        projects.push(OpenProject {
            name: project_display_name(&path, &state.home),
            path,
            active,
        });
    }
    if !projects.is_empty() && !projects.iter().any(|project| project.active) {
        projects[0].active = true;
    }
    state.replace_open_projects(projects);
    Ok(Json(json!({ "projects": state.open_projects().len() })))
}

async fn add_local_project_root(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ProjectRootRequest>,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local || !authorized(&headers, &state) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能由本机工作台授权项目目录",
        ));
    }
    let root = dunce::canonicalize(request.path)
        .map_err(|_| api_error(StatusCode::BAD_REQUEST, "项目根目录不存在或无法访问"))?;
    if !root.is_dir() || platform::windows_path::is_git_metadata_path(&root) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "项目根目录必须是可访问的普通文件夹",
        ));
    }
    let mut settings = load_settings(&state.config_dir);
    if !settings
        .project_roots
        .iter()
        .filter_map(|path| dunce::canonicalize(path).ok())
        .any(|path| path == root)
    {
        settings.project_roots.push(root.clone());
        save_settings(&state.config_dir, &settings)
            .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        state.runtime.replace_project_roots(
            settings
                .project_roots
                .iter()
                .filter_map(|path| dunce::canonicalize(path).ok())
                .collect(),
        );
    }
    Ok(Json(json!({ "path": root, "authorized": true })))
}

async fn resolve_local_project_path(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ProjectPathRequest>,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local || !authorized(&headers, &state) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能由本机工作台解析项目路径",
        ));
    }
    let path = expand_project_path(&request.path, &state.home)
        .and_then(|path| dunce::canonicalize(path).ok())
        .filter(|path| path.is_dir())
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "项目路径不存在或不是文件夹"))?;
    if platform::windows_path::is_git_metadata_path(&path) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "不能把 Git 元数据目录作为项目",
        ));
    }
    Ok(Json(json!({
        "path": path,
        "authorized": state.runtime.is_local_project_path(&path),
    })))
}

async fn local_shells(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local || !authorized(&headers, &state) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能由本机工作台管理终端 shell",
        ));
    }
    Ok(Json(shell_payload(&state)))
}

async fn update_local_shell(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ShellSelectionRequest>,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local || !authorized(&headers, &state) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能由本机工作台管理终端 shell",
        ));
    }
    let resolution = platform::shell::resolve_shells(None);
    let Some(shell) = resolution
        .shells
        .iter()
        .find(|shell| shell.id == request.id)
    else {
        return Err(api_error(StatusCode::BAD_REQUEST, "所选 shell 当前不可用"));
    };
    state
        .sessions
        .set_shell_program(shell.program.to_string_lossy().into_owned());
    let mut settings = load_settings(&state.config_dir);
    settings.shell_id = Some(shell.id.clone());
    save_settings(&state.config_dir, &settings)
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(shell_payload(&state)))
}

fn shell_payload(state: &AppState) -> Value {
    let settings = load_settings(&state.config_dir);
    let resolution = platform::shell::resolve_shells(settings.shell_id.as_deref());
    json!({
        "selected": settings.shell_id.or_else(|| resolution.selected.as_ref().map(|shell| shell.id.clone())),
        "selectionAvailable": resolution.selection_available,
        "shells": resolution.shells.iter().map(|shell| json!({
            "id": shell.id,
            "dialect": shell.dialect.as_str(),
            "program": shell.program.to_string_lossy(),
            "display": shell.display,
        })).collect::<Vec<_>>(),
    })
}

/// 本机工作台把终端名称同步到服务端，远程页通过事件连接实时更新。
async fn update_local_session_name(
    State(state): State<AppState>,
    Json(request): Json<SessionNameRequest>,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只有本机工作台可以同步终端名称",
        ));
    }
    let Some(label) = sanitize_session_label(&request.label) else {
        return Err(api_error(StatusCode::BAD_REQUEST, "终端名称不能为空"));
    };
    let label_source = match request.label_source.as_deref() {
        Some("auto") => SessionLabelSource::Auto,
        Some("manual") | None => SessionLabelSource::Manual,
        Some(_) => {
            return Err(api_error(
                StatusCode::BAD_REQUEST,
                "终端名称来源只能是 auto 或 manual",
            ));
        }
    };
    let Some(session) =
        state
            .sessions
            .update_label_with_source(request.session_id, label, label_source)
    else {
        return Err(api_error(StatusCode::NOT_FOUND, "终端不存在或已结束"));
    };
    Ok(Json(json!({
        "sessionId": session.id,
        "label": session.label,
        "labelSource": session.label_source.as_str(),
        "revision": session.revision,
    })))
}

/// 结束操作由服务端会话 ID 驱动，不依赖某个终端数据 WebSocket 仍然在线。
async fn end_local_session(
    State(state): State<AppState>,
    Json(request): Json<SessionEndRequest>,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只有本机工作台可以结束终端",
        ));
    }
    let Some((revision, cleanup)) = state.sessions.end_with_status(request.session_id) else {
        return Err(api_error(StatusCode::NOT_FOUND, "终端不存在或已结束"));
    };
    Ok(Json(json!({
        "sessionId": request.session_id,
        "ended": true,
        "revision": revision,
        "treeCleanup": cleanup.tree_cleanup,
        "residualCount": cleanup.residual_count,
        "cleanupDetail": cleanup.detail,
    })))
}

fn sanitize_session_label(value: &str) -> Option<String> {
    let mut cleaned = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_control() {
            cleaned.push(' ');
        } else if matches!(
            character,
            '\u{061c}'
                | '\u{200b}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        ) {
            continue;
        } else {
            cleaned.push(character);
        }
    }
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let label: String = collapsed.chars().take(MAX_SESSION_LABEL_CHARS).collect();
    (!label.is_empty()).then_some(label)
}

async fn pair(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<PairRequest>,
) -> Result<Json<Value>, ApiError> {
    let result = match state.endpoint {
        EndpointKind::Local => state.pairing.verify_pin_for(
            &request.pin,
            ClientRole::Local,
            EndpointKind::Local,
            peer.ip(),
        ),
        EndpointKind::Lan => state.pairing.verify_pin_for(
            &request.pin,
            ClientRole::Remote,
            EndpointKind::Lan,
            peer.ip(),
        ),
        EndpointKind::Public => {
            let client_ip = public_client_ip(&headers, peer.ip());
            let result = state
                .pairing
                .verify_public_challenge(&request.code, client_ip);
            if !state.public.is_enabled() {
                state.pairing.revoke_public_access();
                return Err(api_error(StatusCode::SERVICE_UNAVAILABLE, "公网访问已关闭"));
            }
            result
        }
    };
    match result {
        Ok(token) => Ok(Json(json!({ "token": token }))),
        Err(PairError::InvalidPin) => Err(api_error(
            StatusCode::UNAUTHORIZED,
            if state.endpoint == EndpointKind::Public {
                "配对码无效或已过期"
            } else {
                "PIN 不正确"
            },
        )),
        Err(PairError::Locked { retry_after_secs }) => Err((
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": format!("尝试次数过多，请在 {retry_after_secs} 秒后重试"),
                "retryAfterSeconds": retry_after_secs,
            })),
        )),
        Err(PairError::Internal) => Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "无法创建会话令牌",
        )),
    }
}

async fn pair_info(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "codeLength": if state.endpoint == EndpointKind::Public { 12 } else { 5 },
        "endpoint": match state.endpoint {
            EndpointKind::Local => "local",
            EndpointKind::Lan => "lan",
            EndpointKind::Public => "public",
        },
    }))
}

async fn public_access_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local || !authorized(&headers, &state) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能在本机工作台设置公网访问",
        ));
    }
    Ok(Json(public_access_payload(&state)))
}

async fn update_public_access_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<PublicAccessRequest>,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local || !authorized(&headers, &state) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能在本机工作台设置公网访问",
        ));
    }

    let port = state.public.port();
    let requested = PublicAccessConfig {
        address: request.address.trim().to_string(),
        enabled: request.enabled,
    };
    let normalized_address = if request.enabled {
        requested
            .validate(port)
            .map_err(|error| api_error(StatusCode::BAD_REQUEST, error))?
            .address()
            .to_string()
    } else if requested.address.is_empty() {
        let current = state.public.saved_config().address;
        current.trim().to_string()
    } else {
        requested
            .validate(port)
            .map(|validated| validated.address().to_string())
            .unwrap_or_else(|_| requested.address.clone())
    };
    let public_config = PublicAccessConfig {
        address: normalized_address,
        enabled: request.enabled,
    };

    let mut settings = load_settings(&state.config_dir);
    settings.public_access = public_config.clone();
    if !request.enabled {
        configure_public_access(&state.runtime, public_config, false)
            .await
            .map_err(|error| {
                api_error(StatusCode::CONFLICT, format!("无法关闭公网访问：{error:#}"))
            })?;
        save_settings(&state.config_dir, &settings)
            .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        return Ok(Json(public_access_payload(&state)));
    }

    if let Err(error) = configure_public_access(&state.runtime, public_config.clone(), true).await {
        let failed = PublicAccessConfig {
            address: public_config.address,
            enabled: false,
        };
        state.public.load_config(failed.clone());
        settings.public_access = failed;
        let _ = save_settings(&state.config_dir, &settings);
        return Err(api_error(
            StatusCode::CONFLICT,
            format!("无法开启公网访问：{error:#}"),
        ));
    }
    if let Err(error) = save_settings(&state.config_dir, &settings) {
        let _ = configure_public_access(
            &state.runtime,
            PublicAccessConfig {
                address: public_config.address,
                enabled: false,
            },
            false,
        )
        .await;
        return Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            error.to_string(),
        ));
    }
    Ok(Json(public_access_payload(&state)))
}

async fn rotate_public_challenge(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local || !authorized(&headers, &state) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能在本机工作台管理配对码",
        ));
    }
    if !state.public.is_enabled() {
        return Err(api_error(StatusCode::CONFLICT, "请先开启公网访问"));
    }
    state
        .pairing
        .create_public_challenge()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "无法生成公网配对码"))?;
    Ok(Json(public_access_payload(&state)))
}

fn public_access_payload(state: &AppState) -> Value {
    let config = state.public.saved_config();
    let mut payload = json!({
        "enabled": state.public.is_enabled(),
        "connected": state.public.is_connected(),
        "address": config.address,
    });
    if let Some(challenge) = state
        .public
        .is_enabled()
        .then(|| state.pairing.public_challenge_status())
        .flatten()
    {
        payload["pairingChallenge"] = json!(challenge.code);
        payload["challengeExpiresInSeconds"] = json!(challenge.expires_in_seconds);
    }
    payload
}

async fn remote_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if !authorized(&headers, &state) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "令牌无效"));
    }
    let snapshot = state.sessions.snapshot();

    let mut projects = state.open_projects();
    for session in &snapshot.sessions {
        if !projects.iter().any(|project| project.path == session.cwd) {
            projects.push(OpenProject {
                path: session.cwd.clone(),
                name: project_display_name(&session.cwd, &state.home),
                active: false,
            });
        }
    }
    if !projects.is_empty() && !projects.iter().any(|project| project.active) {
        projects[0].active = true;
    }

    let project_values: Vec<Value> = projects
        .iter()
        .map(|project| {
            json!({
                "path": project.path.to_string_lossy(),
                "name": project.name,
                "active": project.active,
            })
        })
        .collect();
    let sessions: Vec<Value> = snapshot
        .sessions
        .iter()
        .map(|session| {
            json!({
                "id": session.id,
                "label": session.label,
                "labelSource": session.label_source.as_str(),
                "directory": project_display_name(&session.cwd, &state.home),
                "projectPath": session.cwd.to_string_lossy(),
                "status": "online",
                "revision": session.revision,
                "createRequestId": session.create_request_id,
            })
        })
        .collect();
    Ok(Json(json!({
        "epoch": snapshot.epoch,
        "revision": snapshot.revision,
        "projects": project_values,
        "sessions": sessions,
    })))
}

async fn remote_info(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let Some(role) = authorized_role(&headers, &state) else {
        return Err(api_error(StatusCode::UNAUTHORIZED, "令牌无效"));
    };
    let include_pin = role == ClientRole::Local && state.endpoint == EndpointKind::Local;
    Ok(Json(remote_service_payload(&state, include_pin)))
}

async fn remote_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if !authorized(&headers, &state) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "令牌无效"));
    }
    Ok(Json(remote_service_payload(
        &state,
        state.endpoint == EndpointKind::Local,
    )))
}

async fn update_remote_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<LanSettingRequest>,
) -> Result<Json<Value>, ApiError> {
    if !authorized(&headers, &state) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "令牌无效"));
    }
    if state.endpoint != EndpointKind::Local {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能在电脑本机设置局域网访问",
        ));
    }

    let result = if request.enabled {
        enable_lan(&state.runtime).await
    } else {
        disable_lan(&state.runtime).await
    };
    if let Err(error) = result {
        return Err(api_error(
            StatusCode::CONFLICT,
            format!("无法开启局域网访问：{error:#}"),
        ));
    }
    let mut settings = load_settings(&state.config_dir);
    settings.lan_enabled = request.enabled;
    if let Err(error) = save_settings(&state.config_dir, &settings) {
        eprintln!("无法保存局域网设置：{error:#}");
    }
    Ok(Json(remote_service_payload(
        &state,
        state.endpoint == EndpointKind::Local,
    )))
}

fn remote_service_payload(state: &AppState, include_pin: bool) -> Value {
    let lan_enabled = state.lan.is_enabled();
    let scheme = state.lan_transport.scheme();
    let urls: Vec<Value> = if lan_enabled {
        lan_usable_addresses()
            .into_iter()
            .map(|(interface, ip)| {
                json!({
                    "interface": interface,
                    "url": format!("{scheme}://{}/remote", SocketAddr::new(ip, state.lan_port)),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut payload = json!({
        "lanEnabled": lan_enabled,
        "listenAddress": SocketAddr::from(([127, 0, 0, 1], state.local_port)).to_string(),
        "port": state.lan_port,
        "localPort": state.local_port,
        "lanPort": state.lan_port,
        "urls": urls,
        "transport": if state.lan_transport.is_https() { "HTTPS / WSS" } else { "HTTP / WS" },
        "firewallCommand": if cfg!(windows) && include_pin {
            format!(
                "New-NetFirewallRule -DisplayName 'myserver LAN terminal' -Direction Inbound -Action Allow -Protocol TCP -LocalPort {}",
                state.lan_port
            )
        } else {
            String::new()
        },
        "certificateUrl": if state.lan_transport.is_https() && state.tls.is_some() { "/ca.crt" } else { "" },
        "certificateFingerprint": state
            .tls
            .as_ref()
            .map(|material| material.ca_fingerprint.as_str())
            .unwrap_or(""),
        "homePath": state.home.to_string_lossy(),
        "homeLabel": home_label(),
        "caTrustAvailable": cfg!(windows),
    });
    if include_pin {
        payload["pin"] = json!(state.pairing.pin());
        payload["connectedDevices"] = json!(
            state
                .runtime
                .connected_devices()
                .into_iter()
                .map(|device| {
                    let label = match device.kind.as_str() {
                        "phone" => "手机",
                        "tablet" => "平板",
                        _ => "电脑",
                    };
                    json!({
                        "kind": device.kind,
                        "label": label,
                        "address": device.ip.to_string(),
                    })
                })
                .collect::<Vec<_>>()
        );
    }
    payload
}

async fn ca_certificate(State(state): State<AppState>) -> Response {
    let Some(material) = state.tls.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/x-x509-ca-cert")
        .header(
            CONTENT_DISPOSITION,
            "attachment; filename=\"myserver-local-ca.crt\"",
        )
        .header(CACHE_CONTROL, "no-store")
        .body(Body::from(material.ca_pem.clone()))
    {
        Ok(response) => response,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn trust_local_ca(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if state.endpoint != EndpointKind::Local || !authorized(&headers, &state) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能由本机工作台信任本地 CA",
        ));
    }
    let material = state
        .tls
        .as_ref()
        .ok_or_else(|| api_error(StatusCode::CONFLICT, "本地 CA 证书当前不可用"))?;
    #[cfg(windows)]
    {
        let system_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let certutil = system_root.join("System32").join("certutil.exe");
        let output = tokio::time::timeout(
            Duration::from_secs(10),
            Command::new(certutil)
                .args(["-f", "-user", "-addstore", "Root"])
                .arg(&material.ca_cert_path)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| api_error(StatusCode::GATEWAY_TIMEOUT, "certutil.exe 超过 10 秒时限"))?
        .map_err(|error| {
            api_error(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("无法启动 certutil.exe：{error}"),
            )
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(api_error(
                StatusCode::CONFLICT,
                if stderr.is_empty() {
                    String::from_utf8_lossy(&output.stdout).trim().to_string()
                } else {
                    stderr
                },
            ));
        }
        Ok(Json(json!({
            "trusted": true,
            "store": "CurrentUser\\Root",
            "fingerprint": material.ca_fingerprint,
        })))
    }
    #[cfg(not(windows))]
    {
        let _ = material;
        Err(api_error(
            StatusCode::NOT_IMPLEMENTED,
            "当前平台不支持 Windows 当前用户 CA 信任操作",
        ))
    }
}

async fn request_guard(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let authority = request
        .uri()
        .authority()
        .map(|value| value.as_str().to_string());
    let authority = authority.as_deref();
    if state.endpoint == EndpointKind::Public {
        if !state.public.is_enabled() {
            return api_error(StatusCode::SERVICE_UNAVAILABLE, "公网访问已关闭").into_response();
        }
        let Some(config) = state.public.validated_config() else {
            return api_error(StatusCode::SERVICE_UNAVAILABLE, "公网访问配置无效").into_response();
        };
        if request
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .is_none()
        {
            return api_error(StatusCode::FORBIDDEN, "无法验证客户端连接").into_response();
        }

        let Some(request_port) = config.request_authority_port(request.headers(), authority) else {
            return api_error(StatusCode::FORBIDDEN, "请求主机不受允许").into_response();
        };
        let path = request.uri().path();
        let origin = single_header(request.headers(), &axum::http::header::ORIGIN);
        if request.headers().contains_key(axum::http::header::ORIGIN) && origin.is_none() {
            return api_error(StatusCode::FORBIDDEN, "请求来源不受允许").into_response();
        }
        let origin_required = path == "/ws"
            || path == "/ws/events"
            || ((path == "/api" || path.starts_with("/api/"))
                && request.method() != axum::http::Method::GET
                && request.method() != axum::http::Method::HEAD);
        if origin.is_some_and(|origin| !config.origin_matches_port(origin, request_port))
            || (origin_required && origin.is_none())
        {
            return api_error(StatusCode::FORBIDDEN, "请求来源不受允许").into_response();
        }
    } else {
        if !ws::request_host_allowed_with_authority(request.headers(), authority, &state) {
            return api_error(StatusCode::FORBIDDEN, "请求主机不受允许").into_response();
        }
        let is_git_action = matches!(
            request.uri().path(),
            git::ACTION_ROUTE | git::BATCH_ACTION_ROUTE
        ) && request.method() == axum::http::Method::POST;
        let origin = request.headers().get(axum::http::header::ORIGIN);
        let invalid_action_origin = is_git_action
            && (origin.is_some() || state.endpoint == EndpointKind::Lan)
            && single_header(request.headers(), &axum::http::header::ORIGIN).is_none();
        if invalid_action_origin
            || origin.is_some_and(|origin| {
                !origin.to_str().is_ok_and(|value| {
                    ws::origin_matches_host_with_authority(
                        value,
                        request.headers(),
                        authority,
                        &state,
                    )
                })
            })
        {
            return api_error(StatusCode::FORBIDDEN, "请求来源不受允许").into_response();
        }
    }

    let path = request.uri().path();
    let method = request.method().clone();
    if state.endpoint == EndpointKind::Public
        && !path.starts_with("/api/")
        && path != "/api"
        && !matches!(path, "/ws" | "/ws/events")
        && !public_static_route_allowed(path, &method)
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if state.endpoint == EndpointKind::Public
        && (path == "/api" || path.starts_with("/api/"))
        && !public_api_route_allowed(path, &method)
    {
        return api_error(StatusCode::FORBIDDEN, "公网入口不允许此操作").into_response();
    }
    if (path == "/api" || path.starts_with("/api/"))
        && path != "/api/pair"
        && path != "/api/pair/info"
        && path != "/api/local/session"
    {
        let Some(role) = authorized_role(request.headers(), &state) else {
            return api_error(StatusCode::UNAUTHORIZED, "令牌无效或已失效").into_response();
        };
        let local_only = path == "/api/remote/settings" || !path.starts_with("/api/remote/");
        let remote_git_access = role == ClientRole::Remote
            && matches!(state.endpoint, EndpointKind::Lan | EndpointKind::Public)
            && remote_git_access_allowed(&request, &state);
        if local_only
            && (role != ClientRole::Local || state.endpoint != EndpointKind::Local)
            && !remote_git_access
        {
            return api_error(StatusCode::FORBIDDEN, "此操作只能由本机工作台执行").into_response();
        }
    }
    let is_api = path == "/api" || path.starts_with("/api/");
    let mut response = next.run(request).await;
    if is_api {
        response
            .headers_mut()
            .insert(CACHE_CONTROL, "no-store".parse().unwrap());
    }
    response
}

fn single_header<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn public_client_ip(headers: &HeaderMap, peer: IpAddr) -> IpAddr {
    if !peer.is_loopback() {
        return peer;
    }
    let real_ip_header = HeaderName::from_static("x-real-ip");
    single_header(headers, &real_ip_header)
        .and_then(|value| value.trim().parse::<IpAddr>().ok())
        .unwrap_or(peer)
}

fn public_api_route_allowed(path: &str, method: &axum::http::Method) -> bool {
    if matches!(
        path,
        "/api/pair" | git::ACTION_ROUTE | git::BATCH_ACTION_ROUTE
    ) {
        return *method == axum::http::Method::POST;
    }
    if path == "/api/pair/info" || path == "/api/remote/sessions" {
        return *method == axum::http::Method::GET;
    }
    *method == axum::http::Method::GET
        && matches!(
            path,
            "/api/git"
                | "/api/git/diff"
                | "/api/commit/file"
                | "/api/timeline"
                | "/api/head"
                | "/api/commit"
        )
}

fn public_static_route_allowed(path: &str, method: &axum::http::Method) -> bool {
    (method == axum::http::Method::GET || method == axum::http::Method::HEAD)
        && (matches!(path, "/remote" | "/favicon.svg" | "/ca.crt")
            || path.starts_with("/assets/")
            || path.starts_with("/fonts/"))
}

fn remote_git_access_allowed(request: &Request<Body>, state: &AppState) -> bool {
    let is_action = request.method() == axum::http::Method::POST
        && matches!(
            request.uri().path(),
            git::ACTION_ROUTE | git::BATCH_ACTION_ROUTE
        );
    let is_read = request.method() == axum::http::Method::GET
        && matches!(
            request.uri().path(),
            "/api/git"
                | "/api/git/diff"
                | "/api/commit/file"
                | "/api/timeline"
                | "/api/head"
                | "/api/commit"
        );
    if !is_action && !is_read {
        return false;
    }
    let Some(query) = request.uri().query() else {
        return false;
    };
    let paths: Vec<_> = form_urlencoded::parse(query.as_bytes())
        .filter(|(key, _)| key == "path")
        .map(|(_, value)| value.into_owned())
        .collect();
    !paths.is_empty()
        && (!is_action || paths.len() == 1)
        && paths.iter().all(|raw| {
            dunce::canonicalize(raw)
                .ok()
                .is_some_and(|path| state.runtime.is_remote_project(&path))
        })
}

fn authorized_role(headers: &HeaderMap, state: &AppState) -> Option<ClientRole> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let token = value.strip_prefix("Bearer ")?.trim();
    state.pairing.authorize_for(token, state.endpoint)
}

pub(crate) fn authorized(headers: &HeaderMap, state: &AppState) -> bool {
    authorized_role(headers, state).is_some()
}

fn load_settings(config_dir: &Path) -> SavedSettings {
    let path = config_dir.join("settings.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_settings(config_dir: &Path, settings: &SavedSettings) -> Result<()> {
    fs::create_dir_all(config_dir)
        .with_context(|| format!("无法创建配置目录 {}", config_dir.display()))?;
    let path = config_dir.join("settings.json");
    let contents = serde_json::to_vec_pretty(settings)?;
    fs::write(&path, contents).with_context(|| format!("无法写入 {}", path.display()))
}

async fn enable_lan(runtime: &Arc<Runtime>) -> Result<()> {
    enable_lan_with_addresses(runtime, lan_usable_addresses()).await
}

async fn enable_lan_with_addresses(
    runtime: &Arc<Runtime>,
    addresses: Vec<(String, IpAddr)>,
) -> Result<()> {
    let mut slot = runtime.lan.slot().await;
    if slot.handle.is_some() {
        runtime.lan.set_enabled(true);
        return Ok(());
    }

    if runtime.lan_transport.is_https() {
        let material = runtime.tls.as_ref().context("HTTPS 已启用但未加载证书")?;
        let public_host = runtime
            .public
            .is_enabled()
            .then(|| runtime.public.validated_config())
            .flatten()
            .map(|config| config.address().to_string());
        material.regenerate_server_certificate(
            &addresses.iter().map(|(_, ip)| *ip).collect::<Vec<_>>(),
            public_host.as_deref(),
        )?;
    }

    let listener = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, runtime.lan_port))
        .with_context(|| format!("端口 {} 可能已被占用", runtime.lan_port))?;
    listener.set_nonblocking(true)?;
    let app = build_router(AppState {
        runtime: Arc::clone(runtime),
        endpoint: EndpointKind::Lan,
    });
    let handle = Handle::new();
    let task = if runtime.lan_transport.is_https() {
        let material = runtime.tls.as_ref().context("HTTPS 已启用但未加载证书")?;
        let config = RustlsConfig::from_pem_file(&material.cert_path, &material.key_path)
            .await
            .context("无法加载局域网 HTTPS 证书")?;
        let server = axum_server::from_tcp_rustls(listener, config)?.handle(handle.clone());
        tokio::spawn(async move {
            if let Err(error) = server
                .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                .await
            {
                eprintln!("局域网 HTTPS 服务异常退出：{error}");
            }
        })
    } else {
        let server = axum_server::from_tcp(listener)?.handle(handle.clone());
        tokio::spawn(async move {
            if let Err(error) = server
                .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                .await
            {
                eprintln!("局域网 HTTP 服务异常退出：{error}");
            }
        })
    };
    slot.handle = Some(handle);
    slot.task = Some(task);
    runtime.lan.set_enabled(true);
    Ok(())
}

async fn monitor_lan_addresses(runtime: Arc<Runtime>) {
    let mut previous = lan_usable_addresses();
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let current = lan_usable_addresses();
        if current == previous {
            continue;
        }
        previous = current.clone();
        if !runtime.lan.is_enabled() || !runtime.lan_transport.is_https() {
            continue;
        }
        match restart_lan_for_address_change(&runtime, current).await {
            Ok(()) => eprintln!("局域网 IPv4 地址变化后已更新 TLS SAN 并重启监听"),
            Err(error) => {
                eprintln!("局域网 IPv4 更新失败，继续重试：{error:#}");
                previous = Vec::new();
            }
        }
    }
}

async fn restart_lan_for_address_change(
    runtime: &Arc<Runtime>,
    addresses: Vec<(String, IpAddr)>,
) -> Result<()> {
    let (handle, task) = {
        let mut slot = runtime.lan.slot().await;
        if slot.handle.is_none() {
            return Ok(());
        }
        runtime.lan.set_enabled(false);
        (slot.handle.take(), slot.task.take())
    };
    if let Some(handle) = handle {
        handle.graceful_shutdown(Some(Duration::from_secs(1)));
    }
    if let Some(mut task) = task
        && tokio::time::timeout(Duration::from_secs(2), &mut task)
            .await
            .is_err()
    {
        task.abort();
        let _ = task.await;
    }
    if runtime.lan_transport.is_https() {
        let material = runtime.tls.as_ref().context("HTTPS 已启用但未加载证书")?;
        let public_host = runtime
            .public
            .is_enabled()
            .then(|| runtime.public.validated_config())
            .flatten()
            .map(|config| config.address().to_string());
        material.regenerate_server_certificate(
            &addresses.iter().map(|(_, ip)| *ip).collect::<Vec<_>>(),
            public_host.as_deref(),
        )?;
    }
    enable_lan_with_addresses(runtime, addresses).await
}

async fn disable_lan(runtime: &Arc<Runtime>) -> Result<()> {
    runtime.lan.set_enabled(false);
    runtime.pairing.revoke_remote_tokens();
    let (handle, task) = {
        let mut slot = runtime.lan.slot().await;
        (slot.handle.take(), slot.task.take())
    };
    if let Some(handle) = handle {
        handle.graceful_shutdown(Some(Duration::from_secs(1)));
    }
    if let Some(mut task) = task
        && tokio::time::timeout(Duration::from_secs(2), &mut task)
            .await
            .is_err()
    {
        task.abort();
        let _ = task.await;
    }
    Ok(())
}

async fn start_lan_server(runtime: &Arc<Runtime>) -> Result<()> {
    enable_lan(runtime).await
}

async fn stop_lan_server(runtime: &Arc<Runtime>) {
    if let Err(error) = disable_lan(runtime).await {
        eprintln!("关闭局域网访问时出错：{error:#}");
    }
}

async fn configure_public_access(
    runtime: &Arc<Runtime>,
    config: PublicAccessConfig,
    enabled: bool,
) -> Result<()> {
    let mut slot = runtime.public.slot().await;
    if !enabled {
        stop_public_server(runtime, &mut slot).await;
        runtime.public.load_config(PublicAccessConfig {
            address: config.address,
            enabled: false,
        });
        return Ok(());
    }

    let port = runtime.public.port();
    let validated = config.validate(port).map_err(anyhow::Error::msg)?;
    let normalized = PublicAccessConfig {
        address: validated.address().to_string(),
        enabled: true,
    };
    if runtime.public.is_enabled()
        && slot.handle.is_some()
        && runtime.public.saved_config() == normalized
    {
        return Ok(());
    }

    stop_public_server(runtime, &mut slot).await;
    let relay_url = relay_tunnel_url(&validated)?;
    let relay_token = runtime
        .relay_token
        .as_ref()
        .context("未配置 MYSERVER_RELAY_TOKEN，无法连接公网转发服务器")?;
    tunnel::relay_auth_header(relay_token)?;
    let relay_token = relay_token.clone();
    let public_origin = validated.origin().to_string();
    runtime
        .public
        .update_config(normalized)
        .map_err(anyhow::Error::msg)?;

    // 回环入口仍以公网远程权限处理请求；绝不接入本机工作台入口。
    let listener = std::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .context("无法创建公网远程内部回环入口")?;
    listener.set_nonblocking(true)?;
    let upstream_addr = listener.local_addr()?;
    let app = build_router(AppState {
        runtime: Arc::clone(runtime),
        endpoint: EndpointKind::Public,
    });
    let handle = Handle::new();
    let server = axum_server::from_tcp(listener)
        .context("无法创建公网远程内部回环服务")?
        .handle(handle.clone());

    runtime.pairing.create_public_challenge()?;
    runtime.public.set_enabled(true);
    let server_runtime = Arc::clone(runtime);
    let task = tokio::spawn(async move {
        let result = server
            .serve(app.into_make_service_with_connect_info::<SocketAddr>())
            .await;
        if server_runtime.public.is_enabled() {
            server_runtime.public.set_enabled(false);
            server_runtime.pairing.revoke_public_access();
            let mut slot = server_runtime.public.slot().await;
            slot.handle.take();
            slot.task.take();
            if let Some(task) = slot.connector_task.take() {
                task.abort();
            }
            match result {
                Ok(()) => eprintln!("公网远程内部入口意外结束，已关闭公网访问"),
                Err(error) => eprintln!("公网远程内部入口异常退出：{error}"),
            }
        }
    });

    let custom_ca = std::env::var_os("MYSERVER_PUBLIC_RELAY_CA")
        .map(PathBuf::from)
        .or_else(|| {
            let bundled = runtime.config_dir.join("relay-ca.pem");
            bundled.is_file().then_some(bundled)
        });
    let status_runtime = Arc::clone(runtime);
    let control = relay_client::Control {
        enabled: runtime.public.subscribe(),
        shutdown: runtime.subscribe_shutdown(),
        custom_ca,
        on_connected: Arc::new(move |connected| {
            status_runtime.public.set_connected(connected);
        }),
    };
    let connector_task = tokio::spawn(relay_client::run(
        relay_url,
        upstream_addr,
        public_origin,
        control,
        relay_token,
    ));
    slot.handle = Some(handle);
    slot.task = Some(task);
    slot.connector_task = Some(connector_task);
    Ok(())
}

fn relay_tunnel_url(config: &ValidatedPublicAccess) -> Result<String> {
    let override_url = std::env::var("MYSERVER_PUBLIC_RELAY_URL").ok();
    relay_tunnel_url_with_override(config, override_url.as_deref())
}

fn relay_tunnel_url_with_override(
    config: &ValidatedPublicAccess,
    override_url: Option<&str>,
) -> Result<String> {
    let relay_url = match override_url.map(str::trim).filter(|url| !url.is_empty()) {
        Some(url) => url.to_string(),
        None => format!(
            "wss://{}{}",
            config
                .origin()
                .strip_prefix("https://")
                .context("公网地址必须使用 HTTPS")?,
            tunnel::TUNNEL_PATH,
        ),
    };
    tunnel::validate_relay_url(&relay_url)?;
    Ok(relay_url)
}

#[cfg(test)]
async fn configure_public_access_direct(
    runtime: &Arc<Runtime>,
    config: PublicAccessConfig,
    enabled: bool,
    rotate_challenge: bool,
) -> Result<()> {
    let mut slot = runtime.public.slot().await;
    if !enabled {
        stop_public_server(runtime, &mut slot).await;
        runtime.public.load_config(PublicAccessConfig {
            address: config.address,
            enabled: false,
        });
        return Ok(());
    }

    let port = runtime.public.port();
    let validated = config.validate(port).map_err(anyhow::Error::msg)?;
    let normalized = PublicAccessConfig {
        address: validated.address().to_string(),
        enabled: true,
    };
    if runtime.public.is_enabled()
        && slot.handle.is_some()
        && runtime.public.saved_config() == normalized
    {
        if rotate_challenge {
            runtime.pairing.create_public_challenge()?;
        }
        return Ok(());
    }

    stop_public_server(runtime, &mut slot).await;
    runtime
        .public
        .update_config(normalized)
        .map_err(anyhow::Error::msg)?;

    let material = match runtime.tls.as_ref() {
        Some(material) => material,
        None => {
            runtime.public.set_enabled(false);
            runtime.pairing.revoke_public_access();
            anyhow::bail!("公网访问需要 HTTPS 证书，但证书材料不可用");
        }
    };
    let lan_ips = lan_usable_addresses()
        .into_iter()
        .map(|(_, ip)| ip)
        .collect::<Vec<_>>();
    if let Err(error) =
        material.regenerate_server_certificate(&lan_ips, Some(validated.host_for_tls()))
    {
        runtime.public.set_enabled(false);
        runtime.pairing.revoke_public_access();
        return Err(error.context("无法生成公网 HTTPS 证书"));
    }
    let tls = match RustlsConfig::from_pem_file(&material.cert_path, &material.key_path).await {
        Ok(config) => config,
        Err(error) => {
            runtime.public.set_enabled(false);
            runtime.pairing.revoke_public_access();
            return Err(error).context("无法加载公网 HTTPS 证书");
        }
    };

    let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    let listener = match std::net::TcpListener::bind(address) {
        Ok(listener) => listener,
        Err(error) => {
            runtime.public.set_enabled(false);
            runtime.pairing.revoke_public_access();
            return Err(error)
                .with_context(|| format!("无法绑定公网端口 {port}（{address} 可能已被占用）"));
        }
    };
    if let Err(error) = listener.set_nonblocking(true) {
        runtime.public.set_enabled(false);
        runtime.pairing.revoke_public_access();
        return Err(error.into());
    }
    let app = build_router(AppState {
        runtime: Arc::clone(runtime),
        endpoint: EndpointKind::Public,
    });
    let handle = Handle::new();
    let server = match axum_server::from_tcp_rustls(listener, tls) {
        Ok(server) => server.handle(handle.clone()),
        Err(error) => {
            runtime.public.set_enabled(false);
            runtime.pairing.revoke_public_access();
            return Err(error.into());
        }
    };

    if let Err(error) = runtime.pairing.create_public_challenge() {
        runtime.public.set_enabled(false);
        runtime.pairing.revoke_public_access();
        return Err(error);
    }
    runtime.public.set_enabled(true);
    let server_runtime = Arc::clone(runtime);
    let task = tokio::spawn(async move {
        let result = server
            .serve(app.into_make_service_with_connect_info::<SocketAddr>())
            .await;
        if server_runtime.public.is_enabled() {
            server_runtime.public.set_enabled(false);
            server_runtime.pairing.revoke_public_access();
            let mut slot = server_runtime.public.slot().await;
            slot.handle.take();
            slot.task.take();
            match result {
                Ok(()) => eprintln!("公网 HTTPS 服务意外结束，已关闭公网访问并撤销令牌"),
                Err(error) => {
                    eprintln!("公网 HTTPS 服务异常退出，已关闭公网访问并撤销令牌：{error}")
                }
            }
        }
    });
    slot.handle = Some(handle);
    slot.task = Some(task);
    Ok(())
}

async fn stop_public_server(runtime: &Arc<Runtime>, slot: &mut state::PublicServerSlot) {
    runtime.public.set_enabled(false);
    runtime.pairing.revoke_public_access();
    runtime.public.set_connected(false);
    let connector = slot.connector_task.take();
    if let Some(mut connector) = connector
        && tokio::time::timeout(Duration::from_millis(600), &mut connector)
            .await
            .is_err()
    {
        connector.abort();
        let _ = connector.await;
    }
    let handle = slot.handle.take();
    let task = slot.task.take();
    if let Some(handle) = handle {
        handle.graceful_shutdown(Some(Duration::from_secs(1)));
    }
    if let Some(mut task) = task
        && tokio::time::timeout(Duration::from_secs(2), &mut task)
            .await
            .is_err()
    {
        task.abort();
        let _ = task.await;
    }
}

async fn stop_public_server_for_shutdown(runtime: &Arc<Runtime>) {
    let mut slot = runtime.public.slot().await;
    stop_public_server(runtime, &mut slot).await;
}

fn resolve_home() -> Result<PathBuf> {
    let candidates: &[&str] = if cfg!(windows) {
        &["USERPROFILE", "HOME"]
    } else {
        &["HOME"]
    };
    for key in candidates {
        if let Some(value) = std::env::var_os(key)
            && let Ok(path) = dunce::canonicalize(PathBuf::from(value))
        {
            return Ok(path);
        }
    }
    anyhow::bail!("无法解析用户主目录（HOME / USERPROFILE）")
}

fn home_label() -> &'static str {
    if cfg!(windows) {
        "%USERPROFILE%"
    } else {
        "$HOME"
    }
}

fn default_shell(selected_id: Option<&str>) -> Result<platform::ShellChoice> {
    platform::shell::resolve_shells(selected_id)
        .selected
        .context("没有发现可用的终端 shell")
}

fn expand_project_path(raw: &str, home: &Path) -> Option<PathBuf> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if value == "~" {
        return Some(home.to_path_buf());
    }
    for prefix in ["%USERPROFILE%", "%HOME%"] {
        if value
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            let remainder = value[prefix.len()..].trim_start_matches(['\\', '/']);
            return Some(home.join(remainder));
        }
    }
    if let Some(remainder) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        return Some(home.join(remainder));
    }
    let path = PathBuf::from(value);
    Some(if path.is_absolute() {
        path
    } else {
        home.join(path)
    })
}

fn project_display_name(path: &Path, home: &Path) -> String {
    if path == home {
        return home_label().to_string();
    }
    path.strip_prefix(home)
        .ok()
        .and_then(Path::file_name)
        .or_else(|| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| home_label().to_string())
}

#[derive(serde::Deserialize)]
struct PickFolderRequest {
    path: Option<PathBuf>,
}

enum PickOutcome {
    Selected(PathBuf),
    Cancelled,
}

async fn pick_folder(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<PickFolderRequest>,
) -> Result<Response, ApiError> {
    if !authorized(&headers, &state) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "配对码无效"));
    }

    let start = picker_start_path(&state, request.path);

    let outcome = open_platform_folder(&start).await.map_err(|message| {
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("picker_unavailable: {message}"),
        )
    })?;

    let PickOutcome::Selected(path) = outcome else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let path = dunce::canonicalize(path)
        .map_err(|_| api_error(StatusCode::BAD_REQUEST, "所选文件夹无法访问"))?;
    if !path.is_dir() || platform::windows_path::is_git_metadata_path(&path) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "所选路径不是可用的项目文件夹",
        ));
    }
    let Some(path) = path.to_str() else {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "文件夹路径不是有效的 UTF-8",
        ));
    };
    Ok(Json(json!({
        "path": path,
        "authorized": state.runtime.is_local_project_path(Path::new(path)),
    }))
    .into_response())
}

fn picker_start_path(state: &AppState, requested: Option<PathBuf>) -> PathBuf {
    requested
        .filter(|path| !is_home_placeholder(path))
        .and_then(|path| dunce::canonicalize(path).ok())
        .filter(|path| state.runtime.is_local_project_path(path) && path.is_dir())
        .unwrap_or_else(|| state.home.clone())
}

fn is_home_placeholder(path: &Path) -> bool {
    let Some(value) = path.to_str() else {
        return false;
    };
    let value = value.trim_end_matches(['/', '\\']);
    value == "~"
        || value == "$HOME"
        || value.eq_ignore_ascii_case("%USERPROFILE%")
        || value.eq_ignore_ascii_case("%HOME%")
}

#[cfg(target_os = "linux")]
async fn open_platform_folder(start: &Path) -> Result<PickOutcome, String> {
    match open_portal_folder(start).await {
        Ok(outcome) => Ok(outcome),
        Err(portal_error) => match open_command_folder(start).await {
            Ok(outcome) => Ok(outcome),
            Err(command_error) => Err(format!(
                "系统未提供文件夹选择器：{portal_error}；{command_error}"
            )),
        },
    }
}

#[cfg(all(not(target_os = "linux"), not(target_os = "macos"), not(windows)))]
async fn open_platform_folder(start: &Path) -> Result<PickOutcome, String> {
    open_command_folder(start).await
}

#[cfg(target_os = "macos")]
async fn open_platform_folder(start: &Path) -> Result<PickOutcome, String> {
    open_macos_folder(start).await
}

#[cfg(windows)]
async fn open_platform_folder(start: &Path) -> Result<PickOutcome, String> {
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let powershell = platform::picker::windows_powershell_path(&system_root);
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        Command::new(powershell)
            .args(platform::picker::WINDOWS_PICKER_ARGUMENTS)
            .arg(platform::picker::WINDOWS_PICKER_ENCODED_COMMAND)
            .env("MYSERVER_PICKER_START", start)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "PowerShell 文件夹选择器超时".to_string())?
    .map_err(|error| format!("PowerShell 无法启动：{error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!(
                "文件夹选择器退出状态 {}",
                output.status.code().unwrap_or(-1)
            )
        } else {
            format!("文件夹选择器：{detail}")
        });
    }
    let path = String::from_utf8_lossy(&output.stdout)
        .trim_end_matches(['\r', '\n'])
        .to_string();
    if path.is_empty() {
        Ok(PickOutcome::Cancelled)
    } else {
        Ok(PickOutcome::Selected(PathBuf::from(path)))
    }
}

#[cfg(target_os = "macos")]
async fn open_macos_folder(start: &Path) -> Result<PickOutcome, String> {
    let Some(start) = start.to_str() else {
        return Err("起始文件夹路径不是有效的 UTF-8".to_string());
    };
    // 起始路径通过 argv 传入，避免路径中的引号、反斜杠或换行破坏 AppleScript 源码。
    let script = r#"
on run argv
  try
    set startPath to item 1 of argv
    set startFolder to POSIX file startPath as alias
    set chosenFolder to choose folder with prompt "选择文件夹" default location startFolder
    return POSIX path of chosenFolder
  on error number -128
    return ""
  end try
end run
"#;
    let output = Command::new("osascript")
        .args(["-e", script, "--"])
        .arg(start)
        .output()
        .await
        .map_err(|error| format!("无法启动 macOS 文件夹选择器：{error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!(
                "macOS 文件夹选择器退出状态 {}",
                output.status.code().unwrap_or(-1)
            )
        } else {
            format!("macOS 文件夹选择器：{detail}")
        });
    }
    let path = String::from_utf8_lossy(&output.stdout);
    let path = path.trim_end_matches(['\r', '\n']);
    if path.is_empty() {
        Ok(PickOutcome::Cancelled)
    } else {
        Ok(PickOutcome::Selected(PathBuf::from(path)))
    }
}

#[cfg(target_os = "linux")]
async fn open_portal_folder(start: &Path) -> Result<PickOutcome, String> {
    let request = SelectedFiles::open_file()
        .title("选择文件夹")
        .accept_label("选择")
        .modal(true)
        .multiple(false)
        .directory(true)
        .current_folder(start)
        .map_err(|error| format!("XDG Portal 参数无效：{error}"))?
        .send()
        .await
        .map_err(|error| format!("XDG Portal 不可用：{error}"))?;

    let selected = match request.response() {
        Ok(selected) => selected,
        Err(AshpdError::Response(ResponseError::Cancelled | ResponseError::Other)) => {
            return Ok(PickOutcome::Cancelled);
        }
        Err(error) => return Err(format!("XDG Portal 返回失败：{error}")),
    };

    let Some(uri) = selected.uris().first() else {
        return Ok(PickOutcome::Cancelled);
    };
    let path = Url::parse(uri.as_str())
        .ok()
        .and_then(|url| url.to_file_path().ok())
        .ok_or_else(|| format!("无法解析所选路径：{uri}"))?;
    Ok(PickOutcome::Selected(path))
}

#[cfg(not(any(windows, target_os = "macos")))]
async fn open_command_folder(start: &Path) -> Result<PickOutcome, String> {
    let mut failures = Vec::new();

    match Command::new("zenity")
        .arg("--file-selection")
        .arg("--directory")
        .arg("--title=选择文件夹")
        .arg(format!("--filename={}/", start.display()))
        .output()
        .await
    {
        Ok(output) => return command_outcome("zenity", output),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            failures.push("zenity 未安装".to_string());
        }
        Err(error) => failures.push(format!("zenity 无法启动：{error}")),
    }

    match Command::new("kdialog")
        .arg("--getexistingdirectory")
        .arg(start)
        .arg("--title")
        .arg("选择文件夹")
        .output()
        .await
    {
        Ok(output) => return command_outcome("kdialog", output),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            failures.push("kdialog 未安装".to_string());
        }
        Err(error) => failures.push(format!("kdialog 无法启动：{error}")),
    }

    Err(failures.join("；"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn command_outcome(name: &str, output: std::process::Output) -> Result<PickOutcome, String> {
    if output.status.success() {
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if path.is_empty() {
            return Err(format!("{name} 未返回文件夹路径"));
        }
        return Ok(PickOutcome::Selected(PathBuf::from(path)));
    }
    let code = output.status.code().unwrap_or(-1);
    if code == 1 {
        return Ok(PickOutcome::Cancelled);
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if detail.is_empty() {
        format!("{name} 退出状态 {code}")
    } else {
        format!("{name}：{detail}")
    })
}

#[derive(serde::Deserialize)]
struct TimelineQuery {
    path: Option<PathBuf>,
    skip: Option<usize>,
    limit: Option<usize>,
    scope: Option<String>,
    branch: Option<String>,
    #[serde(rename = "firstParent")]
    first_parent: Option<String>,
}

type ApiError = (StatusCode, Json<Value>);

fn api_error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(json!({ "error": message.into() })))
}

fn git_output_error(status: std::process::ExitStatus, stderr: &[u8], fallback: &str) -> ApiError {
    let detail = String::from_utf8_lossy(stderr).trim().to_string();
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        if detail.is_empty() {
            format!("{fallback}（退出状态 {status}）")
        } else {
            format!("{fallback}：{detail}")
        },
    )
}

fn resolve_timeline_revision(path: &str, reference: Option<&str>) -> Result<String, ApiError> {
    let reference = reference
        .filter(|value| !value.is_empty())
        .unwrap_or("HEAD");
    if reference.starts_with('-')
        || reference
            .chars()
            .any(|character| character.is_control() || character == '\0')
    {
        return Err(api_error(StatusCode::BAD_REQUEST, "提交引用无效"));
    }
    let spec = format!("{reference}^{{commit}}");
    let output = git::run_git(
        std::path::Path::new(path),
        &["rev-parse", "--verify", "--quiet", &spec],
    )
    .map_err(|error| {
        api_error(
            git::git_error_status(&error),
            git::git_error_message(&error, "无法执行 git"),
        )
    })?;
    if !output.status.success() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "当前分支或提交引用不存在",
        ));
    }
    let revision = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if revision.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "无法解析提交引用"));
    }
    Ok(revision)
}

fn current_branch(path: &str) -> Option<String> {
    let output = git::run_git(
        std::path::Path::new(path),
        &["symbolic-ref", "--short", "-q", "HEAD"],
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!name.is_empty()).then_some(name)
}

fn parse_repeated_refs(raw: Option<&str>) -> Vec<String> {
    let mut refs: Vec<String> = raw
        .map(|raw| {
            form_urlencoded::parse(raw.as_bytes())
                .filter(|(key, _)| key == "ref")
                .map(|(_, value)| value.into_owned())
                .collect()
        })
        .unwrap_or_default();
    refs.retain(|value| !value.is_empty());
    refs.sort();
    refs.dedup();
    refs
}

struct TimelineSpec<'a> {
    scope: &'a str,
    first_parent: bool,
    skip: usize,
    limit: usize,
    revision: Option<&'a str>,
    refs: &'a [String],
    branch: Option<&'a str>,
}

fn timeline_decoration_args(scope: &str, refs: &[String], branch: Option<&str>) -> Vec<String> {
    let mut args = Vec::new();
    match scope {
        "custom" => {
            for item in refs {
                if item != "HEAD" {
                    args.push(format!("--decorate-refs={item}"));
                }
            }
        }
        "current" => {
            if let Some(branch) = branch {
                args.push(format!("--decorate-refs=refs/heads/{branch}"));
            }
        }
        "branches" => {
            args.push("--decorate-refs=refs/heads/*".to_string());
            args.push("--decorate-refs=refs/remotes/*".to_string());
            args.push("--decorate-refs-exclude=refs/remotes/*/HEAD".to_string());
        }
        _ => {}
    }
    args.push("--decorate-refs=HEAD".to_string());
    args
}

fn timeline_args(spec: TimelineSpec<'_>) -> Vec<String> {
    let mut args = vec![
        "log".to_string(),
        "--topo-order".to_string(),
        format!("--skip={}", spec.skip),
        format!("--max-count={}", spec.limit + 1),
        "--format=C%x1f%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%aI%x1f%cn%x1f%cI%x1f%D%x1f%B%x00"
            .to_string(),
        "--numstat".to_string(),
        "-z".to_string(),
        "-M".to_string(),
        "--no-ext-diff".to_string(),
        "--diff-merges=first-parent".to_string(),
        "--root".to_string(),
    ];
    if spec.first_parent {
        args.push("--first-parent".to_string());
    }
    if spec.scope != "all" {
        args.extend(timeline_decoration_args(spec.scope, spec.refs, spec.branch));
    }
    match spec.scope {
        "branches" => {
            args.push("--branches".to_string());
            args.push("--remotes".to_string());
        }
        "all" => args.push("--all".to_string()),
        "current" => {
            if let Some(revision) = spec.revision {
                args.push(revision.to_string());
            }
        }
        "custom" => args.extend(spec.refs.iter().cloned()),
        _ => {}
    }
    args
}

fn parse_timeline_records(stdout: &[u8]) -> Result<Vec<Value>, String> {
    // `git log --numstat -z` emits, per commit:
    //   C<field...>\0\0\n<added>\t<deleted>\t<path>\0...
    // Rename records continue with two extra NUL-delimited paths. Commit
    // headers are prefixed with `C\x1f`, which cannot collide with a numstat
    // record (those always start with a count or `-` before the first tab).
    let records: Vec<&[u8]> = stdout.split(|byte| *byte == 0).collect();
    let mut commits: Vec<(Value, git::CommitDiffStats)> = Vec::new();
    let mut index = 0;
    while index < records.len() {
        let raw = records[index];
        index += 1;
        let header = raw
            .strip_prefix(b"C\x1f")
            .or_else(|| raw.strip_prefix(b"\nC\x1f"));
        if let Some(header) = header {
            let text = String::from_utf8_lossy(header);
            let mut fields = text.splitn(10, '\x1f');
            let hash = fields.next().unwrap_or("").trim();
            if hash.is_empty() {
                return Err("Git 日志记录缺少提交哈希".to_string());
            }
            let unique_short = fields.next().unwrap_or("").trim();
            let parents: Vec<&str> = fields.next().unwrap_or("").split_whitespace().collect();
            let author = fields.next().unwrap_or("").trim();
            let email = fields.next().unwrap_or("").trim();
            let author_date = fields.next().unwrap_or("").trim();
            let committer = fields.next().unwrap_or("").trim();
            let committer_date = fields.next().unwrap_or("").trim();
            let decorations = fields.next().unwrap_or("");
            let message = fields
                .next()
                .ok_or_else(|| "Git 日志记录字段不足".to_string())?;
            let mut lines = message.lines();
            let subject = lines.next().unwrap_or("").trim();
            let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
            let meta = json!({
                "hash": hash,
                "short": if unique_short.is_empty() { &hash[..hash.len().min(7)] } else { unique_short },
                "parents": parents,
                "subject": subject,
                "body": body,
                "author": author,
                "email": email,
                "date": author_date,
                "authorDate": author_date,
                "committer": committer,
                "committerDate": committer_date,
                "refs": parse_refs(decorations),
            });
            commits.push((meta, git::CommitDiffStats::empty()));
            continue;
        }

        let record = raw.strip_prefix(b"\n").unwrap_or(raw);
        if record.is_empty() {
            continue;
        }
        let Some((_, stats)) = commits.last_mut() else {
            continue;
        };
        let text = String::from_utf8_lossy(record);
        let mut fields = text.splitn(3, '\t');
        let added = fields
            .next()
            .ok_or_else(|| "Git numstat 记录缺少插入数".to_string())?;
        let deleted = fields
            .next()
            .ok_or_else(|| "Git numstat 记录缺少删除数".to_string())?;
        let path = fields
            .next()
            .ok_or_else(|| "Git numstat 记录缺少路径".to_string())?;
        if path.is_empty() {
            // Rename/copy: consume the two extra NUL-delimited path records.
            if index + 2 > records.len() {
                return Err("Git numstat 重命名记录缺少路径字段".to_string());
            }
            index += 2;
        }
        let added = git::parse_numstat_count(added)?;
        let deleted = git::parse_numstat_count(deleted)?;
        stats.add_numstat(added, deleted)?;
    }

    let mut result = Vec::with_capacity(commits.len());
    for (mut meta, stats) in commits {
        meta["stats"] = json!(stats);
        result.push(meta);
    }
    Ok(result)
}

async fn git_timeline(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TimelineQuery>,
    RawQuery(raw_query): RawQuery,
) -> Result<Json<Value>, ApiError> {
    if !authorized(&headers, &state) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "配对码无效"));
    }
    let path = query
        .path
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "缺少仓库路径"))?;
    let path = dunce::canonicalize(path)
        .map_err(|_| api_error(StatusCode::NOT_FOUND, "目录不存在或无法访问"))?;
    let allowed_path = match state.endpoint {
        EndpointKind::Local => state.runtime.is_local_project_path(&path),
        EndpointKind::Lan | EndpointKind::Public => state.runtime.is_remote_project(&path),
    };
    if !allowed_path || !path.is_dir() {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能访问已授权或当前打开的项目目录",
        ));
    }
    let Some(path) = path.to_str() else {
        return Err(api_error(StatusCode::BAD_REQUEST, "仓库路径必须是 UTF-8"));
    };

    let skip = query.skip.unwrap_or(0).min(1_000_000);
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let first_parent = query
        .first_parent
        .as_deref()
        .is_some_and(|value| matches!(value, "1" | "true" | "yes" | "on"));
    let requested_refs = parse_repeated_refs(raw_query.as_deref());
    let mut scope = query.scope.as_deref().unwrap_or("current").to_string();
    if !requested_refs.is_empty() {
        scope = "custom".to_string();
    }
    if !matches!(scope.as_str(), "current" | "custom" | "branches" | "all") {
        return Err(api_error(StatusCode::BAD_REQUEST, "不支持的时间线范围"));
    }

    let mut refs = Vec::new();
    let mut ignored_refs = Vec::new();
    if scope == "custom" {
        if requested_refs.is_empty() {
            return Ok(Json(json!({
                "commits": [],
                "hasMore": false,
                "skip": skip,
                "limit": limit,
                "scope": scope,
                "refs": refs,
                "ignoredRefs": ignored_refs,
                "firstParent": first_parent,
            })));
        }
        let known = git::known_ref_names(std::path::Path::new(path));
        for item in &requested_refs {
            if item == "HEAD" || known.contains(item) {
                refs.push(item.clone());
            } else {
                ignored_refs.push(item.clone());
            }
        }
        if refs.is_empty() {
            return Ok(Json(json!({
                "commits": [],
                "hasMore": false,
                "skip": skip,
                "limit": limit,
                "scope": scope,
                "refs": refs,
                "ignoredRefs": ignored_refs,
                "firstParent": first_parent,
            })));
        }
    }

    let revision = if scope == "current" {
        Some(resolve_timeline_revision(path, query.branch.as_deref())?)
    } else {
        None
    };
    let branch = if scope == "current" {
        current_branch(path)
    } else {
        None
    };
    let args = timeline_args(TimelineSpec {
        scope: &scope,
        first_parent,
        skip,
        limit,
        revision: revision.as_deref(),
        refs: &refs,
        branch: branch.as_deref(),
    });
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = git::run_git(std::path::Path::new(path), &arg_refs).map_err(|error| {
        api_error(
            git::git_error_status(&error),
            git::git_error_message(&error, "无法执行 git log"),
        )
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        if stderr.contains("does not have any commits yet")
            || stderr.contains("bad default revision")
            || stderr.contains("unknown revision")
            || stderr.contains("bad revision")
        {
            return Ok(Json(json!({
                "commits": [],
                "hasMore": false,
                "skip": skip,
                "limit": limit,
                "scope": scope,
                "refs": refs,
                "ignoredRefs": ignored_refs,
                "firstParent": first_parent,
            })));
        }
        return Err(git_output_error(
            output.status,
            &output.stderr,
            "无法读取提交历史",
        ));
    }

    let mut commits = parse_timeline_records(&output.stdout)
        .map_err(|message| api_error(StatusCode::INTERNAL_SERVER_ERROR, message))?;
    let has_more = commits.len() > limit;
    commits.truncate(limit);
    Ok(Json(json!({
        "commits": commits,
        "hasMore": has_more,
        "skip": skip,
        "limit": limit,
        "scope": scope,
        "refs": refs,
        "ignoredRefs": ignored_refs,
        "firstParent": first_parent,
    })))
}

fn parse_refs(raw: &str) -> Vec<Value> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(", ")
        .filter_map(|item| {
            let item = item.trim();
            if item.is_empty() || item.ends_with("/HEAD") {
                return None;
            }
            let (kind, name) = if let Some(name) = item.strip_prefix("HEAD -> ") {
                ("head", name.strip_prefix("refs/heads/").unwrap_or(name))
            } else if item == "HEAD" {
                ("head", "HEAD")
            } else if let Some(name) = item.strip_prefix("tag: ") {
                ("tag", name.strip_prefix("refs/tags/").unwrap_or(name))
            } else if let Some(name) = item.strip_prefix("refs/heads/") {
                ("branch", name)
            } else if let Some(name) = item.strip_prefix("refs/remotes/") {
                ("remote", name)
            } else if item.contains('/') {
                ("remote", item)
            } else {
                ("branch", item)
            };
            Some(json!({ "kind": kind, "name": name }))
        })
        .collect()
}

#[derive(serde::Deserialize)]
struct CommitQuery {
    path: Option<PathBuf>,
    hash: Option<String>,
}

async fn git_commit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CommitQuery>,
) -> Result<Json<Value>, ApiError> {
    if !authorized(&headers, &state) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "令牌无效"));
    }
    let path = query
        .path
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "缺少项目路径"))?;
    let path = dunce::canonicalize(path)
        .map_err(|_| api_error(StatusCode::BAD_REQUEST, "项目路径无效"))?;
    let allowed_path = match state.endpoint {
        EndpointKind::Local => state.runtime.is_local_project_path(&path),
        EndpointKind::Lan | EndpointKind::Public => state.runtime.is_remote_project(&path),
    };
    if !allowed_path || !path.is_dir() {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "只能读取已授权或当前打开项目中的提交",
        ));
    }
    let Some(path) = path.to_str() else {
        return Err(api_error(StatusCode::BAD_REQUEST, "项目路径必须是 UTF-8"));
    };
    let hash = query
        .hash
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "缺少提交哈希"))?;
    if !git::is_valid_commit_hash(&hash) {
        return Err(api_error(StatusCode::BAD_REQUEST, "提交哈希无效"));
    }

    let meta = git::run_git(
        std::path::Path::new(path),
        &[
            "show",
            "-s",
            "--date=iso-strict",
            "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%aI%x1f%cn%x1f%cI%x1f%s%x1f%b",
            &hash,
        ],
    )
    .map_err(|error| {
        api_error(
            git::git_error_status(&error),
            git::git_error_message(&error, "无法读取提交信息"),
        )
    })?;
    if !meta.status.success() {
        return Err(api_error(StatusCode::NOT_FOUND, "提交不存在"));
    }
    let meta_text = String::from_utf8_lossy(&meta.stdout);
    let mut fields = meta_text.splitn(10, '\x1f');
    let full_hash = fields.next().unwrap_or("").trim().to_string();
    let short = fields.next().unwrap_or("").trim().to_string();
    let parents: Vec<String> = fields
        .next()
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let author = fields.next().unwrap_or("").trim().to_string();
    let email = fields.next().unwrap_or("").trim().to_string();
    let author_date = fields.next().unwrap_or("").trim().to_string();
    let committer = fields.next().unwrap_or("").trim().to_string();
    let committer_date = fields.next().unwrap_or("").trim().to_string();
    let subject = fields.next().unwrap_or("").trim().to_string();
    let body = fields.next().unwrap_or("").trim().to_string();

    // 合并提交按第一父提交展示变更，与 VS Code Source Control Graph 保持一致。
    // 用 `-z` 读取重命名信息，避免路径含空格或特殊字符时解析错位。
    let first_parent = parents.first();
    let numstat = match first_parent {
        Some(parent) => git::run_git(
            std::path::Path::new(path),
            &["diff", "--numstat", "-z", "-M", parent, &hash, "--"],
        ),
        None => git::run_git(
            std::path::Path::new(path),
            &["show", "--format=", "--numstat", "-z", "-M", &hash, "--"],
        ),
    }
    .map_err(|error| {
        api_error(
            git::git_error_status(&error),
            git::git_error_message(&error, "无法读取提交文件统计"),
        )
    })?;
    let name_status = match first_parent {
        Some(parent) => git::run_git(
            std::path::Path::new(path),
            &["diff", "--name-status", "-z", "-M", parent, &hash, "--"],
        ),
        None => git::run_git(
            std::path::Path::new(path),
            &[
                "show",
                "--format=",
                "--name-status",
                "-z",
                "-M",
                &hash,
                "--",
            ],
        ),
    }
    .map_err(|error| {
        api_error(
            git::git_error_status(&error),
            git::git_error_message(&error, "无法读取提交文件列表"),
        )
    })?;
    if !numstat.status.success() || !name_status.status.success() {
        return Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "无法解析提交文件列表",
        ));
    }
    let mut stats: Vec<(String, String, String)> = Vec::new();
    let mut stat_records = numstat
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    while let Some(record) = stat_records.next() {
        let text = String::from_utf8_lossy(record);
        let mut parts = text.splitn(3, '\t');
        let Some(added) = parts.next() else { continue };
        let Some(deleted) = parts.next() else {
            continue;
        };
        let Some(first_path) = parts.next() else {
            continue;
        };
        if first_path.is_empty() {
            // 重命名：`added\tdeleted\t\0old\0new`
            let old_path = stat_records
                .next()
                .map(|value| String::from_utf8_lossy(value).to_string())
                .unwrap_or_default();
            let new_path = stat_records
                .next()
                .map(|value| String::from_utf8_lossy(value).to_string())
                .unwrap_or_default();
            stats.push((added.to_string(), deleted.to_string(), new_path));
            if !old_path.is_empty() {
                stats.push((added.to_string(), deleted.to_string(), old_path));
            }
        } else {
            stats.push((
                added.to_string(),
                deleted.to_string(),
                first_path.to_string(),
            ));
        }
    }

    let mut files: Vec<Value> = Vec::new();
    let mut status_records = name_status
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    while let Some(status_record) = status_records.next() {
        let status_text = String::from_utf8_lossy(status_record).to_string();
        let kind = status_text.chars().next().unwrap_or('M');
        if kind == 'R' || kind == 'C' {
            let old_path = status_records
                .next()
                .map(|value| String::from_utf8_lossy(value).to_string())
                .unwrap_or_default();
            let new_path = status_records
                .next()
                .map(|value| String::from_utf8_lossy(value).to_string())
                .unwrap_or_default();
            let (added, deleted) = stats
                .iter()
                .find(|(_, _, path)| *path == new_path)
                .or_else(|| stats.iter().find(|(_, _, path)| *path == old_path))
                .map(|(added, deleted, _)| (added.clone(), deleted.clone()))
                .unwrap_or_default();
            files.push(json!({
                "path": new_path,
                "oldPath": old_path,
                "status": kind.to_string(),
                "label": if kind == 'R' { "重命名" } else { "新增" },
                "added": added,
                "deleted": deleted,
            }));
        } else {
            let file = status_records
                .next()
                .map(|value| String::from_utf8_lossy(value).to_string())
                .unwrap_or_default();
            let (added, deleted) = stats
                .iter()
                .find(|(_, _, path)| *path == file)
                .map(|(added, deleted, _)| (added.clone(), deleted.clone()))
                .unwrap_or_default();
            let label = match kind {
                'A' => "新增",
                'D' => "删除",
                'M' => "修改",
                'T' => "类型变更",
                _ => "修改",
            };
            files.push(json!({
                "path": file,
                "oldPath": null,
                "status": kind.to_string(),
                "label": label,
                "added": added,
                "deleted": deleted,
            }));
        }
    }

    Ok(Json(json!({
        "hash": full_hash,
        "short": if short.is_empty() { &full_hash[..full_hash.len().min(7)] } else { &short },
        "parents": parents,
        "subject": subject,
        "body": body,
        "author": author,
        "email": email,
        "date": author_date,
        "authorDate": author_date,
        "committer": committer,
        "committerDate": committer_date,
        "files": files,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{LAN_PORT, PUBLIC_PORT};
    use tower::ServiceExt;

    struct TestContext {
        state: AppState,
        local_token: String,
        remote_token: String,
    }

    fn test_context(endpoint: EndpointKind) -> TestContext {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let home = dunce::canonicalize(std::env::temp_dir()).unwrap();
        let shell = crate::platform::shell::resolve_shells(None)
            .selected
            .expect("the test host must provide a shell");
        let config = std::env::temp_dir().join(format!(
            "myserver-main-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let tls = Arc::new(TlsMaterial::load_or_create(&config, &[], None).unwrap());
        let pairing = PairingManager::new("12345".into());
        let local_token = pairing
            .issue_token_for(ClientRole::Local, EndpointKind::Local)
            .unwrap();
        let remote_token = pairing
            .issue_token_for(ClientRole::Remote, endpoint)
            .unwrap();
        let runtime = Arc::new(Runtime::new(RuntimeConfig {
            relay_token: Some("test-only-relay-token-not-for-deployment".into()),
            pairing,
            sessions: Arc::new(SessionManager::new(ShellSpec {
                program: shell.program.to_string_lossy().into_owned(),
                home: home.clone(),
            })),
            home,
            config_dir: config,
            tls: Some(tls),
            local_transport: Transport::Http,
            lan_transport: Transport::Https,
            local_port: 3000,
            dev_port: 8888,
            web_root: PathBuf::from("frontend/dist"),
        }));
        TestContext {
            state: AppState { runtime, endpoint },
            local_token,
            remote_token,
        }
    }

    fn public_context() -> TestContext {
        let context = test_context(EndpointKind::Public);
        context
            .state
            .public
            .update_config(PublicAccessConfig {
                address: "remote.example".into(),
                enabled: true,
            })
            .unwrap();
        context.state.public.set_enabled(true);
        context
    }

    fn reserve_tcp_port() -> u16 {
        let listener = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        listener.local_addr().unwrap().port()
    }

    fn test_state() -> AppState {
        test_context(EndpointKind::Local).state
    }

    fn host_for(endpoint: EndpointKind) -> String {
        match endpoint {
            EndpointKind::Local => "127.0.0.1:3000".to_string(),
            EndpointKind::Lan => "192.168.1.2:3443".to_string(),
            EndpointKind::Public => format!("remote.example:{}", PUBLIC_PORT),
        }
    }

    fn api_request(path: &str, method: axum::http::Method, token: Option<&str>) -> Request<Body> {
        api_request_for(EndpointKind::Local, path, method, token)
    }

    fn api_request_for(
        endpoint: EndpointKind,
        path: &str,
        method: axum::http::Method,
        token: Option<&str>,
    ) -> Request<Body> {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", host_for(endpoint));
        if endpoint == EndpointKind::Public {
            builder = builder.header("origin", format!("https://remote.example:{PUBLIC_PORT}"));
        }
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        let mut request = builder.body(Body::empty()).unwrap();
        if endpoint == EndpointKind::Public {
            request.extensions_mut().insert(ConnectInfo(
                "198.51.100.20:50000".parse::<SocketAddr>().unwrap(),
            ));
        }
        request
    }

    fn api_json_request_for(
        endpoint: EndpointKind,
        path: &str,
        method: axum::http::Method,
        token: Option<&str>,
        body: Value,
    ) -> Request<Body> {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", host_for(endpoint))
            .header("content-type", "application/json");
        if endpoint == EndpointKind::Public {
            builder = builder.header("origin", format!("https://remote.example:{PUBLIC_PORT}"));
        }
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        let mut request = builder.body(Body::from(body.to_string())).unwrap();
        if endpoint == EndpointKind::Public {
            request.extensions_mut().insert(ConnectInfo(
                "198.51.100.20:50000".parse::<SocketAddr>().unwrap(),
            ));
        }
        request
    }

    fn public_request_with(
        path: &str,
        method: axum::http::Method,
        token: Option<&str>,
        host: Option<&str>,
        origin: Option<&str>,
        peer: &str,
    ) -> Request<Body> {
        let mut builder = Request::builder().method(method).uri(path);
        if let Some(host) = host {
            builder = builder.header("host", host);
        }
        if let Some(origin) = origin {
            builder = builder.header("origin", origin);
        }
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        let mut request = builder.body(Body::empty()).unwrap();
        request.extensions_mut().insert(ConnectInfo(
            format!("{peer}:50000").parse::<SocketAddr>().unwrap(),
        ));
        request
    }

    fn public_tls_request(host: &str, port: u16, path: &str) -> String {
        format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n")
    }

    #[allow(deprecated)]
    async fn connect_public_tls(
        state: &AppState,
        port: u16,
        host: &str,
    ) -> tokio_rustls::client::TlsStream<tokio::net::TcpStream> {
        let material = state.tls.as_ref().expect("test TLS material");
        let mut roots = rustls::RootCertStore::empty();
        for certificate in
            rustls_pemfile::certs(&mut std::io::Cursor::new(material.ca_pem.as_bytes()))
        {
            roots.add(certificate.unwrap()).unwrap();
        }
        let config = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let tcp = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        let server_name = rustls::pki_types::ServerName::try_from(host.to_string()).unwrap();
        connector.connect(server_name, tcp).await.unwrap()
    }

    fn public_websocket_request(port: u16, path: &str) -> Request<()> {
        Request::builder()
            .uri(format!("wss://remote.example:{port}{path}"))
            .header("host", format!("remote.example:{port}"))
            .header("origin", format!("https://remote.example:{port}"))
            .header("connection", "Upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(())
            .unwrap()
    }

    fn public_pair_request(
        peer: &str,
        real_ip: Option<&str>,
        forwarded_for: &str,
        code: &str,
    ) -> Request<Body> {
        let mut request = Request::builder()
            .method(axum::http::Method::POST)
            .uri("/api/pair")
            .header("host", format!("remote.example:{PUBLIC_PORT}"))
            .header("origin", format!("https://remote.example:{PUBLIC_PORT}"))
            .header("content-type", "application/json")
            .header("x-forwarded-for", forwarded_for)
            .body(Body::from(json!({ "code": code }).to_string()))
            .unwrap();
        if let Some(real_ip) = real_ip {
            request
                .headers_mut()
                .insert("x-real-ip", real_ip.parse().unwrap());
        }
        request.extensions_mut().insert(ConnectInfo(
            format!("{peer}:50000").parse::<SocketAddr>().unwrap(),
        ));
        request
    }

    #[tokio::test]
    async fn every_sensitive_api_rejects_missing_or_invalid_token() {
        let context = test_context(EndpointKind::Local);
        let app = build_router(context.state);
        let routes = [
            ("/api/remote/info", axum::http::Method::GET),
            ("/api/remote/sessions", axum::http::Method::GET),
            ("/api/remote/settings", axum::http::Method::GET),
            ("/api/local/sessions/name", axum::http::Method::POST),
            ("/api/local/sessions/end", axum::http::Method::POST),
            ("/api/pick-folder", axum::http::Method::POST),
            ("/api/git", axum::http::Method::GET),
            ("/api/git/diff", axum::http::Method::GET),
            ("/api/commit/file", axum::http::Method::GET),
            ("/api/timeline", axum::http::Method::GET),
            ("/api/head", axum::http::Method::GET),
            ("/api/commit", axum::http::Method::GET),
        ];
        for (path, method) in routes {
            for token in [None, Some("invalid-token")] {
                let response = app
                    .clone()
                    .oneshot(api_request(path, method.clone(), token))
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
            }
        }
    }

    #[tokio::test]
    async fn public_endpoint_is_closed_by_default() {
        let context = test_context(EndpointKind::Public);
        assert!(!context.state.public.is_enabled());
        let response = build_router(context.state)
            .oneshot(api_request_for(
                EndpointKind::Public,
                "/api/pair/info",
                axum::http::Method::GET,
                None,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn public_configuration_persists_address_and_enabled_and_loads_legacy_proxy_settings() {
        let context = test_context(EndpointKind::Local);
        let config = PublicAccessConfig {
            address: "remote.example".into(),
            enabled: true,
        };
        let serialized = serde_json::to_value(&SavedSettings {
            lan_enabled: true,
            public_access: config.clone(),
            ..SavedSettings::default()
        })
        .unwrap();
        assert_eq!(serialized["publicAccess"]["address"], "remote.example");
        assert_eq!(serialized["publicAccess"]["enabled"], true);
        assert!(
            serialized["publicAccess"]
                .get("trustedProxyPeers")
                .is_none()
        );
        save_settings(
            &context.state.config_dir,
            &SavedSettings {
                lan_enabled: true,
                public_access: config.clone(),
                ..SavedSettings::default()
            },
        )
        .unwrap();
        let restored = load_settings(&context.state.config_dir);
        assert_eq!(restored.public_access, config);

        let legacy: SavedSettings = serde_json::from_value(json!({
            "lanEnabled": true,
            "publicAccess": {
                "origin": "https://legacy.example:3397",
                "trustedProxyPeers": ["127.0.0.1/32"],
                "trustedProxyHops": 2
            }
        }))
        .unwrap();
        assert_eq!(legacy.public_access.address, "https://legacy.example:3397");
        assert!(!legacy.public_access.enabled);
        assert_eq!(
            legacy
                .public_access
                .validate(PUBLIC_PORT)
                .unwrap()
                .address(),
            "legacy.example"
        );
    }

    #[test]
    fn relay_connector_uses_the_configured_public_origin_and_supports_test_override() {
        let ip = PublicAccessConfig {
            address: "159.75.109.124".into(),
            enabled: true,
        }
        .validate(PUBLIC_PORT)
        .unwrap();
        assert_eq!(
            relay_tunnel_url_with_override(&ip, None).unwrap(),
            "wss://159.75.109.124:3397/__myserver/remote-tunnel"
        );
        assert_eq!(
            relay_tunnel_url_with_override(
                &ip,
                Some("ws://127.0.0.1:3397/__myserver/remote-tunnel")
            )
            .unwrap(),
            "ws://127.0.0.1:3397/__myserver/remote-tunnel"
        );
        assert!(relay_tunnel_url_with_override(&ip, Some("http://127.0.0.1:3397")).is_err());
        assert!(
            relay_tunnel_url_with_override(&ip, Some("wss://127.0.0.1:3397/__myserver/tunnel"))
                .is_err()
        );
        assert!(
            relay_tunnel_url_with_override(
                &ip,
                Some("ws://159.75.109.124:3397/__myserver/remote-tunnel")
            )
            .is_err()
        );

        let domain = PublicAccessConfig {
            address: "remote.example".into(),
            enabled: true,
        }
        .validate(PUBLIC_PORT)
        .unwrap();
        assert_eq!(
            relay_tunnel_url_with_override(&domain, None).unwrap(),
            "wss://remote.example/__myserver/remote-tunnel"
        );
    }

    #[tokio::test]
    async fn public_endpoint_checks_exact_host_origin_and_direct_peer() {
        let context = public_context();
        let app = build_router(context.state.clone());
        for (host, origin) in [
            ("remote.example:3397", "https://remote.example:3397"),
            ("remote.example", "https://remote.example"),
            ("remote.example:443", "https://remote.example:443"),
        ] {
            let accepted = app
                .clone()
                .oneshot(public_request_with(
                    "/api/pair/info",
                    axum::http::Method::GET,
                    None,
                    Some(host),
                    Some(origin),
                    "203.0.113.20",
                ))
                .await
                .unwrap();
            assert_eq!(accepted.status(), StatusCode::OK, "{host} {origin}");
        }

        let mut mismatched_authority = Request::builder()
            .uri("https://remote.example:3398/api/pair/info")
            .header("host", "remote.example:3397")
            .header("origin", "https://remote.example:3397")
            .body(Body::empty())
            .unwrap();
        mismatched_authority.extensions_mut().insert(ConnectInfo(
            "203.0.113.20:50000".parse::<SocketAddr>().unwrap(),
        ));
        let response = app.clone().oneshot(mismatched_authority).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let mut authority_only = Request::builder()
            .uri("https://remote.example:3397/api/pair/info")
            .header("origin", "https://remote.example:3397")
            .body(Body::empty())
            .unwrap();
        authority_only.extensions_mut().insert(ConnectInfo(
            "203.0.113.20:50000".parse::<SocketAddr>().unwrap(),
        ));
        let response = app.clone().oneshot(authority_only).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        for (host, origin) in [
            (
                Some("attacker.example:3397"),
                Some("https://remote.example:3397"),
            ),
            (
                Some("remote.example:3398"),
                Some("https://remote.example:3397"),
            ),
            (Some("remote.example"), Some("https://remote.example:3397")),
            (
                Some("remote.example:3397"),
                Some("http://remote.example:3397"),
            ),
            (
                Some("remote.example:3397"),
                Some("https://attacker.example:3397"),
            ),
            (
                Some("remote.example:3397"),
                Some("https://remote.example:3398"),
            ),
            (Some("remote.example:3397"), Some("https://remote.example")),
            (Some("remote.example"), Some("https://remote.example:3397")),
            (
                Some("remote.example:443"),
                Some("https://remote.example:3397"),
            ),
            (Some("remote.example:3397"), Some("https://remote.example/")),
            (Some("remote.example:3397"), Some("null")),
            (Some("remote.example:3397"), Some("")),
        ] {
            let response = app
                .clone()
                .oneshot(public_request_with(
                    "/api/pair/info",
                    axum::http::Method::GET,
                    None,
                    host,
                    origin,
                    "203.0.113.20",
                ))
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "{host:?} {origin:?}"
            );
        }

        let missing_origin = app
            .clone()
            .oneshot(public_request_with(
                "/api/pair",
                axum::http::Method::POST,
                None,
                Some("remote.example:3397"),
                None,
                "203.0.113.20",
            ))
            .await
            .unwrap();
        assert_eq!(missing_origin.status(), StatusCode::FORBIDDEN);

        let mut spoofed_forwarded = Request::builder()
            .uri("/api/pair/info")
            .header("host", "remote.example:3397")
            .header("origin", "https://remote.example:3397")
            .header("x-forwarded-for", "8.8.8.8")
            .header("x-forwarded-proto", "http")
            .body(Body::empty())
            .unwrap();
        spoofed_forwarded.extensions_mut().insert(ConnectInfo(
            "203.0.113.20:50000".parse::<SocketAddr>().unwrap(),
        ));
        let response = app.oneshot(spoofed_forwarded).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn public_endpoint_enforces_remote_routes_and_token_scope() {
        let context = public_context();
        context.state.replace_open_projects(vec![OpenProject {
            path: context.state.home.clone(),
            name: "临时目录".into(),
            active: true,
        }]);
        let lan_token = context
            .state
            .pairing
            .issue_token_for(ClientRole::Remote, EndpointKind::Lan)
            .unwrap();
        let app = build_router(context.state.clone());

        let sessions = app
            .clone()
            .oneshot(api_request_for(
                EndpointKind::Public,
                "/api/remote/sessions",
                axum::http::Method::GET,
                Some(&context.remote_token),
            ))
            .await
            .unwrap();
        assert_eq!(sessions.status(), StatusCode::OK);

        for token in [&context.local_token, &lan_token] {
            let response = app
                .clone()
                .oneshot(api_request_for(
                    EndpointKind::Public,
                    "/api/remote/sessions",
                    axum::http::Method::GET,
                    Some(token),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }

        for (path, method) in [
            ("/api/remote/info", axum::http::Method::GET),
            ("/api/remote/settings", axum::http::Method::GET),
            ("/api/remote/settings", axum::http::Method::PUT),
            ("/api/local/session", axum::http::Method::POST),
            ("/api/local/projects", axum::http::Method::POST),
            ("/api/local/sessions/name", axum::http::Method::POST),
            ("/api/local/sessions/end", axum::http::Method::POST),
            ("/api/pick-folder", axum::http::Method::POST),
            ("/api/public/access", axum::http::Method::GET),
            ("/api/public/access/challenge", axum::http::Method::POST),
        ] {
            let response = app
                .clone()
                .oneshot(api_request_for(
                    EndpointKind::Public,
                    path,
                    method,
                    Some(&context.remote_token),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
        }

        for path in ["/", "/index.html"] {
            let response = app
                .clone()
                .oneshot(api_request_for(
                    EndpointKind::Public,
                    path,
                    axum::http::Method::GET,
                    Some(&context.remote_token),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
        for path in ["/ca.crt", "/fonts/JetBrainsMonoNerdSymbols.woff2"] {
            let response = app
                .clone()
                .oneshot(api_request_for(
                    EndpointKind::Public,
                    path,
                    axum::http::Method::GET,
                    Some(&context.remote_token),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
        }

        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("path", &context.state.home.to_string_lossy())
            .finish();
        let git = app
            .oneshot(api_request_for(
                EndpointKind::Public,
                &format!("/api/git?{query}"),
                axum::http::Method::GET,
                Some(&context.remote_token),
            ))
            .await
            .unwrap();
        assert_ne!(git.status(), StatusCode::FORBIDDEN);
        assert_ne!(git.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn public_static_allowlist_contains_remote_assets_only() {
        assert!(public_static_route_allowed(
            "/remote",
            &axum::http::Method::GET
        ));
        assert!(public_static_route_allowed(
            "/assets/index.js",
            &axum::http::Method::GET
        ));
        assert!(public_static_route_allowed(
            "/favicon.svg",
            &axum::http::Method::HEAD
        ));
        assert!(!public_static_route_allowed("/", &axum::http::Method::GET));
        assert!(public_static_route_allowed(
            "/ca.crt",
            &axum::http::Method::GET
        ));
        assert!(public_static_route_allowed(
            "/fonts/JetBrainsMonoNerdSymbols.woff2",
            &axum::http::Method::GET
        ));
        assert!(!public_static_route_allowed(
            "/index.html",
            &axum::http::Method::GET
        ));
        assert!(!public_static_route_allowed(
            "/remote",
            &axum::http::Method::POST
        ));
    }

    #[tokio::test]
    async fn public_pairing_consumes_the_challenge_and_issues_a_scoped_token() {
        let context = public_context();
        let code = context
            .state
            .pairing
            .create_public_challenge()
            .unwrap()
            .code;
        let app = build_router(context.state.clone());
        let response = app
            .clone()
            .oneshot(api_json_request_for(
                EndpointKind::Public,
                "/api/pair",
                axum::http::Method::POST,
                None,
                json!({ "code": &code }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        let token = value["token"].as_str().unwrap();
        assert_eq!(token.len(), 64);
        assert_eq!(
            context
                .state
                .pairing
                .authorize_for(token, EndpointKind::Public),
            Some(ClientRole::Remote)
        );
        assert_eq!(
            context
                .state
                .pairing
                .authorize_for(token, EndpointKind::Lan),
            None
        );

        let repeated = app
            .oneshot(api_json_request_for(
                EndpointKind::Public,
                "/api/pair",
                axum::http::Method::POST,
                None,
                json!({ "code": &code }),
            ))
            .await
            .unwrap();
        assert_eq!(repeated.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn disabling_public_access_revokes_only_public_tokens_and_notifies_connections() {
        let context = public_context();
        context.state.lan.set_enabled(true);
        let lan_token = context
            .state
            .pairing
            .issue_token_for(ClientRole::Remote, EndpointKind::Lan)
            .unwrap();
        context.state.pairing.create_public_challenge().unwrap();
        let mut public_watch = context.state.public.subscribe();
        let local_state = AppState {
            runtime: Arc::clone(&context.state.runtime),
            endpoint: EndpointKind::Local,
        };
        let response = build_router(local_state)
            .oneshot(api_json_request_for(
                EndpointKind::Local,
                "/api/public/access",
                axum::http::Method::PUT,
                Some(&context.local_token),
                json!({
                    "enabled": false,
                    "address": "remote.example",
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!context.state.public.is_enabled());
        assert!(context.state.lan.is_enabled());
        assert_eq!(
            context
                .state
                .pairing
                .authorize_for(&context.remote_token, EndpointKind::Public),
            None
        );
        assert_eq!(
            context
                .state
                .pairing
                .authorize_for(&lan_token, EndpointKind::Lan),
            Some(ClientRole::Remote)
        );
        assert!(context.state.pairing.public_challenge_status().is_none());
        public_watch.changed().await.unwrap();
        assert!(!*public_watch.borrow());
    }

    #[tokio::test]
    async fn local_public_settings_expose_the_temporary_pairing_code() {
        let context = test_context(EndpointKind::Local);
        let port = reserve_tcp_port();
        context.state.public.set_port(port);
        let app = build_router(context.state.clone());
        let response = app
            .clone()
            .oneshot(api_json_request_for(
                EndpointKind::Local,
                "/api/public/access",
                axum::http::Method::PUT,
                Some(&context.local_token),
                json!({
                    "enabled": true,
                    "address": "remote.example",
                    "trustedProxyPeers": ["127.0.0.1/32"],
                    "trustedProxyHops": 99,
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["enabled"], true);
        assert_eq!(value["address"], "remote.example");
        assert_eq!(value["connected"], false);
        assert_eq!(value["pairingChallenge"].as_str().unwrap().len(), 12);
        assert_eq!(value["challengeExpiresInSeconds"], 300);
        for removed in [
            "origin",
            "trustedProxyPeers",
            "trustedProxyHops",
            "upstream",
        ] {
            assert!(value.get(removed).is_none(), "{removed}");
        }
        let saved = load_settings(&context.state.config_dir);
        assert_eq!(
            saved.public_access,
            PublicAccessConfig {
                address: "remote.example".into(),
                enabled: true,
            }
        );

        let response = app
            .oneshot(api_json_request_for(
                EndpointKind::Local,
                "/api/public/access",
                axum::http::Method::PUT,
                Some(&context.local_token),
                json!({ "enabled": false, "address": "remote.example" }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            value,
            json!({ "enabled": false, "connected": false, "address": "remote.example" })
        );
        let saved = load_settings(&context.state.config_dir);
        assert!(!saved.public_access.enabled);
    }

    #[tokio::test]
    async fn public_direct_tls_listener_serves_remote_and_ca_and_closes_on_disable() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let context = test_context(EndpointKind::Public);
        let port = reserve_tcp_port();
        context.state.public.set_port(port);
        let config = PublicAccessConfig {
            address: "remote.example".into(),
            enabled: true,
        };
        configure_public_access_direct(&context.state.runtime, config.clone(), true, false)
            .await
            .unwrap();
        assert!(context.state.public.is_enabled());
        assert_eq!(
            context.state.public.saved_config().address,
            "remote.example"
        );
        assert_eq!(context.state.public.port(), port);

        assert!(
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .is_ok()
        );
        let mut tls = connect_public_tls(&context.state, port, "remote.example").await;
        tls.write_all(public_tls_request("remote.example", port, "/remote").as_bytes())
            .await
            .unwrap();
        let mut response = Vec::new();
        tls.read_to_end(&mut response).await.unwrap();
        let response = String::from_utf8(response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"));
        assert!(response.contains("<div id=\"app\"></div>"));

        let mut tls = connect_public_tls(&context.state, port, "remote.example").await;
        tls.write_all(public_tls_request("remote.example", port, "/ca.crt").as_bytes())
            .await
            .unwrap();
        let mut ca_response = Vec::new();
        tls.read_to_end(&mut ca_response).await.unwrap();
        let ca_response = String::from_utf8(ca_response).unwrap();
        assert!(ca_response.starts_with("HTTP/1.1 200"));
        assert!(ca_response.contains("-----BEGIN CERTIFICATE-----"));

        let challenge = context.state.pairing.public_challenge_status().unwrap();
        let public_token = context
            .state
            .pairing
            .verify_public_challenge(&challenge.code, "198.51.100.20".parse().unwrap())
            .unwrap();
        let lan_token = context
            .state
            .pairing
            .issue_token_for(ClientRole::Remote, EndpointKind::Lan)
            .unwrap();
        let mut public_watch = context.state.public.subscribe();

        configure_public_access_direct(&context.state.runtime, config, false, false)
            .await
            .unwrap();
        assert!(!context.state.public.is_enabled());
        let slot = context.state.public.slot().await;
        assert!(slot.handle.is_none());
        assert!(slot.task.is_none());
        drop(slot);
        assert_eq!(
            context
                .state
                .pairing
                .authorize_for(&public_token, EndpointKind::Public),
            None
        );
        assert_eq!(
            context
                .state
                .pairing
                .authorize_for(&lan_token, EndpointKind::Lan),
            Some(ClientRole::Remote)
        );
        assert!(context.state.pairing.public_challenge_status().is_none());
        assert!(
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .is_err()
        );
        public_watch.changed().await.unwrap();
        assert!(!*public_watch.borrow());
    }

    #[tokio::test]
    async fn public_listener_reports_port_conflicts_and_keeps_credentials_revoked() {
        let context = test_context(EndpointKind::Public);
        let port = reserve_tcp_port();
        context.state.public.set_port(port);
        let occupied = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).unwrap();
        let token = context
            .state
            .pairing
            .issue_token_for(ClientRole::Remote, EndpointKind::Public)
            .unwrap();
        context.state.public.set_enabled(true);
        let config = PublicAccessConfig {
            address: "remote.example".into(),
            enabled: true,
        };
        let error = configure_public_access_direct(&context.state.runtime, config, true, false)
            .await
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains(&port.to_string()), "{message}");
        assert!(message.contains("占用"), "{message}");
        assert!(!context.state.public.is_enabled());
        assert!(
            context
                .state
                .pairing
                .authorize_for(&token, EndpointKind::Public)
                .is_none()
        );
        assert!(context.state.pairing.public_challenge_status().is_none());
        let slot = context.state.public.slot().await;
        assert!(slot.handle.is_none());
        assert!(slot.task.is_none());
        drop(occupied);
    }

    #[tokio::test]
    async fn public_address_change_restarts_tls_and_revokes_old_credentials() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let context = test_context(EndpointKind::Public);
        let port = reserve_tcp_port();
        context.state.public.set_port(port);
        let first = PublicAccessConfig {
            address: "remote.example".into(),
            enabled: true,
        };
        configure_public_access_direct(&context.state.runtime, first, true, false)
            .await
            .unwrap();
        let old_challenge = context
            .state
            .pairing
            .public_challenge_status()
            .unwrap()
            .code;
        let old_token = context
            .state
            .pairing
            .verify_public_challenge(&old_challenge, "198.51.100.20".parse().unwrap())
            .unwrap();

        let second = PublicAccessConfig {
            address: "203.0.113.8".into(),
            enabled: true,
        };
        configure_public_access_direct(&context.state.runtime, second, true, false)
            .await
            .unwrap();
        assert!(context.state.public.is_enabled());
        assert_eq!(
            context.state.public.validated_config().unwrap().address(),
            "203.0.113.8"
        );
        assert!(
            context
                .state
                .pairing
                .authorize_for(&old_token, EndpointKind::Public)
                .is_none()
        );
        assert!(context.state.pairing.public_challenge_status().is_some());

        let mut tls = connect_public_tls(&context.state, port, "203.0.113.8").await;
        tls.write_all(public_tls_request("203.0.113.8", port, "/remote").as_bytes())
            .await
            .unwrap();
        let mut response = Vec::new();
        tls.read_to_end(&mut response).await.unwrap();
        assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 200"));

        stop_public_server_for_shutdown(&context.state.runtime).await;
    }

    #[tokio::test]
    async fn public_listener_exit_disables_endpoint_revokes_credentials_and_allows_restart() {
        let context = test_context(EndpointKind::Public);
        let port = reserve_tcp_port();
        context.state.public.set_port(port);
        let config = PublicAccessConfig {
            address: "remote.example".into(),
            enabled: true,
        };
        configure_public_access_direct(&context.state.runtime, config.clone(), true, false)
            .await
            .unwrap();
        let token = context
            .state
            .pairing
            .issue_token_for(ClientRole::Remote, EndpointKind::Public)
            .unwrap();
        let handle = context
            .state
            .public
            .slot()
            .await
            .handle
            .as_ref()
            .unwrap()
            .clone();
        handle.shutdown();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if !context.state.public.is_enabled() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            context
                .state
                .pairing
                .authorize_for(&token, EndpointKind::Public)
                .is_none()
        );
        assert!(context.state.pairing.public_challenge_status().is_none());
        let slot = context.state.public.slot().await;
        assert!(slot.handle.is_none());
        assert!(slot.task.is_none());
        drop(slot);

        configure_public_access_direct(&context.state.runtime, config, true, false)
            .await
            .unwrap();
        assert!(context.state.public.is_enabled());
        stop_public_server_for_shutdown(&context.state.runtime).await;
    }

    #[tokio::test]
    async fn public_pairing_limits_direct_tcp_peer_and_ignores_proxy_headers() {
        let context = public_context();
        let code = context
            .state
            .pairing
            .create_public_challenge()
            .unwrap()
            .code;
        let app = build_router(context.state.clone());
        for index in 0..5 {
            let response = app
                .clone()
                .oneshot(public_pair_request(
                    "203.0.113.9",
                    Some(&format!("10.0.0.{}", index + 1)),
                    &format!("198.51.100.{}", index + 1),
                    "000000000000",
                ))
                .await
                .unwrap();
            let expected = if index == 4 {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::UNAUTHORIZED
            };
            assert_eq!(response.status(), expected);
        }
        let locked = app
            .clone()
            .oneshot(public_pair_request(
                "203.0.113.9",
                Some("8.8.8.8"),
                "8.8.8.8",
                &code,
            ))
            .await
            .unwrap();
        assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
        let other_peer = app
            .oneshot(public_pair_request(
                "198.51.100.4",
                Some("203.0.113.9"),
                "203.0.113.9",
                &code,
            ))
            .await
            .unwrap();
        assert_eq!(other_peer.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn public_pairing_uses_real_ip_only_for_loopback_proxy_peers() {
        let context = public_context();
        let code = context
            .state
            .pairing
            .create_public_challenge()
            .unwrap()
            .code;
        let app = build_router(context.state.clone());
        for index in 0..5 {
            let response = app
                .clone()
                .oneshot(public_pair_request(
                    "127.0.0.1",
                    Some("198.51.100.7"),
                    &format!("203.0.113.{}", index + 1),
                    "000000000000",
                ))
                .await
                .unwrap();
            let expected = if index == 4 {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::UNAUTHORIZED
            };
            assert_eq!(response.status(), expected);
        }
        let locked = app
            .clone()
            .oneshot(public_pair_request(
                "127.0.0.1",
                Some("198.51.100.7"),
                "8.8.8.8",
                &code,
            ))
            .await
            .unwrap();
        assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
        let other_client = app
            .oneshot(public_pair_request(
                "127.0.0.1",
                Some("198.51.100.8"),
                "198.51.100.7",
                &code,
            ))
            .await
            .unwrap();
        assert_eq!(other_client.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn public_websocket_attaches_to_an_existing_pty_and_closes_on_disable() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;

        let context = test_context(EndpointKind::Public);
        let port = reserve_tcp_port();
        context.state.public.set_port(port);
        let session = context
            .state
            .sessions
            .create(context.state.home.clone())
            .unwrap();
        let session_id = session.id();
        let config = PublicAccessConfig {
            address: "remote.example".into(),
            enabled: true,
        };
        configure_public_access_direct(&context.state.runtime, config.clone(), true, false)
            .await
            .unwrap();
        let token = context
            .state
            .pairing
            .issue_token_for(ClientRole::Remote, EndpointKind::Public)
            .unwrap();

        let tls = connect_public_tls(&context.state, port, "remote.example").await;
        let (mut socket, handshake) =
            tokio_tungstenite::client_async(public_websocket_request(port, "/ws"), tls)
                .await
                .unwrap();
        assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
        socket
            .send(Message::Text(
                json!({ "type": "auth", "token": &token, "sessionId": session_id })
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let ready_frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(ready_text) = ready_frame else {
            panic!("expected WebSocket ready message, received {ready_frame:?}");
        };
        let ready: Value = serde_json::from_str(&ready_text).unwrap();
        assert_eq!(ready["sessionId"], session_id);
        assert_eq!(context.state.sessions.alive_sessions().len(), 1);

        let events_tls = connect_public_tls(&context.state, port, "remote.example").await;
        let (mut events_socket, events_handshake) = tokio_tungstenite::client_async(
            public_websocket_request(port, "/ws/events"),
            events_tls,
        )
        .await
        .unwrap();
        assert_eq!(events_handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
        events_socket
            .send(Message::Text(
                json!({ "type": "auth", "token": &token })
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let events_ready = tokio::time::timeout(Duration::from_secs(3), events_socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(events_ready) = events_ready else {
            panic!("expected session-events ready message, received {events_ready:?}");
        };
        assert_eq!(
            serde_json::from_str::<Value>(&events_ready).unwrap()["type"],
            "ready"
        );

        let marker = "myserver-public-existing-pty";
        socket
            .send(Message::Text(
                json!({
                    "type": "input",
                    "data": format!("printf '{marker}\n'\n"),
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let output_received = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match socket.next().await {
                    Some(Ok(Message::Binary(data))) => {
                        if String::from_utf8_lossy(&data).contains(marker) {
                            break true;
                        }
                    }
                    Some(Ok(Message::Text(_))) => {}
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => break false,
                }
            }
        })
        .await
        .unwrap();
        assert!(output_received);

        configure_public_access_direct(&context.state.runtime, config, false, false)
            .await
            .unwrap();
        let close_reason = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match socket.next().await {
                    Some(Ok(Message::Text(text))) => {
                        let value: Value = serde_json::from_str(&text).unwrap();
                        if value["type"] == "public_disabled" {
                            break true;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break false,
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break false,
                }
            }
        })
        .await
        .unwrap();
        assert!(close_reason);

        let events_close_reason = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match events_socket.next().await {
                    Some(Ok(Message::Text(text))) => {
                        let value: Value = serde_json::from_str(&text).unwrap();
                        if value["type"] == "public_disabled" {
                            break true;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break false,
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break false,
                }
            }
        })
        .await
        .unwrap();
        assert!(events_close_reason);
        session.end();
    }

    #[tokio::test]
    async fn sensitive_apis_reject_an_origin_that_does_not_match_the_host() {
        let context = test_context(EndpointKind::Local);
        let app = build_router(context.state);
        let request = Request::builder()
            .uri("/api/remote/info")
            .header("host", "127.0.0.1:3000")
            .header("origin", "http://attacker.example:3000")
            .header("authorization", format!("Bearer {}", context.local_token))
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn remote_tokens_cannot_use_desktop_only_apis() {
        let context = test_context(EndpointKind::Lan);
        let app = build_router(context.state.clone());
        for (path, method) in [
            ("/api/remote/settings", axum::http::Method::GET),
            ("/api/pick-folder", axum::http::Method::POST),
            ("/api/local/projects", axum::http::Method::POST),
        ] {
            let response = app
                .clone()
                .oneshot(api_request_for(
                    EndpointKind::Lan,
                    path,
                    method,
                    Some(&context.remote_token),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
        }

        let response = app
            .oneshot(api_request_for(
                EndpointKind::Lan,
                "/api/remote/sessions",
                axum::http::Method::GET,
                Some(&context.remote_token),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn remote_tokens_can_read_git_only_for_available_projects() {
        let context = test_context(EndpointKind::Lan);
        let suffix = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        );
        let open_path = context.state.home.join(format!("remote-git-open-{suffix}"));
        let private_path = context
            .state
            .home
            .join(format!("remote-git-private-{suffix}"));
        std::fs::create_dir_all(&open_path).unwrap();
        std::fs::create_dir_all(&private_path).unwrap();
        let open_path = dunce::canonicalize(&open_path).unwrap();
        let private_path = dunce::canonicalize(&private_path).unwrap();
        context.state.replace_open_projects(vec![OpenProject {
            path: open_path.clone(),
            name: "已打开项目".into(),
            active: true,
        }]);

        let app = build_router(context.state.clone());
        let query = |path: &Path| {
            form_urlencoded::Serializer::new(String::new())
                .append_pair("path", &path.to_string_lossy())
                .finish()
        };
        for route in [
            "/api/git",
            "/api/git/diff",
            "/api/commit/file",
            "/api/timeline",
            "/api/head",
            "/api/commit",
        ] {
            let open_response = app
                .clone()
                .oneshot(api_request_for(
                    EndpointKind::Lan,
                    &format!("{route}?{}", query(&open_path)),
                    axum::http::Method::GET,
                    Some(&context.remote_token),
                ))
                .await
                .unwrap();
            assert_ne!(
                open_response.status(),
                StatusCode::FORBIDDEN,
                "open project should be readable: {route}"
            );
            assert_ne!(
                open_response.status(),
                StatusCode::UNAUTHORIZED,
                "remote token should authenticate: {route}"
            );

            let private_response = app
                .clone()
                .oneshot(api_request_for(
                    EndpointKind::Lan,
                    &format!("{route}?{}", query(&private_path)),
                    axum::http::Method::GET,
                    Some(&context.remote_token),
                ))
                .await
                .unwrap();
            assert_eq!(
                private_response.status(),
                StatusCode::FORBIDDEN,
                "unopened project must stay private: {route}"
            );
        }

        let status_response = app
            .oneshot(api_request_for(
                EndpointKind::Lan,
                &format!("/api/git?{}", query(&open_path)),
                axum::http::Method::GET,
                Some(&context.remote_token),
            ))
            .await
            .unwrap();
        assert_eq!(status_response.status(), StatusCode::OK);
        let status_body = axum::body::to_bytes(status_response.into_body(), usize::MAX)
            .await
            .unwrap();
        let status_json: Value = serde_json::from_slice(&status_body).unwrap();
        assert_eq!(status_json["isRepo"], false);
        assert_eq!(status_json["changes"], json!([]));
        assert_eq!(status_json["staged"], json!([]));

        std::fs::remove_dir_all(open_path).unwrap();
        std::fs::remove_dir_all(private_path).unwrap();
    }

    #[tokio::test]
    async fn git_action_route_enforces_endpoint_origin_and_project_scope() {
        use axum::http::{Method, header::ORIGIN};

        for endpoint in [EndpointKind::Local, EndpointKind::Lan, EndpointKind::Public] {
            let context = if endpoint == EndpointKind::Public {
                public_context()
            } else {
                test_context(endpoint)
            };
            let root = context.state.config_dir.join("action-repo");
            let private = context.state.config_dir.join("private-action-repo");
            for repo in [&root, &private] {
                fs::create_dir(repo).unwrap();
                assert!(
                    git::run_git(repo, &["init", "-q"])
                        .unwrap()
                        .status
                        .success()
                );
                fs::write(repo.join("pick me"), "contents").unwrap();
            }
            let subdir = private.join("open-subdir");
            fs::create_dir(&subdir).unwrap();
            context.state.replace_open_projects(
                vec![&root, &subdir]
                    .into_iter()
                    .map(|path| OpenProject {
                        path: dunce::canonicalize(path).unwrap(),
                        name: "测试".into(),
                        active: true,
                    })
                    .collect(),
            );

            let app = build_router(context.state.clone());
            let token = if endpoint == EndpointKind::Local {
                &context.local_token
            } else {
                &context.remote_token
            };
            let scheme = if endpoint == EndpointKind::Local {
                "http"
            } else {
                "https"
            };
            let origin = format!("{scheme}://{}", host_for(endpoint));
            let route_for = |path: &Path| {
                let query = form_urlencoded::Serializer::new(String::new())
                    .append_pair("path", &path.to_string_lossy())
                    .finish();
                format!("{}?{query}", git::ACTION_ROUTE)
            };
            let send = |route: String,
                        token: Option<&str>,
                        origin: Option<&str>,
                        method: Method,
                        body: Value| {
                let mut request = api_json_request_for(endpoint, &route, method, token, body);
                request.headers_mut().remove(ORIGIN);
                if let Some(origin) = origin {
                    request
                        .headers_mut()
                        .insert(ORIGIN, origin.parse().unwrap());
                }
                app.clone().oneshot(request)
            };
            let single_body = || json!({ "action": "stage", "file": "pick me", "code": "??" });
            let route = route_for(&root);
            let status_route = route.replacen(git::ACTION_ROUTE, "/api/git", 1);
            let status = || async {
                let response = app
                    .clone()
                    .oneshot(api_request_for(
                        endpoint,
                        &status_route,
                        Method::GET,
                        Some(token),
                    ))
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let body = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap();
                serde_json::from_slice::<Value>(&body).unwrap()
            };
            assert_eq!(
                status().await["changes"][0]["actions"],
                json!(["discard", "stage", "ignore"])
            );
            let denied = send(
                route.clone(),
                None,
                Some(&origin),
                Method::POST,
                single_body(),
            )
            .await
            .unwrap();
            assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
            let denied = send(
                route.clone(),
                Some(token),
                Some("https://foreign.example"),
                Method::POST,
                single_body(),
            )
            .await
            .unwrap();
            assert_eq!(denied.status(), StatusCode::FORBIDDEN);

            if endpoint != EndpointKind::Local {
                for (route, request_origin) in [
                    (route_for(&private), Some(origin.as_str())),
                    (route_for(&subdir), Some(origin.as_str())),
                    (format!("{route}&path=."), Some(origin.as_str())),
                    (route.clone(), None),
                ] {
                    let denied = send(
                        route,
                        Some(token),
                        request_origin,
                        Method::POST,
                        single_body(),
                    )
                    .await
                    .unwrap();
                    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
                }
                assert!(
                    git::run_git(&private, &["ls-files"])
                        .unwrap()
                        .stdout
                        .is_empty()
                );
            }
            let read = send(
                route.clone(),
                Some(token),
                Some(&origin),
                Method::GET,
                single_body(),
            )
            .await
            .unwrap();
            assert_eq!(
                read.status(),
                if endpoint == EndpointKind::Local {
                    StatusCode::METHOD_NOT_ALLOWED
                } else {
                    StatusCode::FORBIDDEN
                }
            );
            let accepted = send(
                route.clone(),
                Some(token),
                Some(&origin),
                Method::POST,
                single_body(),
            )
            .await
            .unwrap();
            assert_eq!(accepted.status(), StatusCode::OK, "{endpoint:?}");
            assert_eq!(accepted.headers()[CACHE_CONTROL], "no-store");
            assert_eq!(
                git::run_git(&root, &["ls-files", "-z"]).unwrap().stdout,
                b"pick me\0"
            );

            assert_eq!(status().await["staged"][0]["actions"], json!(["unstage"]));
            let stale = send(
                route.clone(),
                Some(token),
                Some(&origin),
                Method::POST,
                single_body(),
            )
            .await
            .unwrap();
            assert_eq!(stale.status(), StatusCode::CONFLICT);
            let body = axum::body::to_bytes(stale.into_body(), 4096).await.unwrap();
            assert!(serde_json::from_slice::<Value>(&body).unwrap()["error"].is_string());

            let batch_route = route.replacen(git::ACTION_ROUTE, git::BATCH_ACTION_ROUTE, 1);
            let batch_body = json!({
                "action": "unstage",
                "files": [{ "file": "pick me", "code": "A." }],
            });
            let denied = send(
                batch_route.clone(),
                Some(token),
                Some("https://foreign.example"),
                Method::POST,
                batch_body.clone(),
            )
            .await
            .unwrap();
            assert_eq!(denied.status(), StatusCode::FORBIDDEN);
            let accepted = send(
                batch_route,
                Some(token),
                Some(&origin),
                Method::POST,
                batch_body,
            )
            .await
            .unwrap();
            assert_eq!(accepted.status(), StatusCode::OK, "{endpoint:?}");
            assert_eq!(accepted.headers()[CACHE_CONTROL], "no-store");
            assert!(
                git::run_git(&root, &["ls-files"])
                    .unwrap()
                    .stdout
                    .is_empty()
            );
            fs::remove_dir_all(&context.state.config_dir).unwrap();
        }
    }

    #[tokio::test]
    async fn local_session_issues_a_local_token_without_a_pin() {
        let context = test_context(EndpointKind::Local);
        let app = build_router(context.state.clone());
        let request = Request::builder()
            .method(axum::http::Method::POST)
            .uri("/api/local/session")
            .header("host", host_for(EndpointKind::Local))
            .header(
                "origin",
                format!("http://{}", host_for(EndpointKind::Local)),
            )
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        let token = value["token"].as_str().unwrap();
        assert_eq!(
            context.state.pairing.authorize(token),
            Some(ClientRole::Local)
        );
    }

    #[tokio::test]
    async fn local_session_still_rejects_cross_origin_requests() {
        let context = test_context(EndpointKind::Local);
        let app = build_router(context.state);
        let request = Request::builder()
            .method(axum::http::Method::POST)
            .uri("/api/local/session")
            .header("host", host_for(EndpointKind::Local))
            .header("origin", "http://attacker.example:3000")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn lan_endpoint_does_not_issue_local_session_or_expose_the_pin() {
        let context = test_context(EndpointKind::Lan);
        let app = build_router(context.state.clone());
        let request = Request::builder()
            .method(axum::http::Method::POST)
            .uri("/api/local/session")
            .header("host", host_for(EndpointKind::Lan))
            .header("origin", format!("https://{}", host_for(EndpointKind::Lan)))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let response = app
            .oneshot(api_request_for(
                EndpointKind::Lan,
                "/api/remote/info",
                axum::http::Method::GET,
                Some(&context.remote_token),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert!(value.get("pin").is_none());
        assert!(value.get("connectedDevices").is_none());
    }

    #[tokio::test]
    async fn local_remote_info_reports_connected_remote_devices() {
        let context = test_context(EndpointKind::Local);
        let phone = context
            .state
            .runtime
            .connect_remote_device("192.168.1.20".parse().unwrap(), "phone");
        let second_phone = context
            .state
            .runtime
            .connect_remote_device("192.168.1.20".parse().unwrap(), "phone");
        let computer = context
            .state
            .runtime
            .connect_remote_device("192.168.1.8".parse().unwrap(), "computer");
        let app = build_router(context.state.clone());
        let response = app
            .oneshot(api_request(
                "/api/remote/info",
                axum::http::Method::GET,
                Some(&context.local_token),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["connectedDevices"].as_array().unwrap().len(), 2);
        assert!(
            value["connectedDevices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|device| device["kind"] == "phone" && device["address"] == "192.168.1.20")
        );
        drop(second_phone);
        drop(phone);
        drop(computer);
        assert!(context.state.runtime.connected_devices().is_empty());
    }

    #[tokio::test]
    async fn pairing_exchanges_the_pin_for_an_endpoint_bound_token() {
        let context = test_context(EndpointKind::Lan);
        let app = build_router(context.state.clone());
        let mut request = Request::builder()
            .method(axum::http::Method::POST)
            .uri("/api/pair")
            .header("host", host_for(EndpointKind::Lan))
            .header("origin", format!("https://{}", host_for(EndpointKind::Lan)))
            .header("content-type", "application/json")
            .body(Body::from(r#"{"pin":"12 345"}"#))
            .unwrap();
        request.extensions_mut().insert(ConnectInfo(
            "192.168.1.20:54321".parse::<SocketAddr>().unwrap(),
        ));
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        let token = value["token"].as_str().unwrap();
        assert_eq!(
            context.state.pairing.authorize(token),
            Some(ClientRole::Remote)
        );
    }

    #[tokio::test]
    async fn remote_info_reports_https_and_certificate_metadata() {
        let context = test_context(EndpointKind::Local);
        let home = context.state.home.to_string_lossy().into_owned();
        let app = build_router(context.state);
        let response = app
            .oneshot(api_request(
                "/api/remote/info",
                axum::http::Method::GET,
                Some(&context.local_token),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["homePath"], home);
        assert_eq!(value["homeLabel"], home_label());
        assert_eq!(value["transport"], "HTTPS / WSS");
        assert_eq!(value["port"], LAN_PORT);
        if cfg!(windows) {
            assert_eq!(
                value["firewallCommand"],
                format!(
                    "New-NetFirewallRule -DisplayName 'myserver LAN terminal' -Direction Inbound -Action Allow -Protocol TCP -LocalPort {LAN_PORT}"
                )
            );
        } else {
            assert_eq!(value["firewallCommand"], "");
        }
        assert_eq!(value["pin"], "12345");
        assert_eq!(value["certificateUrl"], "/ca.crt");
        assert!(
            value["certificateFingerprint"]
                .as_str()
                .unwrap()
                .contains(':')
        );
    }

    #[tokio::test]
    async fn paired_session_list_only_contains_live_sessions() {
        let context = test_context(EndpointKind::Lan);
        let session = context
            .state
            .sessions
            .create(context.state.home.clone())
            .unwrap();
        let session_id = session.id();
        let app = build_router(context.state.clone());
        let response = app
            .oneshot(api_request_for(
                EndpointKind::Lan,
                "/api/remote/sessions",
                axum::http::Method::GET,
                Some(&context.remote_token),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert!(
            value["epoch"]
                .as_str()
                .is_some_and(|epoch| !epoch.is_empty())
        );
        assert!(value["revision"].as_u64().unwrap() >= 1);
        assert_eq!(value["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(value["sessions"][0]["id"], session_id);
        assert!(value["sessions"][0]["revision"].as_u64().unwrap() >= 1);
        assert_eq!(value["sessions"][0]["directory"], home_label());
        assert_eq!(
            value["sessions"][0]["projectPath"],
            context.state.home.to_string_lossy().as_ref()
        );
        assert_eq!(value["projects"].as_array().unwrap().len(), 1);
        assert_eq!(value["projects"][0]["name"], home_label());
        session.end();
        assert!(context.state.sessions.alive_sessions().is_empty());
    }

    #[tokio::test]
    async fn local_session_names_are_shared_with_remote_session_lists() {
        let context = test_context(EndpointKind::Local);
        let session = context
            .state
            .sessions
            .create(context.state.home.clone())
            .unwrap();
        let session_id = session.id();

        let local_app = build_router(context.state.clone());
        let response = local_app
            .oneshot(api_json_request_for(
                EndpointKind::Local,
                "/api/local/sessions/name",
                axum::http::Method::POST,
                Some(&context.local_token),
                json!({
                    "sessionId": session_id,
                    "label": " \tCodex\n 任务\u{200b} ",
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["sessionId"], session_id);
        assert_eq!(value["label"], "Codex 任务");
        assert_eq!(value["labelSource"], "manual");

        let remote_state = AppState {
            runtime: Arc::clone(&context.state.runtime),
            endpoint: EndpointKind::Lan,
        };
        let lan_remote_token = context
            .state
            .pairing
            .issue_token_for(ClientRole::Remote, EndpointKind::Lan)
            .unwrap();
        let remote_app = build_router(remote_state);
        let response = remote_app
            .oneshot(api_request_for(
                EndpointKind::Lan,
                "/api/remote/sessions",
                axum::http::Method::GET,
                Some(&lan_remote_token),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["sessions"][0]["label"], "Codex 任务");
        assert_eq!(value["sessions"][0]["labelSource"], "manual");

        let remote_token_app = build_router(context.state.clone());
        let response = remote_token_app
            .oneshot(api_json_request_for(
                EndpointKind::Local,
                "/api/local/sessions/name",
                axum::http::Method::POST,
                Some(&context.remote_token),
                json!({ "sessionId": session_id, "label": "远端不能改名" }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        session.end();
    }

    #[tokio::test]
    async fn local_end_api_is_idempotent_and_remote_tokens_are_forbidden() {
        let context = test_context(EndpointKind::Local);
        let session = context
            .state
            .sessions
            .create(context.state.home.clone())
            .unwrap();
        let session_id = session.id();

        let remote_token_attempt = build_router(context.state.clone())
            .oneshot(api_json_request_for(
                EndpointKind::Local,
                "/api/local/sessions/end",
                axum::http::Method::POST,
                Some(&context.remote_token),
                json!({ "sessionId": session_id }),
            ))
            .await
            .unwrap();
        assert_eq!(remote_token_attempt.status(), StatusCode::FORBIDDEN);

        let app = build_router(context.state.clone());
        let response = app
            .clone()
            .oneshot(api_json_request_for(
                EndpointKind::Local,
                "/api/local/sessions/end",
                axum::http::Method::POST,
                Some(&context.local_token),
                json!({ "sessionId": session_id }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["sessionId"], session_id);
        assert_eq!(value["ended"], true);

        let repeated = app
            .oneshot(api_json_request_for(
                EndpointKind::Local,
                "/api/local/sessions/end",
                axum::http::Method::POST,
                Some(&context.local_token),
                json!({ "sessionId": session_id }),
            ))
            .await
            .unwrap();
        assert_eq!(repeated.status(), StatusCode::OK);
        let body = axum::body::to_bytes(repeated.into_body(), usize::MAX)
            .await
            .unwrap();
        let repeated: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(repeated["revision"], value["revision"]);
        assert_eq!(repeated["treeCleanup"], value["treeCleanup"]);
    }

    #[tokio::test]
    async fn local_project_sync_groups_terminals_for_remote_clients() {
        let context = test_context(EndpointKind::Local);
        let project_path = context.state.home.join(format!(
            "remote-project-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir_all(&project_path).unwrap();
        let canonical = dunce::canonicalize(&project_path).unwrap();
        let local_app = build_router(context.state.clone());
        let response = local_app
            .oneshot(api_json_request_for(
                EndpointKind::Local,
                "/api/local/projects",
                axum::http::Method::POST,
                Some(&context.local_token),
                json!({
                    "projects": [{ "path": canonical.to_string_lossy() }],
                    "activePath": canonical.to_string_lossy(),
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let registered = context.state.open_projects();
        assert_eq!(registered.len(), 1);
        assert_eq!(registered[0].path, canonical);
        assert!(registered[0].active);

        let session = context.state.sessions.create(canonical.clone()).unwrap();
        let remote_state = AppState {
            runtime: Arc::clone(&context.state.runtime),
            endpoint: EndpointKind::Lan,
        };
        let lan_remote_token = context
            .state
            .pairing
            .issue_token_for(ClientRole::Remote, EndpointKind::Lan)
            .unwrap();
        let remote_app = build_router(remote_state);
        let response = remote_app
            .oneshot(api_request_for(
                EndpointKind::Lan,
                "/api/remote/sessions",
                axum::http::Method::GET,
                Some(&lan_remote_token),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            value["projects"][0]["path"],
            canonical.to_string_lossy().as_ref()
        );
        assert_eq!(
            value["projects"][0]["name"],
            canonical.file_name().unwrap().to_string_lossy().as_ref()
        );
        assert_eq!(
            value["sessions"][0]["projectPath"],
            canonical.to_string_lossy().as_ref()
        );
        session.end();
        let _ = std::fs::remove_dir_all(&project_path);
    }

    #[test]
    fn folder_picker_never_treats_home_placeholders_as_paths() {
        let state = test_state();
        for placeholder in ["$HOME", "$HOME/", "%USERPROFILE%", "%HOME%", "~"] {
            assert_eq!(
                picker_start_path(&state, Some(PathBuf::from(placeholder))),
                state.home,
                "{placeholder}"
            );
        }
        assert_eq!(
            picker_start_path(&state, Some(PathBuf::from("/path/that/does/not/exist"))),
            state.home
        );
        assert_eq!(
            home_label(),
            if cfg!(windows) {
                "%USERPROFILE%"
            } else {
                "$HOME"
            }
        );
    }

    #[test]
    fn lan_links_hide_container_bridges_and_virtual_adapters() {
        let address = |text: &str| text.parse::<IpAddr>().unwrap();
        let selected = select_lan_addresses(vec![
            ("docker0".to_string(), address("172.17.0.1")),
            ("br-8b9e98186291".to_string(), address("172.18.0.1")),
            ("br-c2cc616184be".to_string(), address("172.28.0.1")),
            ("virbr0".to_string(), address("192.168.122.1")),
            ("wlan0".to_string(), address("192.168.0.106")),
            ("eth0".to_string(), address("10.0.0.8")),
            ("vEthernet (WSL)".to_string(), address("172.24.0.1")),
        ]);
        assert_eq!(
            selected
                .iter()
                .map(|(interface, ip)| (interface.as_str(), *ip))
                .collect::<Vec<_>>(),
            vec![
                ("wlan0", address("192.168.0.106")),
                ("eth0", address("10.0.0.8")),
            ]
        );
        assert!(is_virtual_lan_interface("docker0"));
        assert!(is_virtual_lan_interface("br-8b9e98186291"));
        assert!(is_virtual_lan_interface("virbr0"));
        assert!(is_virtual_lan_interface("veth1a2b3c"));
        assert!(is_virtual_lan_interface("VMware Network Adapter VMnet8"));
        assert!(is_virtual_lan_interface("Company VPN"));
        assert!(!is_virtual_lan_interface("wlan0"));
        assert!(!is_virtual_lan_interface("enp3s0"));
        assert!(!is_virtual_lan_interface("Wi-Fi"));
    }

    #[test]
    fn lan_links_hide_addresses_when_every_interface_looks_virtual() {
        let selected =
            select_lan_addresses(vec![("docker0".to_string(), "172.17.0.1".parse().unwrap())]);
        assert!(selected.is_empty());
    }

    #[test]
    fn lan_address_filter_accepts_only_private_ipv4_addresses() {
        assert!(is_supported_lan_address("192.168.1.20".parse().unwrap()));
        assert!(is_supported_lan_address("10.0.0.8".parse().unwrap()));
        assert!(!is_supported_lan_address("8.8.8.8".parse().unwrap()));
        assert!(!is_supported_lan_address("127.0.0.1".parse().unwrap()));
        assert!(!is_supported_lan_address("fd00::1".parse().unwrap()));

        let selected = select_lan_addresses(vec![
            ("Wi-Fi".into(), "192.168.1.20".parse().unwrap()),
            ("Wi-Fi".into(), "fd00::1".parse().unwrap()),
        ]);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].1, "192.168.1.20".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn parses_nul_delimited_timeline_records() {
        let stdout = b"C\x1fabc1234567890abcdef1234567890abcdef12345\x1fabc1234\x1fparent1 parent2\x1fAlice\x1falice@example.com\x1f2026-01-01T00:00:00+08:00\x1fBob\x1f2026-01-02T01:02:03+08:00\x1fHEAD -> main, tag: v1\x1fSubject\n\nBody\n\x00\x00\n2\t1\tplain.txt\x00-\t-\tblob.bin\x000\t0\t\x00old.txt\x00new.txt\x00C\x1fdef1234567890abcdef1234567890abcdef12345\x1fdef1234\x1f\x1fAlice\x1falice@example.com\x1f2026-01-01T00:00:00+08:00\x1fAlice\x1f2026-01-01T00:00:00+08:00\x1f\x1fEmpty commit\x00\x00";
        let commits = parse_timeline_records(stdout).unwrap();
        assert_eq!(commits.len(), 2);
        assert_eq!(
            commits[0]["hash"],
            "abc1234567890abcdef1234567890abcdef12345"
        );
        assert_eq!(commits[0]["short"], "abc1234");
        assert_eq!(commits[0]["subject"], "Subject");
        assert_eq!(commits[0]["body"], "Body");
        assert_eq!(commits[0]["parents"], json!(["parent1", "parent2"]));
        assert_eq!(commits[0]["authorDate"], "2026-01-01T00:00:00+08:00");
        assert_eq!(commits[0]["date"], "2026-01-01T00:00:00+08:00");
        assert_eq!(commits[0]["committer"], "Bob");
        assert_eq!(commits[0]["committerDate"], "2026-01-02T01:02:03+08:00");
        assert_eq!(commits[0]["refs"][0]["kind"], "head");
        assert_eq!(commits[0]["refs"][1]["kind"], "tag");
        assert_eq!(commits[0]["stats"]["files"], 3);
        assert_eq!(commits[0]["stats"]["insertions"], 2);
        assert_eq!(commits[0]["stats"]["deletions"], 1);
        assert_eq!(commits[0]["stats"]["binaryFiles"], 1);
        assert_eq!(
            commits[1]["hash"],
            "def1234567890abcdef1234567890abcdef12345"
        );
        assert_eq!(commits[1]["subject"], "Empty commit");
        assert_eq!(commits[1]["stats"]["files"], 0);
        assert_eq!(commits[1]["stats"]["insertions"], 0);
        assert_eq!(commits[1]["stats"]["deletions"], 0);
    }

    #[test]
    fn maps_full_and_short_ref_decorations() {
        let refs =
            parse_refs("HEAD -> refs/heads/main, refs/remotes/origin/main, tag: refs/tags/v2");
        assert_eq!(refs[0], json!({"kind": "head", "name": "main"}));
        assert_eq!(refs[1], json!({"kind": "remote", "name": "origin/main"}));
        assert_eq!(refs[2], json!({"kind": "tag", "name": "v2"}));
    }

    #[test]
    fn parses_repeated_ref_parameters() {
        let refs = parse_repeated_refs(Some(
            "ref=refs%2Fheads%2Fmain&ref=refs%2Fheads%2Ffeature&ref=refs%2Fheads%2Fmain&scope=custom",
        ));
        assert_eq!(refs, vec!["refs/heads/feature", "refs/heads/main"]);
        assert!(parse_repeated_refs(None).is_empty());
    }

    #[test]
    fn custom_timeline_args_filter_decorations_and_keep_first_parent() {
        let refs = vec!["refs/heads/main".to_string(), "refs/tags/v1".to_string()];
        let args = timeline_args(TimelineSpec {
            scope: "custom",
            first_parent: true,
            skip: 50,
            limit: 50,
            revision: None,
            refs: &refs,
            branch: None,
        });
        assert!(args.iter().any(|arg| arg == "--first-parent"));
        assert!(
            args.iter()
                .any(|arg| arg == "--decorate-refs=refs/heads/main")
        );
        assert!(args.iter().any(|arg| arg == "--decorate-refs=refs/tags/v1"));
        assert!(args.iter().any(|arg| arg == "--decorate-refs=HEAD"));
        assert!(args.iter().any(|arg| arg == "--skip=50"));
        assert!(args.iter().any(|arg| arg == "--max-count=51"));
        assert!(!args.iter().any(|arg| arg == "--all"));
    }

    #[test]
    fn all_branches_uses_branches_and_remotes_without_tags() {
        let args = timeline_args(TimelineSpec {
            scope: "branches",
            first_parent: false,
            skip: 0,
            limit: 50,
            revision: None,
            refs: &[],
            branch: None,
        });
        assert!(args.iter().any(|arg| arg == "--branches"));
        assert!(args.iter().any(|arg| arg == "--remotes"));
        assert!(!args.iter().any(|arg| arg == "--all"));
        assert!(
            args.iter()
                .any(|arg| arg == "--decorate-refs-exclude=refs/remotes/*/HEAD")
        );
        assert!(args.iter().any(|arg| arg == "--decorate-refs=HEAD"));
    }

    #[test]
    fn current_scope_only_decorates_the_current_branch() {
        let args = timeline_args(TimelineSpec {
            scope: "current",
            first_parent: false,
            skip: 0,
            limit: 50,
            revision: Some("abc123"),
            refs: &[],
            branch: Some("main"),
        });
        assert!(
            args.iter()
                .any(|arg| arg == "--decorate-refs=refs/heads/main")
        );
        assert!(args.iter().any(|arg| arg == "abc123"));
    }

    #[test]
    fn all_scope_keeps_all_decorations() {
        let args = timeline_args(TimelineSpec {
            scope: "all",
            first_parent: false,
            skip: 0,
            limit: 50,
            revision: None,
            refs: &[],
            branch: None,
        });
        assert!(args.iter().any(|arg| arg == "--all"));
        assert!(!args.iter().any(|arg| arg.starts_with("--decorate-refs")));
    }

    fn timeline_test_git(root: &std::path::Path, args: &[&str]) -> String {
        let output = git::run_git(root, args).unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn timeline_test_commit(root: &std::path::Path, extra: &[&str]) {
        let mut args = vec!["-c", "commit.gpgsign=false", "commit", "-q"];
        args.extend_from_slice(extra);
        timeline_test_git(root, &args);
    }

    #[test]
    fn timeline_bulk_numstat_matches_git_diff_for_root_rename_binary_empty_and_merge() {
        let root = std::env::temp_dir().join(format!(
            "myserver-timeline-bulk-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        timeline_test_git(&root, &["init", "-q"]);
        timeline_test_git(&root, &["config", "core.autocrlf", "false"]);
        timeline_test_git(&root, &["config", "user.name", "Timeline Test"]);
        timeline_test_git(&root, &["config", "user.email", "timeline@example.com"]);

        std::fs::write(root.join("a.txt"), b"one\n").unwrap();
        std::fs::write(root.join("blob.bin"), [0_u8, 1, 2, 3]).unwrap();
        timeline_test_git(&root, &["add", "-A"]);
        timeline_test_commit(&root, &["-m", "root"]);

        std::fs::rename(root.join("a.txt"), root.join("b.txt")).unwrap();
        timeline_test_git(&root, &["add", "-A"]);
        timeline_test_commit(&root, &["-m", "rename"]);

        std::fs::write(root.join("blob.bin"), [0_u8, 5, 6, 7, 8]).unwrap();
        timeline_test_git(&root, &["add", "-A"]);
        timeline_test_commit(&root, &["-m", "binary"]);
        timeline_test_commit(&root, &["--allow-empty", "-m", "empty"]);

        let main_branch = timeline_test_git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]);
        timeline_test_git(&root, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(root.join("feature.txt"), b"f1\nf2\nf3\n").unwrap();
        timeline_test_git(&root, &["add", "feature.txt"]);
        timeline_test_commit(&root, &["-m", "feature"]);
        timeline_test_git(&root, &["checkout", "-q", &main_branch]);
        std::fs::write(root.join("main.txt"), b"main\n").unwrap();
        timeline_test_git(&root, &["add", "main.txt"]);
        timeline_test_commit(&root, &["-m", "main"]);
        timeline_test_git(
            &root,
            &[
                "-c",
                "commit.gpgsign=false",
                "merge",
                "-q",
                "--no-ff",
                "feature",
                "-m",
                "merge feature",
            ],
        );

        let args = timeline_args(TimelineSpec {
            scope: "current",
            first_parent: false,
            skip: 0,
            limit: 50,
            revision: Some("HEAD"),
            refs: &[],
            branch: None,
        });
        assert!(args.iter().any(|arg| arg == "--numstat"));
        assert!(args.iter().any(|arg| arg == "--diff-merges=first-parent"));
        assert!(args.iter().any(|arg| arg == "--root"));
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = git::run_git(&root, &arg_refs).unwrap();
        assert!(
            output.status.success(),
            "git log failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let commits = parse_timeline_records(&output.stdout).unwrap();
        assert_eq!(commits.len(), 7);

        for commit in &commits {
            let hash = commit["hash"].as_str().unwrap();
            let first_parent = commit["parents"]
                .as_array()
                .and_then(|parents| parents.first())
                .and_then(Value::as_str);
            let expected = git::commit_diff_stats(&root, hash, first_parent).unwrap();
            assert_eq!(commit["stats"]["files"], expected.files, "{hash}");
            assert_eq!(commit["stats"]["insertions"], expected.insertions, "{hash}");
            assert_eq!(commit["stats"]["deletions"], expected.deletions, "{hash}");
            assert_eq!(
                commit["stats"]["binaryFiles"], expected.binary_files,
                "{hash}"
            );
        }

        let merge = commits
            .iter()
            .find(|commit| commit["subject"] == "merge feature")
            .unwrap();
        assert_eq!(merge["stats"]["files"], 1);
        assert_eq!(merge["stats"]["insertions"], 3);
        assert_eq!(merge["stats"]["deletions"], 0);
        let _ = std::fs::remove_dir_all(root);
    }
}
