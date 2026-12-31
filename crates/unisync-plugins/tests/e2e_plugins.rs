use std::fs;
use std::path::Path;
use tempfile::tempdir;
use unisync_plugins::{
    PluginAction, PluginError, PluginHost, PluginInput, PluginManifest,
};
use unisync_protocol::{DeviceId, HlcTimestamp, PasteRecord, PasteRepresentation, PasteType};

fn write_plugin(
    plugins_dir: &Path,
    id: &str,
    version: &str,
    script_name: &str,
    script_body: &str,
    timeout_secs: Option<u64>,
) {
    let dir = plugins_dir.join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(script_name), script_body).unwrap();
    let manifest = PluginManifest {
        id: id.into(),
        name: format!("Plugin {id}"),
        version: version.into(),
        description: format!("E2E test plugin {id}"),
        command: "node".into(),
        args: vec![script_name.into()],
        supported_types: vec!["Text".into(), "Html".into()],
        timeout_secs,
    };
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
}

fn make_paste_record(text: &str, html: Option<&str>, tags: Vec<&str>) -> PasteRecord {
    let dev = DeviceId([0x42; 16]);
    let hlc = HlcTimestamp::new(1_750_000_000_000, 1, dev);
    let text_bytes = text.as_bytes().to_vec();
    let hash = *blake3::hash(&text_bytes).as_bytes();
    let mut reps = vec![PasteRepresentation {
        rep_type: PasteType::Text,
        mime_type: "text/plain; charset=utf-8".into(),
        inline_data: Some(text_bytes.clone()),
        blob_ref: None,
        size_bytes: text_bytes.len() as u64,
    }];
    let mut total_size = text_bytes.len() as u64;
    if let Some(h) = html {
        let hb = h.as_bytes().to_vec();
        total_size += hb.len() as u64;
        reps.push(PasteRepresentation {
            rep_type: PasteType::Html,
            mime_type: "text/html".into(),
            inline_data: Some(hb.clone()),
            blob_ref: None,
            size_bytes: hb.len() as u64,
        });
    }
    PasteRecord {
        id: serde_json::from_str("\"01940000-0000-7000-8000-000000000042\"").unwrap(),
        origin_device_id: dev,
        created_hlc: hlc,
        updated_hlc: hlc,
        copied_hlc: None,
        primary_type: if html.is_some() {
            PasteType::Html
        } else {
            PasteType::Text
        },
        content_hash: hash,
        representations: reps,
        source_app_id: Some("com.unisync.test".into()),
        source_app_name: Some("UniSyncTest".into()),
        is_code_snippet: true,
        code_language: Some("rust".into()),
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: tags.into_iter().map(str::to_string).collect(),
        ocr_text: None,
        url_title: None,
        total_size_bytes: total_size,
        expires_at_ms: None,
        relay_seen: vec![dev],
        otp_info: None,
    }
}

