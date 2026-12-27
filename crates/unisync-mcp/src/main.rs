use clap::Parser;
use directories::ProjectDirs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use unisync_mcp::{
    load_or_create_mcp_token, rotate_mcp_token, run_stdio_server, spawn_http_mcp_server,
    McpHandler,
};

#[derive(Parser)]
#[command(
    name = "unisync-mcp",
    version,
    about = "Authenticated Model Context Protocol (MCP) server for UniSync"
)]
struct Args {
    /// Override UniSync data directory
    #[arg(long, env = "UNISYNC_DATA_DIR")]
    data_dir: Option<PathBuf>,
    /// Run over stdio (newline-delimited JSON-RPC 2.0, default if --http is omitted)
    #[arg(long, conflicts_with = "http")]
    stdio: bool,
    /// Run authenticated loopback Streamable HTTP server on e.g. 127.0.0.1:14130
    #[arg(long)]
    http: Option<SocketAddr>,
    /// Replace the HTTP bearer token and exit. Restart the server or desktop app afterwards.
    #[arg(long)]
    rotate_token: bool,
}

fn default_data_dir() -> PathBuf {
    ProjectDirs::from("org", "unisync", "UniSync")
        .map(|d| d.data_local_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".unisync-data"))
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
    let args = Args::parse();
    let data_dir = args
        .data_dir
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(default_data_dir);

    if args.rotate_token {
        match rotate_mcp_token(&data_dir) {
            Ok((path, _)) => eprintln!("New MCP bearer token stored in {}", path.display()),
            Err(e) => {
                eprintln!("Failed to replace the MCP bearer token: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let handler = match McpHandler::open(&data_dir) {
        Ok(h) => Arc::new(h),
        Err(e) => {
            eprintln!("Failed to open UniSync SQLCipher database: {e}");
            std::process::exit(1);
        }
    };

    if let Some(bind) = args.http {
        let (tok_path, token) = match load_or_create_mcp_token(&data_dir) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("Failed to load MCP bearer token: {e}");
                std::process::exit(1);
            }
        };
        let srv = match spawn_http_mcp_server(bind, token, handler).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Failed to bind unisync-mcp HTTP on {bind}: {e}");
                std::process::exit(1);
            }
        };
        eprintln!(
            "UniSync authenticated MCP server listening on http://{}/mcp (bearer token stored in {})",
            srv.local_addr,
            tok_path.display()
        );
        wait_for_shutdown_signal().await;
        srv.shutdown();
    } else if let Err(e) = run_stdio_server(handler).await {
        eprintln!("MCP stdio error: {e}");
        std::process::exit(1);
    }
}
