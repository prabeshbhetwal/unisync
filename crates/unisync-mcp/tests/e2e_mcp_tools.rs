use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;
use unisync_core::{ClipboardProbe, EngineConfig, EngineEvent, UniSyncEngine};
use unisync_mcp::{
    load_or_create_mcp_token, spawn_http_mcp_server, JsonRpcResponse, McpHandler,
    MCP_PROTOCOL_VERSION,
};
use unisync_protocol::{PairingMode, PlatformKind};

fn test_engine_config(dir: &std::path::Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg.url_previews_enabled = false;
    cfg
}

fn parse_tool_payload(resp: &JsonRpcResponse) -> (Value, bool) {
    let result = resp.result.as_ref().expect("JSON-RPC result present");
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tool content text");
    if is_error {
        (Value::String(text.to_string()), true)
    } else {
        (serde_json::from_str(text).expect("tool JSON payload"), false)
    }
}

#[tokio::test]
async fn e2e_mcp_http_all_tools_live_circle_sync_and_security() {
    let node_a_dir = tempdir().unwrap();
    let node_b_dir = tempdir().unwrap();

    let node_a = UniSyncEngine::start(test_engine_config(
        node_a_dir.path(),
        "MCP-Host-A",
        PlatformKind::Windows,
    ))
    .await
    .expect("start node A");
    let node_b = UniSyncEngine::start(test_engine_config(
        node_b_dir.path(),
        "MCP-Peer-B",
        PlatformKind::MacOs,
    ))
    .await
    .expect("start node B");

    // Pair Node A <-> Node B so we can prove real MCP live Circle sync vs local-only isolation
    let offer = node_a.start_pairing_acceptor(PairingMode::Pin6, 120).unwrap();
    node_b
        .pair_with_pin(node_a.local_quic_addr(), &offer.pin6.unwrap())
        .await
        .expect("pair A and B");
    timeout(Duration::from_secs(10), async {
        while node_a.connected_peers().await.is_empty() || node_b.connected_peers().await.is_empty()
        {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("A and B connected");

    let mut b_events = node_b.subscribe();

    // Seed a pinned rich HTML item on Node A
    let seeded = node_a
        .capture_local_text(
            "Quarterly architecture blueprint".into(),
            Some("<h1>Quarterly architecture blueprint</h1>".into()),
            None,
            &ClipboardProbe {
                source_app_name: Some("Notion".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    node_a.set_pinned(seeded.id, true).await.unwrap();
    node_a
        .set_tags(seeded.id, vec!["arch".into(), "q4".into()])
        .await
        .unwrap();

    // Launch embedded authenticated HTTP MCP server on ephemeral loopback port
    let handler = Arc::new(McpHandler::with_engine(node_a.clone()));
    let (tok_path, token) = load_or_create_mcp_token(node_a_dir.path()).unwrap();
    assert!(tok_path.is_file());
    let server = spawn_http_mcp_server(([127, 0, 0, 1], 0).into(), token.clone(), handler)
        .await
        .expect("spawn HTTP MCP");
    let url = format!("http://{}/mcp", server.local_addr);
    let client = reqwest::Client::new();

    // 1. initialize + ping + tools/list
    let init: JsonRpcResponse = client
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        init.result.as_ref().unwrap()["protocolVersion"].as_str(),
        Some(MCP_PROTOCOL_VERSION)
    );

    let ping: JsonRpcResponse = client
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(ping.error.is_none());

    let tools_resp: JsonRpcResponse = client
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tool_names: Vec<&str> = tools_resp.result.as_ref().unwrap()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        tool_names,
        vec![
            "search_clipboard",
            "get_paste_item",
            "list_tags",
            "clipboard_stats",
            "add_to_clipboard"
        ]
    );

    // 2. add_to_clipboard (default sync_to_circle = false) stays local-only
    let add_local_resp: JsonRpcResponse = client
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "add_to_clipboard",
                "arguments": {
                    "text": "Private local AI draft only on Node A",
                    "tags": ["draft", "local"]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let (add_local, is_err) = parse_tool_payload(&add_local_resp);
    assert!(!is_err);
    assert_eq!(add_local["synced_to_circle"], false);
    let local_id = add_local["id"].as_str().unwrap().to_string();

    // 3. add_to_clipboard (sync_to_circle = true) broadcasts LIVE to paired Node B!
    let add_sync_resp: JsonRpcResponse = client
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "add_to_clipboard",
                "arguments": {
                    "text": "Synced MCP release checklist for Peer B",
                    "tags": ["release", "shared"],
                    "sync_to_circle": true
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let (add_sync, is_err) = parse_tool_payload(&add_sync_resp);
    assert!(!is_err);
    assert_eq!(add_sync["synced_to_circle"], true);
    let synced_id = uuid::Uuid::parse_str(add_sync["id"].as_str().unwrap()).unwrap();

    let peer_rec = timeout(Duration::from_secs(10), async {
        loop {
            match b_events.recv().await {
                Ok(EngineEvent::RemotePasteReceived(rec)) if rec.id == synced_id => return rec,
                _ => continue,
            }
        }
    })
    .await
    .expect("Node B should receive sync_to_circle=true item live");
    assert_eq!(
        peer_rec.plain_text_preview().as_deref(),
        Some("Synced MCP release checklist for Peer B")
    );
    // Confirm local-only item did NOT leak to Node B
    let local_uuid = uuid::Uuid::parse_str(&local_id).unwrap();
    assert!(node_b.storage().get_item(local_uuid).unwrap().is_none());

    // 4. get_paste_item returns full text, HTML, tags, pinned flag
    let get_resp: JsonRpcResponse = client
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "get_paste_item",
                "arguments": { "item_id": seeded.id.to_string() }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let (item_json, is_err) = parse_tool_payload(&get_resp);
    assert!(!is_err);
    assert_eq!(item_json["text"], "Quarterly architecture blueprint");
    assert_eq!(item_json["html"], "<h1>Quarterly architecture blueprint</h1>");
    assert_eq!(item_json["pinned"], true);

    // 5. search_clipboard supports FTS5 query and pinned_only filter
    let search_pinned: JsonRpcResponse = client
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "search_clipboard",
                "arguments": { "pinned_only": true, "limit": 10 }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let (pinned_res, is_err) = parse_tool_payload(&search_pinned);
    assert!(!is_err);
    assert_eq!(pinned_res["count"], 1);
    assert_eq!(pinned_res["items"][0]["id"], seeded.id.to_string());

    // 6. list_tags aggregates across all items
    let tags_resp: JsonRpcResponse = client
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": { "name": "list_tags", "arguments": {} }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let (tags_json, is_err) = parse_tool_payload(&tags_resp);
    assert!(!is_err);
    assert_eq!(tags_json["tags"]["arch"], 1);
    assert_eq!(tags_json["tags"]["draft"], 1);
    assert_eq!(tags_json["tags"]["release"], 1);

    // 7. clipboard_stats reflects live Circle member count & item counts
    let stats_resp: JsonRpcResponse = client
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": { "name": "clipboard_stats", "arguments": {} }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let (stats_json, is_err) = parse_tool_payload(&stats_resp);
    assert!(!is_err);
    assert_eq!(stats_json["device_id"], node_a.device_id().to_hex());
    assert_eq!(stats_json["total_items"], 3);
    assert_eq!(stats_json["pinned_items"], 1);
    assert_eq!(stats_json["circle_members"], 2);

    // 8. Unauthorized request & untrusted Origin rejected
    let unauth = client
        .post(&url)
        .json(&json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status().as_u16(), 401);

    let bad_origin = client
        .post(&url)
        .bearer_auth(&token)
        .header("Origin", "https://attacker.invalid")
        .json(&json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/list" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_origin.status().as_u16(), 403);

    server.shutdown();
    node_a.shutdown();
    node_b.shutdown();
}

#[tokio::test]
async fn e2e_mcp_binary_stdio_roundtrip_against_real_storage() {
    let dir = tempdir().unwrap();
    let mcp_bin = env!("CARGO_BIN_EXE_unisync-mcp");

    let mut child = Command::new(mcp_bin)
        .arg("--data-dir")
        .arg(dir.path())
        .arg("--stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn unisync-mcp --stdio");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    async fn rpc(
        stdin: &mut tokio::process::ChildStdin,
        stdout: &mut BufReader<tokio::process::ChildStdout>,
        req: Value,
    ) -> JsonRpcResponse {
        let mut line = serde_json::to_string(&req).unwrap();
        line.push('\n');
        stdin.write_all(line.as_bytes()).await.unwrap();
        stdin.flush().await.unwrap();
        let mut resp_line = String::new();
        timeout(Duration::from_secs(10), stdout.read_line(&mut resp_line))
            .await
            .expect("stdio response timeout")
            .expect("read stdio line");
        serde_json::from_str(resp_line.trim()).expect("valid JSON-RPC response")
    }

    // 1. initialize
    let init = rpc(
        &mut stdin,
        &mut stdout,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
    )
    .await;
    assert_eq!(
        init.result.as_ref().unwrap()["serverInfo"]["name"],
        "unisync-mcp"
    );

    // 2. tools/list
    let listed = rpc(
        &mut stdin,
        &mut stdout,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .await;
    assert_eq!(listed.result.as_ref().unwrap()["tools"].as_array().unwrap().len(), 5);

    // 3. add_to_clipboard -> search_clipboard -> get_paste_item -> list_tags -> clipboard_stats
    let added = rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "add_to_clipboard",
                "arguments": {
                    "text": "Stdio binary E2E verification payload",
                    "tags": ["stdio-e2e", "verified"]
                }
            }
        }),
    )
    .await;
    let (added_json, is_err) = parse_tool_payload(&added);
    assert!(!is_err);
    let item_id = added_json["id"].as_str().unwrap().to_string();

    let found = rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "search_clipboard",
                "arguments": { "query": "verification" }
            }
        }),
    )
    .await;
    let (found_json, is_err) = parse_tool_payload(&found);
    assert!(!is_err);
    assert_eq!(found_json["count"], 1);
    assert_eq!(found_json["items"][0]["id"], item_id);

    let fetched = rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "get_paste_item",
                "arguments": { "item_id": item_id }
            }
        }),
    )
    .await;
    let (fetched_json, is_err) = parse_tool_payload(&fetched);
    assert!(!is_err);
    assert_eq!(fetched_json["text"], "Stdio binary E2E verification payload");

    let stats = rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "clipboard_stats", "arguments": {} }
        }),
    )
    .await;
    let (stats_json, is_err) = parse_tool_payload(&stats);
    assert!(!is_err);
    assert_eq!(stats_json["total_items"], 1);

    // Close stdin -> unisync-mcp exits cleanly with status 0
    drop(stdin);
    let status = timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("mcp stdio clean exit timeout")
        .expect("wait child");
    assert!(status.success(), "expected clean exit, got {status:?}");
}
