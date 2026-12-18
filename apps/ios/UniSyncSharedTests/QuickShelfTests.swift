import XCTest

final class QuickShelfTests: XCTestCase {

    // MARK: - Synthetic Fixtures (Zero Private Data, Zero Real Pasteboard)

    private enum Fixtures {
        static let selfDeviceHex = "aaaa0000000000000000000000000001"
        static let workLaptopHex = "bbbb0000000000000000000000000002"
        static let personalTabletHex = "cccc0000000000000000000000000003"
        static let teamPeerHex = "dddd0000000000000000000000000004"
        static let extraTeamPeerHex = "eeee0000000000000000000000000005"
        static let teamCircleHex = "11110000000000000000000000000001"
        static let teamMemberHex = "22220000000000000000000000000001"

        static let clipWorkId = "10000000-0000-4000-8000-000000000001"
        static let clipPersonalId = "10000000-0000-4000-8000-000000000002"
        static let clipOtpId = "10000000-0000-4000-8000-000000000003"
        static let teamInboxItemId = "20000000-0000-4000-8000-000000000001"

        static func spacesInfoDict(enabled: Bool, activeScope: String, workSafe: Bool) -> [String: Any] {
            let effective = (enabled && workSafe) ? "work" : activeScope
            return [
                "enabled": enabled,
                "active_scope": activeScope,
                "effective_scope": effective,
                "work_safe": workSafe,
                "personal_locked": enabled && workSafe,
                "auto_detect_app_space": false,
                "require_biometric_personal_unlock": false,
                "device_roles": [
                    selfDeviceHex: "dual",
                    workLaptopHex: "work",
                    personalTabletHex: "personal",
                ],
                "routing_rules": [],
            ]
        }

        static func stateDict(
            spacesEnabled: Bool,
            activeSpace: String,
            workSafe: Bool,
            defaultTab: String = "all",
            tabOrder: [String] = [],
            hiddenDeviceIds: [String] = []
        ) -> [String: Any] {
            let effective = (spacesEnabled && workSafe) ? "work" : activeSpace
            let hiddenSet = Set(hiddenDeviceIds)
            return [
                "local_device_id": selfDeviceHex,
                "devices": [
                    [
                        "device_id": selfDeviceHex,
                        "display_name": "My iPhone",
                        "raw_device_name": "My iPhone",
                        "local_alias": NSNull(),
                        "platform": "iOS",
                        "is_self": true,
                        "online": true,
                        "is_revoked": false,
                        "is_pinned_tab": false,
                        "pin_order": NSNull(),
                        "is_hidden": hiddenSet.contains(selfDeviceHex),
                        "order_index": NSNull(),
                        "color_slot": 0,
                        "space_role": "dual",
                        "total_clips": 2,
                        "clips_24h": 2,
                        "has_active_otp": true,
                        "last_clip_ms": 1_740_000_000_000,
                        "last_seen_ms": 1_740_000_000_000,
                        "latency_ms": NSNull(),
                        "score": 10.0,
                        "tab_kind": "personal",
                    ],
                    [
                        "device_id": workLaptopHex,
                        "display_name": "WorkBook",
                        "raw_device_name": "WorkBook",
                        "local_alias": NSNull(),
                        "platform": "macOS",
                        "is_self": false,
                        "online": true,
                        "is_revoked": false,
                        "is_pinned_tab": true,
                        "pin_order": 0,
                        "is_hidden": hiddenSet.contains(workLaptopHex),
                        "order_index": 0,
                        "color_slot": 1,
                        "space_role": "work",
                        "total_clips": 5,
                        "clips_24h": 3,
                        "has_active_otp": false,
                        "last_clip_ms": 1_740_000_000_000,
                        "last_seen_ms": 1_740_000_000_000,
                        "latency_ms": 2.4,
                        "score": 8.5,
                        "tab_kind": "personal",
                    ],
                    [
                        "device_id": personalTabletHex,
                        "display_name": "Personal iPad",
                        "raw_device_name": "Personal iPad",
                        "local_alias": NSNull(),
                        "platform": "iPadOS",
                        "is_self": false,
                        "online": false,
                        "is_revoked": false,
                        "is_pinned_tab": false,
                        "pin_order": NSNull(),
                        "is_hidden": hiddenSet.contains(personalTabletHex),
                        "order_index": 2,
                        "color_slot": 2,
                        "space_role": "personal",
                        "total_clips": 1,
                        "clips_24h": 0,
                        "has_active_otp": false,
                        "last_clip_ms": 1_739_900_000_000,
                        "last_seen_ms": 1_739_950_000_000,
                        "latency_ms": NSNull(),
                        "score": 1.2,
                        "tab_kind": "personal",
                    ],
                ],
                "zero_clip_devices": [],
                "archived_devices": [],
                "team_devices": (spacesEnabled && effective == "personal") ? [] : [
                    [
                        "device_id": teamPeerHex,
                        "display_name": "Teammate Mac",
                        "raw_device_name": "Teammate Mac",
                        "local_alias": NSNull(),
                        "platform": "macOS",
                        "is_self": false,
                        "online": true,
                        "is_pinned_tab": false,
                        "pin_order": NSNull(),
                        "is_hidden": hiddenSet.contains(teamPeerHex),
                        "order_index": NSNull(),
                        "color_slot": 6,
                        "space_role": "work",
                        "latency_ms": 4.2,
                        "team_id": teamCircleHex,
                        "team_name": "Engineering",
                        "team_monogram": "EN",
                        "member_id": teamMemberHex,
                        "member_name": "Alex Rivera",
                        "inbox_item_count": 1,
                        "tab_kind": "team",
                    ]
                ],
                "active_team_circles_count": 1,
                "unread_team_inbox_count": 1,
                "pinned_count": 1,
                "total_personal_clips": 2,
                "spaces": spacesInfoDict(enabled: spacesEnabled, activeScope: activeSpace, workSafe: workSafe),
                "spaces_enabled": spacesEnabled,
                "active_space": activeSpace,
                "effective_space": effective,
                "work_safe": workSafe,
                "prefs": [
                    "default_tab": defaultTab,
                    "tab_order": tabOrder,
                    "hidden_device_ids": hiddenDeviceIds,
                    "device_prefs": [],
                ],
            ]
        }

        static func queryDict(
            tab: String,
            tabKind: String,
            query: String = "",
            typeFilter: String = "all",
            effectiveSpace: String = "both",
            spacesEnabled: Bool = false,
            workSafe: Bool = false,
            items: [[String: Any]] = [],
            activeOtps: [[String: Any]] = [],
            teamItems: [[String: Any]] = [],
            nextCursor: String? = nil,
            hasMore: Bool = false,
            totalHits: Int? = nil,
            tabHits: Int? = nil,
            pinnedHits: Int = 1,
            teamHits: Int = 1,
            deviceHits: [[String: Any]] = [],
            remoteHits: [[String: Any]] = [],
            remoteHitTotal: Int = 0
        ) -> [String: Any] {
            [
                "tab": tab,
                "tab_kind": tabKind,
                "query": query,
                "type_filter": typeFilter,
                "effective_space": effectiveSpace,
                "spaces_enabled": spacesEnabled,
                "work_safe": workSafe,
                "items": items,
                "active_otps": activeOtps,
                "team_items": teamItems,
                "next_cursor": nextCursor ?? NSNull(),
                "has_more": hasMore,
                "total_hits": totalHits ?? items.count,
                "tab_hits": tabHits ?? items.count,
                "pinned_hits": pinnedHits,
                "team_hits": teamHits,
                "device_hits": deviceHits,
                "remote_hits": remoteHits,
                "remote_hit_total": remoteHitTotal,
            ]
        }

        static func workUrlClipDict() -> [String: Any] {
            [
                "id": clipWorkId,
                "origin_device_id": workLaptopHex,
                "origin_device_name": "WorkBook",
                "created_ms": 1_740_000_000_000,
                "updated_ms": 1_740_000_010_000,
                "updated_device_id": workLaptopHex,
                "primary_type": "Url",
                "preview_text": "https://example.org/docs?utm_source=test",
                "clipboard_html": NSNull(),
                "source_app_id": "com.example.browser",
                "source_app_name": "Browser",
                "is_code_snippet": false,
                "code_language": NSNull(),
                "color_info": NSNull(),
                "is_pinned": true,
                "kept_offline": false,
                "gated_peer_ids": [],
                "acked_peer_ids": [selfDeviceHex],
                "tags": ["release"],
                "ocr_text": NSNull(),
                "url_title": "Synthetic Docs",
                "total_size_bytes": 40,
                "file_name": NSNull(),
                "file_entries": [],
                "image_width": NSNull(),
                "image_height": NSNull(),
                "thumbnail_b64": NSNull(),
                "mime_type": "text/plain",
                "blob_cached": true,
                "blob_cached_locally": true,
                "expires_at_ms": NSNull(),
                "otp_info": NSNull(),
                "smart_lens": "web_contacts",
                "detected_entities": [],
                "space_id": "work",
                "is_bridged": false,
                "bridged_expires_at_ms": NSNull(),
            ]
        }

