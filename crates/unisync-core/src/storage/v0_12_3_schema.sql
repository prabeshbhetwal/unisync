-- Unmodified schema SQL from v0.12.3 crates/unisync-core/src/storage.rs (init_schema).
PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 10000;

            CREATE TABLE IF NOT EXISTS paste_items (
                id TEXT PRIMARY KEY,
                origin_device_id TEXT NOT NULL,
                created_phys_ms INTEGER NOT NULL,
                created_logical INTEGER NOT NULL,
                created_node_id TEXT NOT NULL,
                updated_phys_ms INTEGER NOT NULL,
                updated_logical INTEGER NOT NULL,
                updated_node_id TEXT NOT NULL,
                primary_type INTEGER NOT NULL,
                content_hash BLOB NOT NULL,
                source_app_id TEXT,
                source_app_name TEXT,
                is_code_snippet INTEGER NOT NULL DEFAULT 0,
                is_pinned INTEGER NOT NULL DEFAULT 0,
                is_deleted INTEGER NOT NULL DEFAULT 0,
                local_only_deleted INTEGER NOT NULL DEFAULT 0,
                deleted_at_ms INTEGER,
                total_size_bytes INTEGER NOT NULL DEFAULT 0,
                expires_at_ms INTEGER,
                is_otp INTEGER NOT NULL DEFAULT 0,
                otp_normalized_code TEXT,
                space_id INTEGER NOT NULL DEFAULT 0,
                is_bridged INTEGER NOT NULL DEFAULT 0,
                received_bridge INTEGER NOT NULL DEFAULT 0,
                record_cbor BLOB NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_paste_updated
                ON paste_items (is_deleted, local_only_deleted, is_pinned DESC, updated_phys_ms DESC, updated_logical DESC, id DESC);

            CREATE INDEX IF NOT EXISTS idx_paste_dedup
                ON paste_items (content_hash, primary_type, created_phys_ms DESC);

            CREATE INDEX IF NOT EXISTS idx_paste_origin_hlc
                ON paste_items (origin_device_id, updated_phys_ms, updated_logical);

            CREATE INDEX IF NOT EXISTS idx_paste_expires
                ON paste_items (expires_at_ms) WHERE expires_at_ms IS NOT NULL;

            -- Descriptions belong to the local clipboard, never the shareable PasteRecord.
            CREATE TABLE IF NOT EXISTS clipboard_descriptions (
                item_id TEXT PRIMARY KEY REFERENCES paste_items(id) ON DELETE CASCADE,
                description TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS paste_representations (
                item_id TEXT NOT NULL REFERENCES paste_items(id) ON DELETE CASCADE,
                rep_index INTEGER NOT NULL,
                rep_type INTEGER NOT NULL,
                mime_type TEXT NOT NULL,
                blob_hash BLOB,
                local_ref_path TEXT,
                size_bytes INTEGER NOT NULL,
                PRIMARY KEY (item_id, rep_index)
            );

            CREATE INDEX IF NOT EXISTS idx_rep_blob_hash ON paste_representations(blob_hash);

            CREATE TABLE IF NOT EXISTS component_sources (
                item_id TEXT NOT NULL REFERENCES paste_items(id) ON DELETE CASCADE,
                hash BLOB NOT NULL,
                path TEXT NOT NULL,
                PRIMARY KEY (item_id, hash, path)
            );
            CREATE INDEX IF NOT EXISTS idx_component_hash ON component_sources(hash);
            CREATE INDEX IF NOT EXISTS idx_component_path ON component_sources(path);

            CREATE TABLE IF NOT EXISTS manifest_hashes (
                item_id TEXT NOT NULL REFERENCES paste_items(id) ON DELETE CASCADE,
                blob_hash BLOB NOT NULL,
                PRIMARY KEY (item_id, blob_hash)
            );
            CREATE INDEX IF NOT EXISTS idx_manifest_hash ON manifest_hashes(blob_hash);
            CREATE VIEW IF NOT EXISTS item_blob_hashes AS
                SELECT item_id, blob_hash FROM paste_representations WHERE blob_hash IS NOT NULL
                UNION ALL SELECT item_id, blob_hash FROM manifest_hashes;

            CREATE TABLE IF NOT EXISTS item_tags (
                item_id TEXT NOT NULL REFERENCES paste_items(id) ON DELETE CASCADE,
                tag TEXT NOT NULL,
                PRIMARY KEY (item_id, tag)
            );

            CREATE INDEX IF NOT EXISTS idx_item_tags_tag ON item_tags(tag);

            CREATE VIRTUAL TABLE IF NOT EXISTS paste_fts USING fts5(
                item_id UNINDEXED,
                search_text,
                tags_text,
                source_app
            );

            CREATE TABLE IF NOT EXISTS circle_state (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                circle_id TEXT NOT NULL,
                epoch INTEGER NOT NULL,
                snapshot_cbor BLOB NOT NULL
            );

            -- Device-local only. Never serialized into a Circle snapshot, backup or replica.
            CREATE TABLE IF NOT EXISTS remote_peers (
                local_id TEXT NOT NULL,
                peer_id TEXT PRIMARY KEY,
                circle_id TEXT NOT NULL,
                grant_json TEXT,
                snapshot_json TEXT
            );

            CREATE TABLE IF NOT EXISTS peer_cursors (
                origin_device_id TEXT PRIMARY KEY,
                max_phys_ms INTEGER NOT NULL,
                max_logical INTEGER NOT NULL,
                max_node_id TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS durable_tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                status TEXT NOT NULL,
                payload_cbor BLOB NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                next_run_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_tasks_due
                ON durable_tasks (status, next_run_at_ms);

            CREATE TABLE IF NOT EXISTS replica_state (
                item_id TEXT PRIMARY KEY,
                circle_id TEXT NOT NULL,
                scope INTEGER NOT NULL,
                digest BLOB NOT NULL,
                state_cbor BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS replica_evictions (
                item_id TEXT PRIMARY KEY
            );
            CREATE TABLE IF NOT EXISTS replica_ack (
                peer_id TEXT NOT NULL,
                item_id TEXT NOT NULL,
                digest BLOB NOT NULL,
                PRIMARY KEY(peer_id, item_id)
            );
            CREATE TABLE IF NOT EXISTS replica_pending (
                item_id TEXT NOT NULL,
                field INTEGER NOT NULL,
                mutation_cbor BLOB NOT NULL,
                PRIMARY KEY(item_id, field)
            );
            CREATE TABLE IF NOT EXISTS replica_live_offer (
                peer_id TEXT NOT NULL,
                item_id TEXT NOT NULL,
                capture_id TEXT NOT NULL,
                expires_ms INTEGER NOT NULL,
                next_attempt_ms INTEGER NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(peer_id, item_id)
            );
            CREATE INDEX IF NOT EXISTS idx_live_offer_item ON replica_live_offer(item_id);
            CREATE TABLE IF NOT EXISTS replica_live_receipt (
                circle_id TEXT NOT NULL,
                origin_id TEXT NOT NULL,
                capture_cbor BLOB NOT NULL,
                PRIMARY KEY(circle_id, origin_id)
            );
            CREATE TABLE IF NOT EXISTS browser_relay_offer (
                item_id TEXT PRIMARY KEY,
                capture_id TEXT NOT NULL,
                relay_key TEXT NOT NULL,
                next_attempt_ms INTEGER NOT NULL,
                expires_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS legacy_blob_item (
                item_id TEXT PRIMARY KEY,
                circle_id TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS legacy_blob_peer (
                circle_id TEXT NOT NULL,
                peer_id TEXT NOT NULL,
                PRIMARY KEY(circle_id, peer_id)
            );
            CREATE TABLE IF NOT EXISTS mailbox_upload (
                route TEXT NOT NULL,
                item_id TEXT NOT NULL,
                digest BLOB NOT NULL,
                sent_at INTEGER NOT NULL,
                PRIMARY KEY(route, item_id)
            );
            CREATE TABLE IF NOT EXISTS mailbox_checkpoint (
                route TEXT PRIMARY KEY,
                sequence INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS kv_config (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS clipboard_downloads (
                item_id TEXT PRIMARY KEY REFERENCES paste_items(id) ON DELETE CASCADE,
                next_attempt_ms INTEGER,
                attempts INTEGER NOT NULL DEFAULT 0,
                kept_offline INTEGER NOT NULL DEFAULT 0,
                cached_bytes INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS device_tab_prefs (
                device_id TEXT PRIMARY KEY,
                local_alias TEXT,
                color_slot INTEGER CHECK (color_slot IS NULL OR (color_slot >= 0 AND color_slot <= 7)),
                is_pinned_tab INTEGER NOT NULL DEFAULT 0,
                pin_order INTEGER,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS device_directory_cache (
                device_id TEXT PRIMARY KEY,
                last_known_name TEXT NOT NULL,
                platform INTEGER NOT NULL,
                is_revoked INTEGER NOT NULL DEFAULT 0,
                revoked_at_ms INTEGER,
                last_seen_ms INTEGER
            );

            CREATE TABLE IF NOT EXISTS space_routing_rules (
                rule_id TEXT PRIMARY KEY,
                match_kind TEXT NOT NULL CHECK (match_kind IN ('app_id','domain','browser_profile','wifi_ssid','os_focus','schedule')),
                pattern TEXT NOT NULL,
                target_space INTEGER NOT NULL,
                priority INTEGER NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1
            );

            CREATE INDEX IF NOT EXISTS idx_space_routing_rules_priority
                ON space_routing_rules (enabled, priority ASC, rule_id ASC);