#[tokio::test]
async fn e2e_plugin_full_lifecycle_all_actions_revoke_and_reapprove() {
    let root = tempdir().unwrap();
    let plugins_dir = root.path().join("plugins");
    let approvals_path = root.path().join("approvals.json");

    // 1. ReplaceClipboard plugin (preserves & transforms both text and html from PasteRecord)
    write_plugin(
        &plugins_dir,
        "format-upper",
        "1.0.0",
        "index.js",
        r#"
const fs = require('fs');
const input = JSON.parse(fs.readFileSync(0, 'utf8'));
const out = {
  action: 'replaceClipboard',
  text: `[${input.code_language || 'plain'}] ${(input.text || '').toUpperCase()}`,
  html: input.html ? `<div class="fmt">${input.html}</div>` : null,
};
process.stdout.write(JSON.stringify(out));
"#,
        Some(10),
    );

    // 2. NewPaste plugin (adds tags derived from input)
    write_plugin(
        &plugins_dir,
        "summary-paste",
        "1.0.0",
        "index.js",
        r#"
const fs = require('fs');
const input = JSON.parse(fs.readFileSync(0, 'utf8'));
process.stdout.write(JSON.stringify({
  action: 'newPaste',
  text: `Summary(${input.primary_type}): ${(input.text || '').slice(0, 16)}`,
  html: '<p>Summary</p>',
  tags: [...(input.tags || []), 'plugin-generated'],
}));
"#,
        Some(10),
    );

    // 3. Notification plugin
    write_plugin(
        &plugins_dir,
        "notify-item",
        "1.0.0",
        "index.js",
        r#"
const fs = require('fs');
const input = JSON.parse(fs.readFileSync(0, 'utf8'));
process.stdout.write(JSON.stringify({
  action: 'notification',
  title: `From ${input.source_app || 'unknown'}`,
  body: `Item ${input.item_id} (${(input.text || '').length} chars)`,
}));
"#,
        Some(10),
    );

    // 4. OpenUrl plugin (switches between safe HTTPS and unsafe javascript:/file: based on input text)
    write_plugin(
        &plugins_dir,
        "url-router",
        "1.0.0",
        "index.js",
        r#"
const fs = require('fs');
const input = JSON.parse(fs.readFileSync(0, 'utf8'));
const url = (input.text || '').includes('EVIL')
  ? 'file:///etc/passwd'
  : 'https://docs.unisync.dev/search?q=clipboard';
process.stdout.write(JSON.stringify({ action: 'openUrl', url }));
"#,
        Some(10),
    );

    // 5. NoOp plugin
    write_plugin(
        &plugins_dir,
        "noop-audit",
        "1.0.0",
        "index.js",
        r#"process.stdout.write(JSON.stringify({ action: 'noOp' }));"#,
        Some(10),
    );

    // Also drop a malformed plugin folder to prove discover() skips broken plugins cleanly
    let broken_dir = plugins_dir.join("broken-manifest");
    fs::create_dir_all(&broken_dir).unwrap();
    fs::write(broken_dir.join("manifest.json"), "{ invalid json").unwrap();

    let host = PluginHost::new(plugins_dir.clone(), approvals_path.clone());

    // Discover all 5 valid plugins in sorted order
    let discovered = host.discover().unwrap();
    let ids: Vec<&str> = discovered.iter().map(|p| p.manifest.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "format-upper",
            "noop-audit",
            "notify-item",
            "summary-paste",
            "url-router"
        ]
    );

    // Build PluginInput directly from a real PasteRecord
    let record = make_paste_record("fn main() { println!(\"hi\"); }", Some("<b>hi</b>"), vec!["dev"]);
    let input = PluginInput::from_record(&record);

    // Every plugin starts unapproved and refuses execution
    for plugin in &discovered {
        assert!(matches!(
            host.check_approval(&plugin.manifest),
            Err(PluginError::NotApproved(_))
        ));
        assert!(matches!(
            host.run_plugin(&plugin.manifest.id, &input).await,
            Err(PluginError::NotApproved(_))
        ));
    }

    // Wrong version passed to approve() is rejected
    assert!(matches!(
        host.approve("format-upper", "9.9.9"),
        Err(PluginError::VersionChangedRequiresReapproval { .. })
    ));

    // Approve all 5 plugins and verify every PluginAction variant live
    for plugin in &discovered {
        host.approve(&plugin.manifest.id, &plugin.manifest.version)
            .unwrap();
        assert!(host.check_approval(&plugin.manifest).is_ok());
    }

    let replaced = host.run_plugin("format-upper", &input).await.unwrap();
    assert_eq!(
        replaced,
        PluginAction::ReplaceClipboard {
            text: "[rust] FN MAIN() { PRINTLN!(\"HI\"); }".into(),
            html: Some("<div class=\"fmt\"><b>hi</b></div>".into()),
        }
    );

    let new_paste = host.run_plugin("summary-paste", &input).await.unwrap();
    assert_eq!(
        new_paste,
        PluginAction::NewPaste {
            text: "Summary(Html): fn main() { prin".into(),
            html: Some("<p>Summary</p>".into()),
            tags: vec!["dev".into(), "plugin-generated".into()],
        }
    );

    let notif = host.run_plugin("notify-item", &input).await.unwrap();
    assert_eq!(
        notif,
        PluginAction::Notification {
            title: "From UniSyncTest".into(),
            body: format!("Item {} (29 chars)", record.id),
        }
    );

    let open_ok = host.run_plugin("url-router", &input).await.unwrap();
    assert_eq!(
        open_ok,
        PluginAction::OpenUrl {
            url: "https://docs.unisync.dev/search?q=clipboard".into(),
        }
    );

    // Unsafe OpenUrl output from an approved plugin is blocked by output validator
    let mut evil_input = input.clone();
    evil_input.text = Some("EVIL".into());
    assert!(matches!(
        host.run_plugin("url-router", &evil_input).await,
        Err(PluginError::UnsafeOutput(_))
    ));

    let noop = host.run_plugin("noop-audit", &input).await.unwrap();
    assert_eq!(noop, PluginAction::NoOp);

    // Revoke approval -> immediately blocked, then re-approve -> works again
    host.revoke("format-upper").unwrap();
    assert!(matches!(
        host.run_plugin("format-upper", &input).await,
        Err(PluginError::NotApproved(_))
    ));
    host.approve("format-upper", "1.0.0").unwrap();
    assert!(host.run_plugin("format-upper", &input).await.is_ok());

    // Silent on-disk modification invalidates BLAKE3 tree digest -> blocked until re-approved
    fs::write(
        plugins_dir.join("noop-audit").join("extra.txt"),
        "tampered payload",
    )
    .unwrap();
    assert!(matches!(
        host.run_plugin("noop-audit", &input).await,
        Err(PluginError::VersionChangedRequiresReapproval { .. })
    ));
    host.approve("noop-audit", "1.0.0").unwrap();
    assert_eq!(
        host.run_plugin("noop-audit", &input).await.unwrap(),
        PluginAction::NoOp
    );
}