        static func personalColorClipDict() -> [String: Any] {
            [
                "id": clipPersonalId,
                "origin_device_id": personalTabletHex,
                "origin_device_name": "Personal iPad",
                "created_ms": 1_739_999_000_000,
                "updated_ms": 1_739_999_000_000,
                "updated_device_id": NSNull(),
                "primary_type": "Color",
                "preview_text": "#2563EB",
                "clipboard_html": NSNull(),
                "source_app_id": NSNull(),
                "source_app_name": "Palette",
                "is_code_snippet": false,
                "code_language": NSNull(),
                "color_info": ["r": 37, "g": 99, "b": 235, "a": 255, "hex": "#2563EB"],
                "is_pinned": false,
                "kept_offline": false,
                "gated_peer_ids": [],
                "acked_peer_ids": [],
                "tags": [],
                "ocr_text": NSNull(),
                "url_title": NSNull(),
                "total_size_bytes": 7,
                "file_name": NSNull(),
                "file_entries": [],
                "image_width": NSNull(),
                "image_height": NSNull(),
                "thumbnail_b64": NSNull(),
                "mime_type": "text/plain",
                "blob_cached": true,
                "blob_cached_locally": true,
                "expires_at_ms": NSNull(),
                "otp_info": NSNull(),
                "smart_lens": "dev_design",
                "detected_entities": [],
                "space_id": "personal",
                "is_bridged": false,
                "bridged_expires_at_ms": NSNull(),
            ]
        }

        static func otpClipDict() -> [String: Any] {
            let futureMs = UInt64((Date().timeIntervalSince1970 + 240) * 1000)
            return [
                "id": clipOtpId,
                "origin_device_id": selfDeviceHex,
                "origin_device_name": "My iPhone",
                "created_ms": 1_740_000_020_000,
                "updated_ms": 1_740_000_020_000,
                "updated_device_id": selfDeviceHex,
                "primary_type": "Text",
                "preview_text": "739204",
                "clipboard_html": NSNull(),
                "source_app_id": NSNull(),
                "source_app_name": "Messages",
                "is_code_snippet": false,
                "code_language": NSNull(),
                "color_info": NSNull(),
                "is_pinned": false,
                "kept_offline": false,
                "gated_peer_ids": [],
                "acked_peer_ids": [],
                "tags": [],
                "ocr_text": NSNull(),
                "url_title": NSNull(),
                "total_size_bytes": 6,
                "file_name": NSNull(),
                "file_entries": [],
                "image_width": NSNull(),
                "image_height": NSNull(),
                "thumbnail_b64": NSNull(),
                "mime_type": "text/plain",
                "blob_cached": true,
                "blob_cached_locally": true,
                "expires_at_ms": futureMs,
                "otp_info": [
                    "code": "739204",
                    "normalized_code": "739204",
                    "service_name": "ExampleAuth",
                    "domain_hint": "example.org",
                    "channel": "sms",
                    "sender_label": "ExampleAuth",
                    "confidence": 95,
                    "consumed_at_ms": NSNull(),
                ],
                "smart_lens": "codes",
                "detected_entities": [],
                "space_id": "work",
                "is_bridged": false,
                "bridged_expires_at_ms": NSNull(),
            ]
        }

        static func teamInboxItemDict(markedSensitive: Bool = false) -> [String: Any] {
            [
                "team_item_id": teamInboxItemId,
                "dispatch_id": "30000000-0000-4000-8000-000000000001",
                "team_circle_id": teamCircleHex,
                "team_circle_name": "Engineering",
                "team_circle_monogram": "EN",
                "sender_user_id": teamMemberHex,
                "sender_display_name": "Alex Rivera",
                "sender_initials": "AR",
                "sender_device_id": teamPeerHex,
                "sender_device_name": "Teammate Mac",
                "received_at_ms": 1_740_000_030_000,
                "expires_at_ms": NSNull(),
                "primary_type": "Text",
                "preview_text": "Synthetic staging deploy checklist",
                "is_code_snippet": false,
                "code_language": NSNull(),
                "color_info": NSNull(),
                "file_name": NSNull(),
                "thumbnail_b64": NSNull(),
                "mime_type": "text/plain",
                "total_size_bytes": 34,
                "ocr_text": NSNull(),
                "marked_sensitive": markedSensitive,
                "blake3_receipt": "abc123",
                "promoted_paste_id": NSNull(),
                "is_dismissed": false,
                "is_read": false,
                "note": "Please verify",
            ]
        }
    }

    @MainActor
    private final class MockWorkspaceRecorder {
        var calls: [(op: String, args: [String: Any])] = []
        var defaultTab: String = "all"
        var tabOrder: [String] = []
        var hiddenDeviceIds: [String] = []
        var spacesEnabled = false
        var activeSpace = "both"
        var workSafe = false
        var failNext = false
    }

    // MARK: - 1. Wire JSON Decoding, Encoding & PasteItem Bridging

    func testShelfWireSchemasDecodeAndConvertToPasteItem() throws {
        let stateJSON = Fixtures.stateDict(spacesEnabled: true, activeSpace: "both", workSafe: false)
        let state = try ShelfCodec.decode(ShelfStateResponse.self, from: stateJSON)
        XCTAssertEqual(state.localDeviceId, Fixtures.selfDeviceHex)
        XCTAssertEqual(state.devices.count, 3)
        XCTAssertEqual(state.teamDevices.count, 1)
        XCTAssertEqual(state.teamDevices[0].deviceId, Fixtures.teamPeerHex)
        XCTAssertEqual(state.teamDevices[0].teamMonogram, "EN")
        XCTAssertEqual(state.pinnedCount, 1)
        XCTAssertEqual(state.totalPersonalClips, 2)
        XCTAssertTrue(state.spacesEnabled)
        XCTAssertEqual(state.effectiveSpace, .both)
        XCTAssertEqual(state.prefs.defaultTab, "all")

        let queryJSON = Fixtures.queryDict(
            tab: "all",
            tabKind: "all",
            items: [Fixtures.workUrlClipDict(), Fixtures.personalColorClipDict()],
            activeOtps: [Fixtures.otpClipDict()],
            teamItems: [Fixtures.teamInboxItemDict()]
        )
        let queryResp = try ShelfCodec.decode(ShelfQueryResponse.self, from: queryJSON)
        XCTAssertEqual(queryResp.items.count, 2)
        XCTAssertEqual(queryResp.activeOtps.count, 1)
        XCTAssertEqual(queryResp.teamItems.count, 1)
        XCTAssertEqual(queryResp.teamItems[0].senderDeviceId, Fixtures.teamPeerHex)
        XCTAssertEqual(queryResp.items[0].spaceId, .work)
        XCTAssertEqual(queryResp.items[1].colorInfo?.formattedHex, "#2563EB")
        XCTAssertEqual(queryResp.items[1].colorInfo?.cssVariable, "--color-2563eb: #2563EB;")

        // Verify ShelfClip -> PasteItem conversion preserves rich metadata
        let pasteItem = queryResp.items[0].toPasteItem()
        XCTAssertEqual(pasteItem.id.uuidString.lowercased(), Fixtures.clipWorkId)
        XCTAssertEqual(pasteItem.type, .url)
        XCTAssertTrue(pasteItem.pinned)
        XCTAssertEqual(pasteItem.originDeviceId, Fixtures.workLaptopHex)
        XCTAssertEqual(pasteItem.sourceDevice, "WorkBook")
        XCTAssertEqual(pasteItem.tags, ["release"])
        XCTAssertTrue(pasteItem.hasCleanableTrackingURL)

        let otpPaste = queryResp.activeOtps[0].toPasteItem()
        XCTAssertTrue(otpPaste.isOtp)
        XCTAssertEqual(otpPaste.otpInfo?.code, "739204")
        XCTAssertEqual(otpPaste.otpInfo?.displayServiceName, "ExampleAuth")

        // Verify ShelfCodec.setDevicePrefArgs distinguishes omitted vs explicit null vs value
        let patchArgs = ShelfCodec.setDevicePrefArgs(
            deviceId: Fixtures.workLaptopHex,
            localAlias: .clear,
            colorSlot: .set(9),
            isPinnedTab: true,
            pinOrder: .unchanged,
            isHidden: false
        )
        XCTAssertEqual(patchArgs["device_id"] as? String, Fixtures.workLaptopHex)
        XCTAssertTrue(patchArgs["local_alias"] is NSNull)
        XCTAssertEqual(patchArgs["color_slot"] as? Int, 1) // 9 % 8 == 1
        XCTAssertEqual(patchArgs["is_pinned_tab"] as? Bool, true)
        XCTAssertNil(patchArgs["pin_order"])
        XCTAssertEqual(patchArgs["is_hidden"] as? Bool, false)

        // Verify roundtrip encoding of ShelfPrefs via ShelfCodec
        let prefs = ShelfPrefs(defaultTab: Fixtures.workLaptopHex, tabOrder: [Fixtures.workLaptopHex], hiddenDeviceIds: [Fixtures.personalTabletHex], devicePrefs: [])
        let encodedDict = try ShelfCodec.encodeToDictionary(prefs)
        let decodedPrefs = try ShelfCodec.decode(ShelfPrefs.self, from: encodedDict)
        XCTAssertEqual(decodedPrefs, prefs)
    }

