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
    /// Optional Bearer authentication token required on /v1/envelopes requests
    #[arg(long, env = "UNISYNC_RELAY_TOKEN")]
    token: Option<String>,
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
    /// Maximum TTL accepted in seconds (default 7 days)
    #[arg(long, env = "UNISYNC_RELAY_MAX_TTL_SECS", default_value_t = 604_800)]
    max_ttl_secs: u64,
}

#[tokio::main]
async fn main() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("unisync_relay=info,warn")
        .try_init();

    let args = Args::parse();
    let cfg = RelayConfig {
        bind_addr: args.bind,
        bearer_token: args.token,
        storage_dir: if args.in_memory {
            None
        } else {
            Some(args.data_dir)
        },
        max_envelopes_per_tag: args.max_per_tag,
        max_ttl_secs: args.max_ttl_secs,
        ..Default::default()
    };

    let running = match spawn_relay_server(cfg).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Failed to bind unisync-relay on {}: {e}", args.bind);
            std::process::exit(1);
        }
    };

    let _ = tokio::signal::ctrl_c().await;
    running.shutdown();
}
