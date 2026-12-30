#[path = "../relay_client.rs"]
mod relay_client;
#[path = "../tunnel.rs"]
mod tunnel;

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::Result;
use clap::Parser;
use tokio::sync::watch;

#[derive(Parser, Debug)]
#[command(about = "把已有本地 myserver 工作台连接到公网 relay")]
struct Args {
    #[arg(
        long,
        help = "公网 relay 隧道地址，例如 wss://159.75.109.124:3397/__myserver/tunnel"
    )]
    relay_url: String,
    #[arg(
        long,
        default_value = "127.0.0.1:8088",
        help = "已有本地 myserver 监听地址"
    )]
    upstream: SocketAddr,
    #[arg(
        long,
        default_value = "http://127.0.0.1:8088",
        help = "已有本地工作台的 origin"
    )]
    local_origin: String,
    #[arg(long, help = "可选：relay HTTPS 使用的自定义 CA PEM")]
    ca: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let (_enabled_tx, enabled) = watch::channel(true);
    let (_shutdown_tx, shutdown) = watch::channel(false);
    let control = relay_client::Control {
        enabled,
        shutdown,
        custom_ca: args.ca,
        on_connected: Arc::new(|_| {}),
    };
    eprintln!(
        "连接公网 relay：{} -> 本机工作台 {} ({})",
        args.relay_url, args.upstream, args.local_origin
    );
    tokio::select! {
        _ = relay_client::run(
            args.relay_url,
            args.upstream,
            args.local_origin,
            control,
        ) => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    Ok(())
}