    // MARK: - 2. `teams.list` Hex ID Merging & Spaces Visibility

    func testTeamsListHexIdMergingDeduplicatesAndRespectsSpacesScope() throws {
        let teamsDict: [String: Any] = [
            "teams": [
                [
                    "id": Fixtures.teamCircleHex,
                    "name": "Engineering Core",
                    "members": [
                        [
                            "id": Fixtures.teamMemberHex,
                            "name": "Alex Rivera",
                            "devices": [
                                ["id": Fixtures.selfDeviceHex.uppercased(), "name": "My Phone", "online": true],
                                ["id": Fixtures.workLaptopHex, "name": "WorkBook", "online": true],
                                ["id": Fixtures.teamPeerHex, "name": "Alex MacBook", "online": true],
                                ["id": Fixtures.extraTeamPeerHex, "name": "Alex Pixel", "online": false],
                            ],
                        ]
                    ],
                ]
            ]
        ]
        let teamsList = try ShelfCodec.decode(ShelfTeamsListResponse.self, from: teamsDict)
        let stateTeam = ShelfTeamDeviceTab(
            deviceId: Fixtures.teamPeerHex,
            displayName: "Alex MacBook",
            platform: "macOS",
            online: false,
            teamId: Fixtures.teamCircleHex,
            teamName: "Engineering Core",
            teamMonogram: "EC",
            memberId: Fixtures.teamMemberHex,
            memberName: "Alex Rivera",
            inboxItemCount: 3
        )
        let prefs = ShelfPrefs(
            defaultTab: "all",
            tabOrder: [Fixtures.extraTeamPeerHex, Fixtures.teamPeerHex],
            hiddenDeviceIds: [],
            devicePrefs: [
                ShelfDeviceTabPrefItem(
                    deviceId: Fixtures.extraTeamPeerHex,
                    localAlias: "Alex Mobile",
                    colorSlot: 4,
                    isPinnedTab: true,
                    pinOrder: 0,
                    isHidden: false
                )
            ]
        )

        let mergedWork = ShelfDeviceMerger.mergeTeamDevices(
            fromState: [stateTeam],
            teamsList: teamsList,
            personalDeviceIds: [Fixtures.selfDeviceHex, Fixtures.workLaptopHex],
            localDeviceId: Fixtures.selfDeviceHex,
            prefs: prefs,
            spacesEnabled: true,
            effectiveSpace: .work
        )
        XCTAssertEqual(mergedWork.map(\.deviceId), [Fixtures.extraTeamPeerHex, Fixtures.teamPeerHex])
        XCTAssertEqual(mergedWork[0].displayName, "Alex Mobile")
        XCTAssertEqual(mergedWork[0].colorSlot, 4)
        XCTAssertTrue(mergedWork[0].isPinnedTab)
        XCTAssertEqual(mergedWork[0].platform, "Android")
        XCTAssertTrue(mergedWork[1].online)
        XCTAssertEqual(mergedWork[1].inboxItemCount, 3)

        // In Personal scope with Spaces enabled: work-scoped team devices MUST be hidden
        let mergedPersonal = ShelfDeviceMerger.mergeTeamDevices(
            fromState: [stateTeam],
            teamsList: teamsList,
            personalDeviceIds: [Fixtures.selfDeviceHex, Fixtures.workLaptopHex],
            localDeviceId: Fixtures.selfDeviceHex,
            prefs: prefs,
            spacesEnabled: true,
            effectiveSpace: .personal
        )
        XCTAssertTrue(mergedPersonal.isEmpty)
    }

    // MARK: - 3. Search, Hit Counts, Pagination & Cross-Device Escape Rail

    @MainActor
    func testSearchQueryTypeFilterHitCountsAndRemoteEscapeRail() async {
        let box = MockWorkspaceRecorder()

        let controller = QuickShelfController(searchDebounceMilliseconds: 0) { op, args in
            box.calls.append((op, args))
            switch op {
            case "shelf.state":
                return Fixtures.stateDict(spacesEnabled: false, activeSpace: "both", workSafe: false)
            case "teams.list":
                return ["teams": []]
            case "shelf.query":
                let tab = args["tab"] as? String ?? "all"
                let q = args["query"] as? String ?? ""
                let typeFilter = args["type_filter"] as? String ?? "all"
                let cursor = args["cursor"] as? String
                if cursor == "page-2" {
                    return Fixtures.queryDict(
                        tab: tab,
                        tabKind: "all",
                        query: q,
                        typeFilter: typeFilter,
                        items: [Fixtures.personalColorClipDict()],
                        nextCursor: nil,
                        hasMore: false,
                        totalHits: 2,
                        tabHits: 2
                    )
                }
                if tab == Fixtures.personalTabletHex && q == "deploy" {
                    return Fixtures.queryDict(
                        tab: tab,
                        tabKind: "personal_device",
                        query: q,
                        typeFilter: typeFilter,
                        items: [],
                        totalHits: 4,
                        tabHits: 0,
                        pinnedHits: 1,
                        deviceHits: [
                            ["device_id": Fixtures.workLaptopHex, "device_name": "WorkBook", "hit_count": 3],
                            ["device_id": Fixtures.selfDeviceHex, "device_name": "My iPhone", "hit_count": 1],
                        ],
                        remoteHits: [
                            ["device_id": Fixtures.workLaptopHex, "device_name": "WorkBook", "hit_count": 3],
                            ["device_id": Fixtures.selfDeviceHex, "device_name": "My iPhone", "hit_count": 1],
                        ],
                        remoteHitTotal: 4
                    )
                }
                return Fixtures.queryDict(
                    tab: tab,
                    tabKind: tab == "all" ? "all" : "personal_device",
                    query: q,
                    typeFilter: typeFilter,
                    items: [Fixtures.workUrlClipDict()],
                    nextCursor: "page-2",
                    hasMore: true,
                    totalHits: 5,
                    tabHits: 1,
                    pinnedHits: 1,
                    deviceHits: [
                        ["device_id": Fixtures.workLaptopHex, "device_name": "WorkBook", "hit_count": 5],
                    ]
                )
            case "shelf.hits":
                return [
                    "query": args["query"] as? String ?? "",
                    "effective_space": "both",
                    "total_hits": 4,
                    "pinned_hits": 1,
                    "team_hits": 2,
                    "hits": [
                        ["device_id": Fixtures.workLaptopHex, "device_name": "WorkBook", "hit_count": 4]
                    ],
                ]
            default:
                return [:]
            }
        }

        await controller.loadInitialIfNeeded()
        XCTAssertEqual(controller.items.count, 1)
        XCTAssertTrue(controller.hasMore)
        XCTAssertEqual(controller.hitCount(forDeviceId: Fixtures.workLaptopHex), 5)

        await controller.loadMore()
        XCTAssertEqual(controller.items.count, 2)
        XCTAssertFalse(controller.hasMore)

        await controller.selectTab(Fixtures.personalTabletHex)
        controller.query = "deploy"
        await controller.setTypeFilter(.link)
        await controller.submitSearchImmediately()

        XCTAssertEqual(controller.activeTab, Fixtures.personalTabletHex)
        XCTAssertEqual(controller.activeTabKind, .personalDevice)
        XCTAssertEqual(controller.items.count, 0)
        XCTAssertEqual(controller.remoteHitTotal, 4)
        XCTAssertEqual(controller.remoteHits.map(\.deviceId), [Fixtures.workLaptopHex, Fixtures.selfDeviceHex])
        XCTAssertEqual(controller.hitCount(forDeviceId: Fixtures.personalTabletHex), 0)
        XCTAssertEqual(controller.hitCount(forDeviceId: Fixtures.workLaptopHex), 3)

        await controller.refreshHitCounts()
        let hitsCall = box.calls.last { $0.op == "shelf.hits" }
        XCTAssertEqual(hitsCall?.args["exclude_device_id"] as? String, Fixtures.personalTabletHex)
        XCTAssertEqual(hitsCall?.args["type_filter"] as? String, "link")
        XCTAssertEqual(controller.teamHits, 2)

        await controller.clearSearchAndFilters()
        XCTAssertEqual(controller.query, "")
        XCTAssertEqual(controller.typeFilter, .all)
    }