#[tokio::test]
async fn e2e_plugin_failure_timeout_and_sanitized_env_enforcement() {
    let root = tempdir().unwrap();
    let plugins_dir = root.path().join("plugins");
    let approvals_path = root.path().join("approvals.json");

    write_plugin(
        &plugins_dir,
        "fail-nonzero",
        "1.0.0",
        "fail.js",
        r#"
process.stderr.write('boom from plugin stderr');
process.exit(42);
"#,
        Some(5),
    );

    write_plugin(
        &plugins_dir,
        "slow-timeout",
        "1.0.0",
        "slow.js",
        r#"setTimeout(() => process.stdout.write('{"action":"noOp"}'), 30000);"#,
        Some(1),
    );

    write_plugin(
        &plugins_dir,
        "env-audit",
        "1.0.0",
        "env.js",
        r#"
const pathVal = process.env.PATH || process.env.Path || '';
const report = {
  manifest_dir: process.env.CARGO_MANIFEST_DIR === undefined ? null : process.env.CARGO_MANIFEST_DIR,
  pkg_name: process.env.CARGO_PKG_NAME === undefined ? null : process.env.CARGO_PKG_NAME,
  has_path: pathVal.length > 0,
};
process.stdout.write(JSON.stringify({ action: 'replaceClipboard', text: JSON.stringify(report) }));
"#,
        Some(10),
    );

    let host = PluginHost::new(plugins_dir, approvals_path);
    host.approve("fail-nonzero", "1.0.0").unwrap();
    host.approve("slow-timeout", "1.0.0").unwrap();
    host.approve("env-audit", "1.0.0").unwrap();

    let rec = make_paste_record("probe", None, vec![]);
    let input = PluginInput::from_record(&rec);

    // Verify disallowed parent env vars exist in this cargo test process, then confirm the
    // plugin child receives a sanitized env (disallowed vars stripped, allowlisted PATH preserved).
    assert!(
        std::env::var("CARGO_MANIFEST_DIR").is_ok(),
        "expected CARGO_MANIFEST_DIR in parent cargo test env"
    );
    assert!(
        std::env::var("CARGO_PKG_NAME").is_ok(),
        "expected CARGO_PKG_NAME in parent cargo test env"
    );
    match host.run_plugin("env-audit", &input).await.unwrap() {
        PluginAction::ReplaceClipboard { text, html } => {
            assert!(html.is_none());
            let report: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert!(
                report["manifest_dir"].is_null(),
                "disallowed CARGO_MANIFEST_DIR leaked into plugin: {report}"
            );
            assert!(
                report["pkg_name"].is_null(),
                "disallowed CARGO_PKG_NAME leaked into plugin: {report}"
            );
            assert_eq!(
                report["has_path"], true,
                "allowlisted PATH must be preserved in plugin env: {report}"
            );
        }
        other => panic!("expected ReplaceClipboard from env-audit, got {other:?}"),
    }

    // Non-zero exit captures exit code + stderr
    match host.run_plugin("fail-nonzero", &input).await {
        Err(PluginError::ProcessFailed { id, code, stderr }) => {
            assert_eq!(id, "fail-nonzero");
            assert_eq!(code, Some(42));
            assert!(stderr.contains("boom from plugin stderr"), "stderr={stderr}");
        }
        other => panic!("expected ProcessFailed, got {other:?}"),
    }

    // Timeout terminates child process tree promptly
    let err = host.run_plugin("slow-timeout", &input).await.unwrap_err();
    assert!(matches!(err, PluginError::TimedOut(ref id, 1) if id == "slow-timeout"));

    // Non-existent plugin returns NotFound
    assert!(matches!(
        host.run_plugin("does-not-exist", &input).await,
        Err(PluginError::NotFound(_))
    ));
}
