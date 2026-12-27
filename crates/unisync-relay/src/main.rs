use clap::Parser;
use std::net::SocketAddr;
use std::path::PathBuf;
use unisync_relay::{spawn_relay_server, RelayConfig};

#[derive(Parser)]
#[command(
    name = "unisync-relay",
    version,
    about = "Optional Tier 4 zero-knowledge offline mailbox relay for UniSync"
)]
struct Args {
    /// Listen address (e.g. 0.0.0.0:8787)
    #[arg(long, env = "UNISYNC_RELAY_BIND", default_value = "0.0.0.0:8787")]
    bind: SocketAddr,
    /// Bearer token clients must send. Required unless the relay listens on 127.0.0.1 only
    #[arg(long, env = "UNISYNC_RELAY_TOKEN")]
    token: Option<String>,
    /// Serve other machines without a token, so anyone who can reach the relay can use it
    #[arg(long, env = "UNISYNC_RELAY_ALLOW_OPEN", default_value_t = false)]
    allow_open: bool,
    /// Persistent on-disk mailbox directory (survives restarts; ignored if --in-memory is set)
    #[arg(
        long,
        env = "UNISYNC_RELAY_DATA_DIR",
        default_value = "./unisync-relay-data"
    )]
    data_dir: PathBuf,
    /// Run strictly in-memory without persisting envelopes to disk
    #[arg(long, env = "UNISYNC_RELAY_IN_MEMORY", default_value_t = false)]
    in_memory: bool,
    /// Maximum stored envelopes per routing tag
    #[arg(long, env = "UNISYNC_RELAY_MAX_PER_TAG", default_value_t = 256)]
    max_per_tag: usize,
    /// Maximum total ciphertext bytes stored in memory across all tags (default 128 MiB)
    #[arg(
        long,
        env = "UNISYNC_RELAY_MAX_TOTAL_BYTES",
        default_value_t = 128 * 1024 * 1024
    )]
    max_total_bytes: usize,
    /// Maximum concurrent client connections
    #[arg(long, env = "UNISYNC_RELAY_MAX_CONNECTIONS", default_value_t = 256)]
    max_connections: usize,
    /// Maximum concurrent connections per IPv4 address or IPv6 /64 (0 disables; behind a proxy
    /// every client shares the proxy's address)
    #[arg(long, env = "UNISYNC_RELAY_MAX_CONNECTIONS_PER_IP", default_value_t = 64)]
    max_connections_per_ip: usize,
    /// Request rate limit per IPv4 address or IPv6 /64 per minute (0 disables)
    #[arg(long, env = "UNISYNC_RELAY_RATE_LIMIT_PER_MIN", default_value_t = 600)]
    rate_limit_per_min: u32,
    /// Maximum TTL accepted in seconds (default 7 days)
    #[arg(long, env = "UNISYNC_RELAY_MAX_TTL_SECS", default_value_t = 604_800)]
    max_ttl_secs: u64,
    /// Comma-separated allowed CORS origins (e.g. `https://app.unisync.org,http://localhost:5173` or `*`)
    #[arg(long, env = "UNISYNC_RELAY_ALLOWED_ORIGINS", value_delimiter = ',')]
    allowed_origins: Vec<String>,
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = term {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[tokio::main]
async fn main() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("unisync_relay=info,warn")
        .try_init();

    let args = Args::parse();
    if let Some(ref tok) = args.token {
        if tok.trim().is_empty() {
            eprintln!("UNISYNC_RELAY_TOKEN / --token must not be empty");
            std::process::exit(2);
        }
    }
    let allowed_origins = args
        .allowed_origins
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let cfg = RelayConfig {
        bind_addr: args.bind,
        bearer_token: args.token,
        allow_open: args.allow_open,
        storage_dir: if args.in_memory {
            None
        } else {
            Some(args.data_dir)
        },
        max_envelopes_per_tag: args.max_per_tag,
        max_total_bytes: args.max_total_bytes,
        max_concurrent_connections: args.max_connections,
        max_connections_per_ip: args.max_connections_per_ip,
        rate_limit_per_ip_per_min: args.rate_limit_per_min,
        max_ttl_secs: args.max_ttl_secs,
        allowed_origins,
        ..Default::default()
    };

    let running = match spawn_relay_server(cfg).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Failed to start unisync-relay on {}: {e}", args.bind);
            std::process::exit(1);
        }
    };

    wait_for_shutdown_signal().await;
    running.shutdown();
}