    // MARK: - 4. Tab Preferences (Reorder, Hide/Show, Pin, Alias, Tint, Default, Reset)

    @MainActor
    func testTabPreferencesOperationsAndDefaultTabApplication() async {
        let box = MockWorkspaceRecorder()
        box.defaultTab = Fixtures.workLaptopHex
        box.tabOrder = [Fixtures.workLaptopHex, Fixtures.selfDeviceHex, Fixtures.personalTabletHex]

        let controller = QuickShelfController(searchDebounceMilliseconds: 0) { op, args in
            box.calls.append((op, args))
            switch op {
            case "shelf.state":
                return Fixtures.stateDict(
                    spacesEnabled: false,
                    activeSpace: "both",
                    workSafe: false,
                    defaultTab: box.defaultTab,
                    tabOrder: box.tabOrder,
                    hiddenDeviceIds: box.hiddenDeviceIds
                )
            case "teams.list":
                return ["teams": []]
            case "shelf.query":
                let tab = args["tab"] as? String ?? "all"
                return Fixtures.queryDict(
                    tab: tab,
                    tabKind: tab == "all" ? "all" : "personal_device",
                    items: [Fixtures.workUrlClipDict()]
                )
            case "shelf.prefs.set_device":
                let devId = args["device_id"] as? String ?? ""
                if let hidden = args["is_hidden"] as? Bool {
                    if hidden && !box.hiddenDeviceIds.contains(devId) { box.hiddenDeviceIds.append(devId) }
                    if !hidden { box.hiddenDeviceIds.removeAll { $0 == devId } }
                }
                return [
                    "updated": true,
                    "device_pref": [
                        "device_id": devId,
                        "local_alias": args["local_alias"] ?? NSNull(),
                        "color_slot": args["color_slot"] ?? NSNull(),
                        "is_pinned_tab": args["is_pinned_tab"] as? Bool ?? false,
                        "pin_order": NSNull(),
                        "is_hidden": args["is_hidden"] as? Bool ?? false,
                        "order_index": NSNull(),
                        "updated_at_ms": 1_740_000_000_000,
                    ],
                    "prefs": [
                        "default_tab": box.defaultTab,
                        "tab_order": box.tabOrder,
                        "hidden_device_ids": box.hiddenDeviceIds,
                        "device_prefs": [],
                    ],
                ]
            case "shelf.prefs.save":
                if let def = args["default_tab"] as? String { box.defaultTab = def }
                if let order = args["tab_order"] as? [String] { box.tabOrder = order }
                if let hidden = args["hidden_device_ids"] as? [String] { box.hiddenDeviceIds = hidden }
                return [
                    "saved": true,
                    "prefs": [
                        "default_tab": box.defaultTab,
                        "tab_order": box.tabOrder,
                        "hidden_device_ids": box.hiddenDeviceIds,
                        "device_prefs": [],
                    ],
                ]
            case "shelf.prefs.reset":
                if args["device_id"] == nil {
                    box.defaultTab = "all"
                    box.tabOrder = []
                    box.hiddenDeviceIds = []
                }
                return [
                    "reset": true,
                    "prefs": [
                        "default_tab": box.defaultTab,
                        "tab_order": box.tabOrder,
                        "hidden_device_ids": box.hiddenDeviceIds,
                        "device_prefs": [],
                    ],
                ]
            default:
                return [:]
            }
        }

        await controller.loadInitialIfNeeded()
        XCTAssertEqual(controller.activeTab, Fixtures.workLaptopHex)
        XCTAssertEqual(controller.activeTabKind, .personalDevice)

        await controller.togglePinDeviceTab(deviceId: Fixtures.workLaptopHex, currentlyPinned: false)
        await controller.renameDeviceTab(deviceId: Fixtures.workLaptopHex, alias: "Studio Mac", isSelf: false)
        await controller.setDeviceTint(deviceId: Fixtures.workLaptopHex, colorSlot: 3)

        let setCalls = box.calls.filter { $0.op == "shelf.prefs.set_device" }
        XCTAssertEqual(setCalls.count, 3)
        XCTAssertEqual(setCalls[0].args["is_pinned_tab"] as? Bool, true)
        XCTAssertEqual(setCalls[1].args["local_alias"] as? String, "Studio Mac")
        XCTAssertEqual(setCalls[2].args["color_slot"] as? Int, 3)

        await controller.moveTab(deviceId: Fixtures.selfDeviceHex, direction: -1)
        let saveOrderCall = box.calls.last { $0.op == "shelf.prefs.save" }
        XCTAssertNotNil(saveOrderCall?.args["tab_order"] as? [String])

        await controller.setDeviceTabHidden(deviceId: Fixtures.workLaptopHex, hidden: true)
        XCTAssertEqual(controller.activeTab, "all")
        XCTAssertTrue(box.hiddenDeviceIds.contains(Fixtures.workLaptopHex))

        await controller.setDeviceTabHidden(deviceId: Fixtures.workLaptopHex, hidden: false)
        XCTAssertFalse(box.hiddenDeviceIds.contains(Fixtures.workLaptopHex))

        await controller.setDefaultTab("pinned")
        XCTAssertEqual(controller.prefs.defaultTab, "pinned")

        await controller.resetPreferences(deviceId: nil)
        XCTAssertEqual(controller.prefs.defaultTab, "all")
        XCTAssertEqual(controller.activeTab, "all")
        XCTAssertTrue(box.calls.contains { $0.op == "shelf.prefs.reset" })
    }

    // MARK: - 5. Spaces Scope, Work Safe Guard & Team Inbox Isolation

    @MainActor
    func testSpacesScopeWorkSafeGuardAndTeamInboxAccessibility() async {
        let box = MockWorkspaceRecorder()
        box.spacesEnabled = true
        box.activeSpace = "work"
        box.workSafe = true

        let controller = QuickShelfController(searchDebounceMilliseconds: 0) { op, args in
            box.calls.append((op, args))
            switch op {
            case "shelf.state":
                return Fixtures.stateDict(
                    spacesEnabled: box.spacesEnabled,
                    activeSpace: box.activeSpace,
                    workSafe: box.workSafe
                )
            case "teams.list":
                return ["teams": []]
            case "shelf.query":
                let tab = args["tab"] as? String ?? "all"
                let clips = box.workSafe
                    ? [Fixtures.workUrlClipDict()]
                    : [Fixtures.workUrlClipDict(), Fixtures.personalColorClipDict()]
                return Fixtures.queryDict(
                    tab: tab,
                    tabKind: tab == "team" ? "team" : "all",
                    effectiveSpace: box.workSafe ? "work" : box.activeSpace,
                    spacesEnabled: box.spacesEnabled,
                    workSafe: box.workSafe,
                    items: tab == "team" ? [] : clips,
                    teamItems: [Fixtures.teamInboxItemDict(markedSensitive: true)]
                )
            case "shelf.spaces.set":
                if let e = args["enabled"] as? Bool { box.spacesEnabled = e }
                if let ws = args["work_safe"] as? Bool { box.workSafe = ws }
                if let scope = args["active_scope"] as? String {
                    box.activeSpace = box.workSafe ? "work" : scope
                }
                if box.workSafe { box.activeSpace = "work" }
                return Fixtures.spacesInfoDict(enabled: box.spacesEnabled, activeScope: box.activeSpace, workSafe: box.workSafe)
            case "shelf.clip.action":
                return [
                    "ok": true,
                    "action": args["action"] as? String ?? "",
                    "affected_count": 1,
                    "item_ids": [],
                    "promoted_paste_id": Fixtures.clipWorkId,
                    "expires_at_ms": NSNull(),
                    "confirmed_count": NSNull(),
                    "item": NSNull(),
                ]
            default:
                return [:]
            }
        }

        await controller.loadInitialIfNeeded()
        XCTAssertTrue(controller.spacesEnabled)
        XCTAssertTrue(controller.workSafe)
        XCTAssertEqual(controller.effectiveSpace, .work)
        XCTAssertFalse(controller.visibleDeviceTabs.contains { $0.deviceId == Fixtures.personalTabletHex })
        XCTAssertTrue(controller.visibleDeviceTabs.contains { $0.deviceId == Fixtures.workLaptopHex })

        // Work Safe blocks switching to Personal, moving/promoting to Personal, bridging, and copying Personal clips
        await controller.setSpaceScope(.personal)
        XCTAssertEqual(controller.effectiveSpace, .work)
        XCTAssertEqual(controller.noticeMessage, QuickShelfError.workSafeLocked.errorDescription)
        XCTAssertFalse(box.calls.contains { $0.op == "shelf.spaces.set" })

        let personalClip = ShelfClip(
            id: Fixtures.clipPersonalId,
            originDeviceId: Fixtures.personalTabletHex,
            originDeviceName: "Personal iPad",
            createdMs: 1_740_000_000_000,
            previewText: "Personal note",
            spaceId: .personal
        )
        let blockedCopy = await controller.copyClip(personalClip)
        XCTAssertNil(blockedCopy)

        let blockedMove = await controller.performClipAction(.moveSpace, itemId: Fixtures.clipWorkId, spaceId: .personal)
        XCTAssertNil(blockedMove)
        let blockedPromote = await controller.performClipAction(.promoteTeamItem, teamItemId: Fixtures.teamInboxItemId, spaceId: .personal)
        XCTAssertNil(blockedPromote)
        let blockedBridge = await controller.performClipAction(.bridgeSpace, itemId: Fixtures.clipWorkId, spaceId: .personal, ttlSecs: 900)
        XCTAssertNil(blockedBridge)

        // Omitted spaceId on promote_team_item under Work Safe defaults to "work"
        let workPromote = await controller.performClipAction(.promoteTeamItem, teamItemId: Fixtures.teamInboxItemId, spaceId: nil)
        XCTAssertEqual(workPromote?.promotedPasteId, Fixtures.clipWorkId)
        let promoteCall = box.calls.last { $0.op == "shelf.clip.action" }
        XCTAssertEqual(promoteCall?.args["space_id"] as? String, "work")

        // Atomic unlock into Personal scope
        await controller.setWorkSafe(false, activeScope: .personal)
        XCTAssertFalse(controller.workSafe)
        XCTAssertEqual(controller.effectiveSpace, .personal)
        let unlockCall = box.calls.last { $0.op == "shelf.spaces.set" }
        XCTAssertEqual(unlockCall?.args["work_safe"] as? Bool, false)
        XCTAssertEqual(unlockCall?.args["active_scope"] as? String, "personal")

        // Per contract addendum #10: in Personal scope, team_devices tabs are hidden,
        // while quarantined Team Inbox (`tab == "team"`) stays accessible!
        XCTAssertFalse(controller.visibleDeviceTabs.contains { $0.isTeam })
        XCTAssertTrue(controller.showTeamTab)
        await controller.selectTab("team")
        XCTAssertEqual(controller.activeTab, "team")
        XCTAssertEqual(controller.activeTabKind, .team)
        XCTAssertEqual(controller.visibleTeamItems.count, 1)

        // Sensitive team item reveal toggle clears when Work Safe re-engages
        controller.toggleTeamItemReveal(Fixtures.teamInboxItemId)
        XCTAssertTrue(controller.revealedTeamItemIds.contains(Fixtures.teamInboxItemId))
        await controller.setWorkSafe(true)
        XCTAssertTrue(controller.revealedTeamItemIds.isEmpty)
    }

    // MARK: - 6. Pins, Copy Modes, Clip Actions & Error Recovery

    @MainActor
    func testPinsCopyModesClipActionsAndErrorRecovery() async throws {
        let box = MockWorkspaceRecorder()
        box.failNext = true

        let controller = QuickShelfController(searchDebounceMilliseconds: 0) { op, args in
            box.calls.append((op, args))
            if box.failNext {
                box.failNext = false
                throw QuickShelfError.requestFailed("Engine temporarily unavailable")
            }
            switch op {
            case "shelf.state":
                return Fixtures.stateDict(spacesEnabled: true, activeSpace: "both", workSafe: false)
            case "teams.list":
                return ["teams": []]
            case "shelf.query":
                let tab = args["tab"] as? String ?? "all"
                return Fixtures.queryDict(
                    tab: tab,
                    tabKind: tab == "pinned" ? "pinned" : (tab == "team" ? "team" : "all"),
                    effectiveSpace: "both",
                    spacesEnabled: true,
                    workSafe: false,
                    items: [Fixtures.workUrlClipDict(), Fixtures.personalColorClipDict()],
                    activeOtps: [Fixtures.otpClipDict()],
                    teamItems: [Fixtures.teamInboxItemDict()]
                )
            case "shelf.clip.pin":
                let pinned = args["pinned"] as? Bool ?? true
                let ids = (args["item_ids"] as? [String]) ?? (args["item_id"] as? String).map { [$0] } ?? []
                return [
                    "pinned": pinned,
                    "changed_count": ids.count,
                    "updated_ids": ids,
                    "pinned_count": pinned ? ids.count : 0,
                ]
            case "shelf.clip.copy":
                let mode = args["mode"] as? String ?? "default"
                let burn = args["burn_otp"] as? Bool ?? false
                let itemId = (args["item_id"] as? String) ?? (args["team_item_id"] as? String) ?? ""
                let text: String
                switch mode {
                case "clean_url": text = "https://example.org/docs"
                case "color_oklch": text = "oklch(54.6% 0.215 262.9)"
                default: text = burn ? "739204" : "Copied synthetic payload"
                }
                return [
                    "copied": true,
                    "item_id": itemId,
                    "mode": mode,
                    "text": text,
                    "html": NSNull(),
                    "sensitive": burn,
                    "promoted": !burn,
                    "burned": burn,
                    "primary_type": "Text",
                    "item": NSNull(),
                ]
            case "shelf.clip.action":
                let action = args["action"] as? String ?? ""
                let ids = (args["item_ids"] as? [String]) ?? (args["item_id"] as? String).map { [$0] } ?? []
                return [
                    "ok": true,
                    "action": action,
                    "affected_count": max(1, ids.count),
                    "item_ids": ids,
                    "promoted_paste_id": action == "promote_team_item" ? Fixtures.clipWorkId : NSNull(),
                    "expires_at_ms": action == "bridge_space" ? 1_740_000_900_000 : NSNull(),
                    "confirmed_count": action == "sync_to_peer" ? 1 : NSNull(),
                    "item": NSNull(),
                ]
            default:
                return [:]
            }
        }

        // Initial failure surfaces error state cleanly, then Retry recovers
        await controller.loadInitialIfNeeded()
        XCTAssertEqual(controller.errorMessage, "Engine temporarily unavailable")
        XCTAssertTrue(controller.items.isEmpty)

        await controller.refreshAll(applyDefaultTab: true)
        XCTAssertNil(controller.errorMessage)
        XCTAssertEqual(controller.items.count, 2)

        // CD-14: active OTP promoted ahead of standard items
        XCTAssertEqual(controller.visibleClips.first?.id, Fixtures.clipOtpId)

        // Single pin toggle + batch pin
        let workClip = controller.items[0]
        let pinResp = await controller.toggleClipPin(workClip)
        XCTAssertEqual(pinResp?.pinned, false)

        let batchResp = await controller.setBatchPin(itemIds: [Fixtures.clipWorkId, Fixtures.clipPersonalId], pinned: true)
        XCTAssertEqual(batchResp?.updatedIds, [Fixtures.clipWorkId, Fixtures.clipPersonalId])
        XCTAssertEqual(controller.pinnedCount, 2)

        // Copy smart modes (clean URL, color OKLCH, OTP burn, and Team Inbox item)
        let cleanCopy = await controller.copyClip(workClip, mode: .cleanUrl)
        XCTAssertEqual(cleanCopy?.text, "https://example.org/docs")
        XCTAssertEqual(cleanCopy?.mode, "clean_url")

        let colorClip = controller.items[1]
        let oklchCopy = await controller.copyClip(colorClip, mode: .colorOklch)
        XCTAssertEqual(oklchCopy?.text, "oklch(54.6% 0.215 262.9)")

        let otpClip = try XCTUnwrap(controller.activeOtps.first)
        let otpBurnCopy = await controller.copyClip(otpClip, mode: .default, promote: false, burnOtp: true)
        XCTAssertEqual(otpBurnCopy?.burned, true)
        XCTAssertEqual(otpBurnCopy?.text, "739204")

        let teamItem = try XCTUnwrap(controller.teamItems.first)
        let teamCopy = await controller.copyTeamItem(teamItem)
        XCTAssertEqual(teamCopy?.copied, true)

        // Clip actions: delete -> undo restore, keep_offline, sync_to_peer, bridge_space, promote_team_item, dismiss_team_item
        let deleteResp = await controller.performClipAction(.delete, itemId: Fixtures.clipWorkId)
        XCTAssertEqual(deleteResp?.action, "delete")
        XCTAssertEqual(controller.recentlyDeletedClip?.id, Fixtures.clipWorkId)

        let restoreResp = await controller.performClipAction(.restore, itemId: Fixtures.clipWorkId)
        XCTAssertEqual(restoreResp?.action, "restore")
        XCTAssertNil(controller.recentlyDeletedClip)

        let keepResp = await controller.performClipAction(.keepOffline, itemId: Fixtures.clipPersonalId)
        XCTAssertEqual(keepResp?.action, "keep_offline")

        let syncResp = await controller.performClipAction(.syncToPeer, itemId: Fixtures.clipWorkId, peerDeviceId: Fixtures.workLaptopHex)
        XCTAssertEqual(syncResp?.confirmedCount, 1)

        let bridgeResp = await controller.performClipAction(.bridgeSpace, itemId: Fixtures.clipPersonalId, spaceId: .work, ttlSecs: 900)
        XCTAssertEqual(bridgeResp?.expiresAtMs, 1_740_000_900_000)

        let promoteResp = await controller.performClipAction(.promoteTeamItem, teamItemId: Fixtures.teamInboxItemId, spaceId: .work)
        XCTAssertEqual(promoteResp?.promotedPasteId, Fixtures.clipWorkId)

        let dismissTeamResp = await controller.performClipAction(.dismissTeamItem, teamItemId: Fixtures.teamInboxItemId)
        XCTAssertEqual(dismissTeamResp?.action, "dismiss_team_item")

        // Verify pinned tab sends pinned_only = true
        await controller.selectTab("pinned")
        let pinnedQueryCall = box.calls.last { $0.op == "shelf.query" }
        XCTAssertEqual(pinnedQueryCall?.args["tab"] as? String, "pinned")
        XCTAssertEqual(pinnedQueryCall?.args["pinned_only"] as? Bool, true)
    }

    // MARK: - 7. Work Safe Strictly Excludes Personal Bridges While Normal Work Scope Allows Active Bridges

    @MainActor
    func testWorkSafeStrictlyExcludesPersonalBridgesWhileWorkScopeAllowsActiveBridges() async throws {
        let now = Date()
        let futureBridgeMs = UInt64((now.timeIntervalSince1970 + 600) * 1000)
        let expiredBridgeMs = UInt64((now.timeIntervalSince1970 - 60) * 1000)

        let activeBridgedId = "10000000-0000-4000-8000-000000000010"
        let expiredBridgedId = "10000000-0000-4000-8000-000000000011"
        let activeBridgedOtpId = "10000000-0000-4000-8000-000000000012"

        var activeBridgedDict = Fixtures.personalColorClipDict()
        activeBridgedDict["id"] = activeBridgedId
        activeBridgedDict["is_bridged"] = true
        activeBridgedDict["bridged_expires_at_ms"] = futureBridgeMs

        var expiredBridgedDict = Fixtures.personalColorClipDict()
        expiredBridgedDict["id"] = expiredBridgedId
        expiredBridgedDict["is_bridged"] = true
        expiredBridgedDict["bridged_expires_at_ms"] = expiredBridgeMs

        var activeBridgedOtpDict = Fixtures.otpClipDict()
        activeBridgedOtpDict["id"] = activeBridgedOtpId
        activeBridgedOtpDict["space_id"] = "personal"
        activeBridgedOtpDict["is_bridged"] = true
        activeBridgedOtpDict["bridged_expires_at_ms"] = futureBridgeMs

        let box = MockWorkspaceRecorder()
        box.spacesEnabled = true
        box.activeSpace = "work"
        box.workSafe = false

        let controller = QuickShelfController(searchDebounceMilliseconds: 0) { op, args in
            box.calls.append((op, args))
            switch op {
            case "shelf.state":
                return Fixtures.stateDict(
                    spacesEnabled: box.spacesEnabled,
                    activeSpace: box.activeSpace,
                    workSafe: box.workSafe
                )
            case "teams.list":
                return ["teams": []]
            case "shelf.query":
                // Intentionally return all clips + bridged personal OTP to verify strict client visibility gating
                return Fixtures.queryDict(
                    tab: "all",
                    tabKind: "all",
                    effectiveSpace: box.workSafe ? "work" : box.activeSpace,
                    spacesEnabled: box.spacesEnabled,
                    workSafe: box.workSafe,
                    items: [Fixtures.workUrlClipDict(), activeBridgedDict, expiredBridgedDict, Fixtures.personalColorClipDict()],
                    activeOtps: [activeBridgedOtpDict]
                )
            case "shelf.spaces.set":
                if let ws = args["work_safe"] as? Bool { box.workSafe = ws }
                if let scope = args["active_scope"] as? String {
                    box.activeSpace = box.workSafe ? "work" : scope
                }
                if box.workSafe { box.activeSpace = "work" }
                return Fixtures.spacesInfoDict(
                    enabled: box.spacesEnabled,
                    activeScope: box.activeSpace,
                    workSafe: box.workSafe
                )
            case "shelf.clip.copy":
                let itemId = args["item_id"] as? String ?? ""
                return [
                    "copied": true,
                    "item_id": itemId,
                    "mode": args["mode"] as? String ?? "default",
                    "text": itemId == Fixtures.clipWorkId ? "https://example.org/docs" : "#2563EB",
                    "html": NSNull(),
                    "sensitive": false,
                    "promoted": false,
                    "burned": false,
                    "primary_type": itemId == Fixtures.clipWorkId ? "Url" : "Color",
                    "item": NSNull(),
                ]
            default:
                return [:]
            }
        }

        // Phase A: Normal Work scope (`effectiveSpace == .work && !workSafe`)
        await controller.loadInitialIfNeeded()
        XCTAssertTrue(controller.spacesEnabled)
        XCTAssertFalse(controller.workSafe)
        XCTAssertEqual(controller.effectiveSpace, .work)

        let workQueryCall = box.calls.last { $0.op == "shelf.query" }
        XCTAssertEqual(workQueryCall?.args["space_scope"] as? String, "work")

        // Active unexpired Personal->Work bridge + bridged Personal OTP + native Work clip ARE visible;
        // expired-bridge and unbridged Personal clips are hidden.
        let workVisibleIds = controller.visibleClips.map(\.id)
        XCTAssertTrue(workVisibleIds.contains(Fixtures.clipWorkId))
        XCTAssertTrue(workVisibleIds.contains(activeBridgedId))
        XCTAssertTrue(workVisibleIds.contains(activeBridgedOtpId))
        XCTAssertFalse(workVisibleIds.contains(expiredBridgedId))
        XCTAssertFalse(workVisibleIds.contains(Fixtures.clipPersonalId))

        let activeBridgedClip = try XCTUnwrap(controller.visibleClips.first { $0.id == activeBridgedId })
        XCTAssertTrue(activeBridgedClip.isActivelyBridged(at: now))
        XCTAssertTrue(activeBridgedClip.isVisible(in: .work, spacesEnabled: true, workSafe: false, at: now))
        XCTAssertFalse(activeBridgedClip.isVisible(in: .work, spacesEnabled: true, workSafe: true, at: now))

        // Active unexpired bridged Personal->Work clip IS copyable under normal Work scope (`!workSafe`);
        // emitNotice: false suppresses duplicate notice.
        controller.noticeMessage = nil
        let copiedInWorkScope = await controller.copyClip(activeBridgedClip, mode: .default, emitNotice: false)
        XCTAssertEqual(copiedInWorkScope?.copied, true)
        XCTAssertEqual(copiedInWorkScope?.text, "#2563EB")
        XCTAssertNil(controller.noticeMessage)

        let expiredClip = ShelfClip(
            id: expiredBridgedId,
            originDeviceId: Fixtures.personalTabletHex,
            originDeviceName: "Personal iPad",
            createdMs: 1_739_999_000_000,
            previewText: "#2563EB",
            spaceId: .personal,
            isBridged: true,
            bridgedExpiresAtMs: expiredBridgeMs
        )
        let unbridgedPersonalClip = ShelfClip(
            id: Fixtures.clipPersonalId,
            originDeviceId: Fixtures.personalTabletHex,
            originDeviceName: "Personal iPad",
            createdMs: 1_739_999_000_000,
            previewText: "#2563EB",
            spaceId: .personal,
            isBridged: false
        )
        XCTAssertFalse(expiredClip.isActivelyBridged(at: now))
        XCTAssertFalse(expiredClip.isVisible(in: .work, spacesEnabled: true, workSafe: false, at: now))
        XCTAssertFalse(unbridgedPersonalClip.isVisible(in: .work, spacesEnabled: true, workSafe: false, at: now))

        let copyCountBeforeHidden = box.calls.filter { $0.op == "shelf.clip.copy" }.count
        let blockedExpiredInWork = await controller.copyClip(expiredClip)
        let blockedPersonalInWork = await controller.copyClip(unbridgedPersonalClip)
        XCTAssertNil(blockedExpiredInWork)
        XCTAssertNil(blockedPersonalInWork)
        XCTAssertEqual(box.calls.filter { $0.op == "shelf.clip.copy" }.count, copyCountBeforeHidden)

        // Phase B: Work Safe ON (`workSafe == true`) — STRICTLY excludes Personal bridges!
        await controller.setWorkSafe(true)
        XCTAssertTrue(controller.workSafe)
        XCTAssertEqual(controller.effectiveSpace, .work)

        // ONLY native `.work` clips remain visible; active bridged Personal clip & OTP are STRICTLY hidden.
        let workSafeVisibleIds = controller.visibleClips.map(\.id)
        XCTAssertEqual(workSafeVisibleIds, [Fixtures.clipWorkId])
        XCTAssertFalse(workSafeVisibleIds.contains(activeBridgedId))
        XCTAssertFalse(workSafeVisibleIds.contains(activeBridgedOtpId))
        XCTAssertFalse(workSafeVisibleIds.contains(expiredBridgedId))
        XCTAssertFalse(workSafeVisibleIds.contains(Fixtures.clipPersonalId))

        // Active bridged Personal clip, expired bridged clip, and unbridged Personal clip are ALL copy-blocked!
        let copyCountBeforeWorkSafeBlocks = box.calls.filter { $0.op == "shelf.clip.copy" }.count
        controller.errorMessage = nil
        let blockedActiveBridged = await controller.copyClip(activeBridgedClip)
        XCTAssertNil(blockedActiveBridged)
        XCTAssertEqual(controller.errorMessage, QuickShelfError.workSafeLocked.errorDescription)

        controller.errorMessage = nil
        let blockedExpiredUnderWorkSafe = await controller.copyClip(expiredClip)
        XCTAssertNil(blockedExpiredUnderWorkSafe)
        XCTAssertEqual(controller.errorMessage, QuickShelfError.workSafeLocked.errorDescription)

        controller.errorMessage = nil
        let blockedUnbridgedUnderWorkSafe = await controller.copyClip(unbridgedPersonalClip)
        XCTAssertNil(blockedUnbridgedUnderWorkSafe)
        XCTAssertEqual(controller.errorMessage, QuickShelfError.workSafeLocked.errorDescription)

        // Zero backend copy calls leaked for blocked Personal/bridged items under Work Safe
        XCTAssertEqual(box.calls.filter { $0.op == "shelf.clip.copy" }.count, copyCountBeforeWorkSafeBlocks)

        // Native `.work` clip remains visible and copyable under Work Safe
        let nativeWorkClip = try XCTUnwrap(controller.visibleClips.first { $0.id == Fixtures.clipWorkId })
        XCTAssertTrue(nativeWorkClip.isVisible(in: .work, spacesEnabled: true, workSafe: true, at: now))
        let copiedNativeWork = await controller.copyClip(nativeWorkClip, mode: .default, emitNotice: false)
        XCTAssertEqual(copiedNativeWork?.copied, true)
        XCTAssertEqual(copiedNativeWork?.itemId, Fixtures.clipWorkId)
        XCTAssertEqual(box.calls.filter { $0.op == "shelf.clip.copy" }.count, copyCountBeforeWorkSafeBlocks + 1)
    }

    // MARK: - 8. Spaces Scope Clamping & Team Device Tab Fallback on External Refresh

    @MainActor
    func testSpacesScopeClampingAndTeamDeviceTabFallbackOnExternalRefresh() async throws {
        // Verify ShelfSpaceScope.clamped never widens past activeScope and locks to .work under Work Safe
        XCTAssertEqual(
            ShelfSpaceScope.clamped(activeScope: .both, requestedScope: .personal, spacesEnabled: true, workSafe: true),
            .work
        )
        XCTAssertEqual(
            ShelfSpaceScope.clamped(activeScope: .personal, requestedScope: .both, spacesEnabled: true, workSafe: false),
            .personal
        )
        XCTAssertEqual(
            ShelfSpaceScope.clamped(activeScope: .work, requestedScope: .both, spacesEnabled: true, workSafe: false),
            .work
        )
        XCTAssertEqual(
            ShelfSpaceScope.clamped(activeScope: .work, requestedScope: .personal, spacesEnabled: true, workSafe: false),
            .work
        )
        XCTAssertEqual(
            ShelfSpaceScope.clamped(activeScope: .both, requestedScope: .work, spacesEnabled: true, workSafe: false),
            .work
        )
        XCTAssertEqual(
            ShelfSpaceScope.clamped(activeScope: .work, requestedScope: .work, spacesEnabled: false, workSafe: true),
            .both
        )

        // Verify ShelfStateResponse decoding clamps an overly broad effective_space down to active_space
        var overlyBroadState = Fixtures.stateDict(spacesEnabled: true, activeSpace: "personal", workSafe: false)
        overlyBroadState["effective_space"] = "both"
        let decodedBroad = try ShelfCodec.decode(ShelfStateResponse.self, from: overlyBroadState)
        XCTAssertEqual(decodedBroad.activeSpace, .personal)
        XCTAssertEqual(decodedBroad.effectiveSpace, .personal)
        XCTAssertEqual(decodedBroad.spaces.effectiveScope, .personal)

        let box = MockWorkspaceRecorder()
        box.spacesEnabled = true
        box.activeSpace = "work"
        box.workSafe = false

        let controller = QuickShelfController(searchDebounceMilliseconds: 0) { op, args in
            box.calls.append((op, args))
            switch op {
            case "shelf.state":
                return Fixtures.stateDict(
                    spacesEnabled: box.spacesEnabled,
                    activeSpace: box.activeSpace,
                    workSafe: box.workSafe
                )
            case "teams.list":
                return ["teams": []]
            case "shelf.query":
                let tab = args["tab"] as? String ?? "all"
                let effective = box.workSafe ? "work" : box.activeSpace
                let tabKind: String
                if tab == "all" { tabKind = "all" }
                else if tab == Fixtures.teamPeerHex { tabKind = "team_device" }
                else { tabKind = "personal_device" }
                return Fixtures.queryDict(
                    tab: tab,
                    tabKind: tabKind,
                    effectiveSpace: effective,
                    spacesEnabled: box.spacesEnabled,
                    workSafe: box.workSafe,
                    items: effective == "personal" ? [Fixtures.personalColorClipDict()] : [Fixtures.workUrlClipDict()],
                    teamItems: tab == Fixtures.teamPeerHex ? [Fixtures.teamInboxItemDict()] : []
                )
            case "shelf.hits":
                return [
                    "query": args["query"] as? String ?? "",
                    "effective_space": box.workSafe ? "work" : box.activeSpace,
                    "total_hits": 1,
                    "pinned_hits": 0,
                    "team_hits": 1,
                    "hits": [],
                ]
            default:
                return [:]
            }
        }

        // Initial load in Work space: `shelf.state` omits stale `space_scope`, `shelf.query` sends `"work"`.
        await controller.loadInitialIfNeeded()
        XCTAssertTrue(controller.hasLoaded)
        XCTAssertEqual(controller.effectiveSpace, .work)
        XCTAssertEqual(controller.querySpaceScope, .work)
        let firstStateCall = box.calls.last { $0.op == "shelf.state" }
        XCTAssertNil(firstStateCall?.args["space_scope"])
        let firstQueryCall = box.calls.last { $0.op == "shelf.query" }
        XCTAssertEqual(firstQueryCall?.args["space_scope"] as? String, "work")

        // Select a team_device tab while in Work space
        XCTAssertTrue(controller.visibleDeviceTabs.contains { $0.deviceId == Fixtures.teamPeerHex && $0.isTeam })
        await controller.selectTab(Fixtures.teamPeerHex)
        XCTAssertEqual(controller.activeTab, Fixtures.teamPeerHex)
        XCTAssertEqual(controller.activeTabKind, .teamDevice)
        XCTAssertTrue(controller.isTeamDeviceTab)
        let teamTabQueryCall = box.calls.last { $0.op == "shelf.query" }
        XCTAssertEqual(teamTabQueryCall?.args["tab"] as? String, Fixtures.teamPeerHex)
        XCTAssertEqual(teamTabQueryCall?.args["space_scope"] as? String, "work")
        XCTAssertEqual(teamTabQueryCall?.args["include_team_inbox"] as? Bool, true)

        // External state change switches Spaces from `.work` -> `.personal` (hiding team_device tabs)
        box.activeSpace = "personal"
        await controller.refreshAll(applyDefaultTab: false)

        // `shelf.state` must NOT pass stale `"work"` or broader `"both"`, and selected team_device tab
        // must cleanly fall back to `"all"` instead of stranding the user.
        let refreshStateCall = box.calls.last { $0.op == "shelf.state" }
        XCTAssertNil(refreshStateCall?.args["space_scope"])
        XCTAssertEqual(controller.effectiveSpace, .personal)
        XCTAssertEqual(controller.querySpaceScope, .personal)
        XCTAssertTrue(controller.teamDevices.isEmpty)
        XCTAssertFalse(controller.visibleDeviceTabs.contains { $0.isTeam })
        XCTAssertEqual(controller.activeTab, "all")
        XCTAssertEqual(controller.activeTabKind, .all)

        let fallbackQueryCall = box.calls.last { $0.op == "shelf.query" }
        XCTAssertEqual(fallbackQueryCall?.args["tab"] as? String, "all")
        XCTAssertEqual(fallbackQueryCall?.args["space_scope"] as? String, "personal")
        XCTAssertEqual(fallbackQueryCall?.args["include_team_inbox"] as? Bool, false)

        // `shelf.hits` also respects the clamped current Space scope
        await controller.refreshHitCounts()
        let hitsCall = box.calls.last { $0.op == "shelf.hits" }
        XCTAssertEqual(hitsCall?.args["space_scope"] as? String, "personal")

        // Coalesced external refresh picks up external scope transition to `.both` cleanly
        box.activeSpace = "both"
        let stateCountBeforeSchedule = box.calls.filter { $0.op == "shelf.state" }.count
        controller.scheduleExternalRefresh(debounceMilliseconds: 0)
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(box.calls.filter { $0.op == "shelf.state" }.count, stateCountBeforeSchedule + 1)
        XCTAssertEqual(controller.effectiveSpace, .both)
        XCTAssertEqual(controller.querySpaceScope, .both)
    }

    @MainActor
    func testExternalRefreshBumpWhileRefreshOrInitialLoadSuspendedWinsWithLatestSpace() async throws {
        @MainActor
        final class RefreshGate {
            var stateCallCount = 0
            var suspendTargetCall: Int?
            var enteredCont: CheckedContinuation<Void, Never>?
            var resumeCont: CheckedContinuation<Void, Never>?
            var waitCompleteTargetCall: Int?
            var completedTargetCall = false
            var completeCont: CheckedContinuation<Void, Never>?
        }

        // Part A: Bump arriving while an already-loaded `refreshAll` is suspended triggers a
        // second `shelf.state` call, and `stateGeneration` discards the stale earlier result.
        let box = MockWorkspaceRecorder()
        box.spacesEnabled = true
        box.activeSpace = "work"
        box.workSafe = false
        let gate = RefreshGate()

        let controller = QuickShelfController(searchDebounceMilliseconds: 0) { op, args in
            box.calls.append((op, args))
            switch op {
            case "shelf.state":
                gate.stateCallCount += 1
                let callIndex = gate.stateCallCount
                let capturedScope = box.activeSpace
                if gate.suspendTargetCall == callIndex {
                    gate.suspendTargetCall = nil
                    await withCheckedContinuation { cont in
                        gate.resumeCont = cont
                        gate.enteredCont?.resume()
                        gate.enteredCont = nil
                    }
                    return Fixtures.stateDict(
                        spacesEnabled: box.spacesEnabled,
                        activeSpace: capturedScope,
                        workSafe: box.workSafe
                    )
                }
                let result = Fixtures.stateDict(
                    spacesEnabled: box.spacesEnabled,
                    activeSpace: capturedScope,
                    workSafe: box.workSafe
                )
                if gate.waitCompleteTargetCall == callIndex {
                    gate.completedTargetCall = true
                    gate.completeCont?.resume()
                    gate.completeCont = nil
                }
                return result
            case "teams.list":
                return ["teams": []]
            case "shelf.query":
                let effective = box.workSafe ? "work" : box.activeSpace
                return Fixtures.queryDict(
                    tab: args["tab"] as? String ?? "all",
                    tabKind: "all",
                    effectiveSpace: effective,
                    spacesEnabled: box.spacesEnabled,
                    workSafe: box.workSafe,
                    items: effective == "personal" ? [Fixtures.personalColorClipDict()] : [Fixtures.workUrlClipDict()]
                )
            default:
                return [:]
            }
        }

        await controller.loadInitialIfNeeded()
        XCTAssertEqual(gate.stateCallCount, 1)
        XCTAssertEqual(controller.effectiveSpace, .work)

        // Start a refresh in `.work` and suspend it inside `shelf.state` (call #2)
        gate.suspendTargetCall = 2
        let staleRefreshTask = Task { await controller.refreshAll(applyDefaultTab: false) }
        await withCheckedContinuation { cont in
            if gate.resumeCont != nil {
                cont.resume()
            } else {
                gate.enteredCont = cont
            }
        }
        XCTAssertTrue(controller.isRefreshing)
        XCTAssertEqual(gate.stateCallCount, 2)

        // While the earlier `refreshAll` is suspended, Spaces changes to `.personal` and bumps external refresh
        box.activeSpace = "personal"
        gate.waitCompleteTargetCall = 3
        gate.completedTargetCall = false
        controller.scheduleExternalRefresh(debounceMilliseconds: 0)
        await withCheckedContinuation { cont in
            if gate.completedTargetCall {
                cont.resume()
            } else {
                gate.completeCont = cont
            }
        }

        // A newer `shelf.state` call ran even though the first refresh was still suspended
        XCTAssertEqual(gate.stateCallCount, 3)

        // Now resume the stale `.work` `shelf.state` call after the newer `.personal` one completed
        gate.resumeCont?.resume()
        gate.resumeCont = nil
        await staleRefreshTask.value
        try await Task.sleep(nanoseconds: 30_000_000)

        XCTAssertEqual(controller.effectiveSpace, .personal)
        XCTAssertEqual(controller.querySpaceScope, .personal)
        XCTAssertFalse(controller.isRefreshing)
        XCTAssertFalse(controller.isLoading)

        // Part B: Bump arriving while initial `loadInitialIfNeeded()` is suspended queues one
        // follow-up `refreshAll` immediately after the initial load completes.
        let initialBox = MockWorkspaceRecorder()
        initialBox.spacesEnabled = true
        initialBox.activeSpace = "work"
        initialBox.workSafe = false
        let initialGate = RefreshGate()
        initialGate.suspendTargetCall = 1

        let initialController = QuickShelfController(searchDebounceMilliseconds: 0) { op, args in
            initialBox.calls.append((op, args))
            switch op {
            case "shelf.state":
                initialGate.stateCallCount += 1
                let callIndex = initialGate.stateCallCount
                let capturedScope = initialBox.activeSpace
                if initialGate.suspendTargetCall == callIndex {
                    initialGate.suspendTargetCall = nil
                    await withCheckedContinuation { cont in
                        initialGate.resumeCont = cont
                        initialGate.enteredCont?.resume()
                        initialGate.enteredCont = nil
                    }
                }
                return Fixtures.stateDict(
                    spacesEnabled: initialBox.spacesEnabled,
                    activeSpace: capturedScope,
                    workSafe: initialBox.workSafe
                )
            case "teams.list":
                return ["teams": []]
            case "shelf.query":
                let effective = initialBox.workSafe ? "work" : initialBox.activeSpace
                return Fixtures.queryDict(
                    tab: args["tab"] as? String ?? "all",
                    tabKind: "all",
                    effectiveSpace: effective,
                    spacesEnabled: initialBox.spacesEnabled,
                    workSafe: initialBox.workSafe,
                    items: effective == "personal" ? [Fixtures.personalColorClipDict()] : [Fixtures.workUrlClipDict()]
                )
            default:
                return [:]
            }
        }

        let initialLoadTask = Task { await initialController.loadInitialIfNeeded() }
        await withCheckedContinuation { cont in
            if initialGate.resumeCont != nil {
                cont.resume()
            } else {
                initialGate.enteredCont = cont
            }
        }
        XCTAssertTrue(initialController.isLoading)
        XCTAssertFalse(initialController.hasLoaded)

        // External Spaces change lands mid-initial-load
        initialBox.activeSpace = "personal"
        initialController.scheduleExternalRefresh(debounceMilliseconds: 0)
        await Task.yield()
        try await Task.sleep(nanoseconds: 20_000_000)

        initialGate.resumeCont?.resume()
        initialGate.resumeCont = nil
        await initialLoadTask.value

        XCTAssertEqual(initialGate.stateCallCount, 2)
        XCTAssertTrue(initialController.hasLoaded)
        XCTAssertEqual(initialController.effectiveSpace, .personal)
        XCTAssertEqual(initialController.querySpaceScope, .personal)
        XCTAssertFalse(initialController.isLoading)
        XCTAssertFalse(initialController.isRefreshing)
    }
}
