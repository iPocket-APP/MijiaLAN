use mijialan_core::{
    Device, Engine, Store, Token,
    engine::LocalIpv4Interface,
    store::{DeviceMeta, SkippedDeviceRecord},
};
use mijialan_homekit::{
    HomeKit,
    diagnostics::{
        ApplicationInfo, BaselineSnapshot, DiagnosticFeedback, FeedbackCategory, FollowUpContext,
        FollowUpOutcome, LocalEnvironmentHintKind, MAX_UPLOAD_BYTES, SavedDiagnosticRecord,
        UploadPlatform, VerificationVerdict, compare_versions, evaluate_local_fix,
        load_saved_record, local_environment_hints, normalize_report_code, save_record,
        upload_report_with_context,
    },
    mapping::{self, Layout, maps_to_home},
};
use serde_json::json;
use std::{
    cmp::Ordering,
    net::Ipv4Addr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const TEST_TOKEN: &str = "00112233445566778899aabbccddeeff";

fn engine_with_spec(did: &str, model: &str, host: Ipv4Addr, spec_json: &str) -> Arc<Engine> {
    let store = Arc::new(Store::memory());
    store.cache_spec(model, spec_json).unwrap();
    store
        .put(
            Device {
                did: did.into(),
                name: format!("Custom Name {did}"),
                model: model.into(),
                host,
                room: "Master Bedroom".into(),
                port: mijialan_core::packet::PORT,
                bridged: true,
            },
            &Token::parse(TEST_TOKEN).unwrap(),
        )
        .unwrap();
    Arc::new(Engine::new(store, false))
}

#[test]
fn airfresh_maps_to_native_air_purifier_and_unsupported_categories_are_excluded() {
    let airfresh_spec = json!({
        "type": "urn:miot-spec-v2:device:air-fresh:0000A012:dmaker-a1:3",
        "services": [
            {
                "iid": 2,
                "type": "urn:miot-spec-v2:service:air-fresh:00007822:dmaker-a1:3",
                "properties": [
                    {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:dmaker-a1:3", "format": "bool", "access": ["read", "write"]},
                    {
                        "iid": 2,
                        "type": "urn:miot-spec-v2:property:mode:00000008:dmaker-a1:3",
                        "format": "uint8",
                        "access": ["read", "write"],
                        "value-list": [
                            {"value": 0, "description": "Auto"},
                            {"value": 1, "description": "Favourite"},
                            {"value": 2, "description": "Sleep"}
                        ]
                    }
                ]
            },
            {
                "iid": 3,
                "type": "urn:miot-spec-v2:service:environment:0000780A:dmaker-a1:3",
                "properties": [
                    {"iid": 1, "type": "urn:miot-spec-v2:property:pm2.5-density:00000034:dmaker-a1:3", "format": "uint16", "access": ["read"], "value-range": [0, 1000, 1]}
                ]
            },
            {
                "iid": 7,
                "type": "urn:miot-spec-v2:service:air-fresh-favorite:00007864:dmaker-a1:3",
                "properties": [
                    {"iid": 1, "type": "urn:miot-spec-v2:property:fan-level:00000016:dmaker-a1:3", "format": "uint8", "access": ["read", "write"], "value-range": [0, 12, 1]}
                ]
            }
        ]
    })
    .to_string();
    let engine = engine_with_spec(
        "10",
        "dmaker.airfresh.a1",
        Ipv4Addr::new(192, 168, 1, 10),
        &airfresh_spec,
    );
    let state = engine.state("10").unwrap();
    assert!(maps_to_home(&state));
    let db = mapping::build(&engine, &mut Layout::default());
    let services = db.accessories[1]["services"].as_array().unwrap();
    let purifier = services
        .iter()
        .find(|s| s["type"] == "BB")
        .expect("Air Purifier service");
    assert_eq!(purifier["primary"], json!(true));
    let chars = purifier["characteristics"].as_array().unwrap();
    assert!(chars.iter().any(|c| c["type"] == "B0"));
    assert!(chars.iter().any(|c| c["type"] == "A8"));
    assert!(chars.iter().any(|c| c["type"] == "A9"));
    assert!(chars.iter().any(|c| c["type"] == "29"));
    assert!(services.iter().any(|s| s["type"] == "8D"));

    for category in [
        "speaker",
        "television",
        "stb",
        "tv-box",
        "split-tv",
        "camera",
        "video-doorbell",
        "gateway",
        "control-panel",
        "lock",
    ] {
        let spec_json = json!({
            "type": format!("urn:miot-spec-v2:device:{category}:0000A001:test-m1:1"),
            "services": [{
                "iid": 2,
                "type": format!("urn:miot-spec-v2:service:{category}:00007801:test-m1:1"),
                "properties": [{
                    "iid": 1,
                    "type": "urn:miot-spec-v2:property:on:00000006:test-m1:1",
                    "format": "bool",
                    "access": ["read", "write"]
                }]
            }]
        })
        .to_string();
        let eng = engine_with_spec(
            "11",
            "test.unsupported.v1",
            Ipv4Addr::new(192, 168, 1, 11),
            &spec_json,
        );
        let st = eng.state("11").unwrap();
        assert!(
            !maps_to_home(&st),
            "{category} should be excluded from HomeKit"
        );
    }
}

#[test]
fn composite_fan_light_dual_light_and_four_gang_wall_switch_map_natively() {
    // 1. Ceiling fan-light with reverse airflow and secondary night-light dimming
    let fan_light = json!({
        "type": "urn:miot-spec-v2:device:light:0000A001:opple-fanlight:1",
        "services": [
            {
                "iid": 2,
                "type": "urn:miot-spec-v2:service:light:00007802:opple-fanlight:1",
                "properties": [
                    {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:opple-fanlight:1", "format": "bool", "access": ["read", "write"]},
                    {"iid": 2, "type": "urn:miot-spec-v2:property:brightness:0000000D:opple-fanlight:1", "format": "uint8", "access": ["read", "write"], "value-range": [1, 100, 1]},
                    {"iid": 3, "type": "urn:miot-spec-v2:property:flex-switch:000000EC:opple-fanlight:1", "format": "bool", "access": ["read", "write"]}
                ]
            },
            {
                "iid": 3,
                "type": "urn:miot-spec-v2:service:fan:00007808:opple-fanlight:1",
                "properties": [
                    {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:opple-fanlight:1", "format": "bool", "access": ["read", "write"]},
                    {"iid": 2, "type": "urn:miot-spec-v2:property:speed-level:00000023:opple-fanlight:1", "format": "uint8", "access": ["read", "write"], "value-range": [1, 100, 1]},
                    {"iid": 3, "type": "urn:miot-spec-v2:property:wind-reverse:00000117:opple-fanlight:1", "format": "bool", "access": ["read", "write"]}
                ]
            },
            {
                "iid": 4,
                "type": "urn:miot-spec-v2:service:ambient-light:0000789D:opple-fanlight:1",
                "properties": [
                    {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:opple-fanlight:1", "format": "bool", "access": ["read", "write"]},
                    {"iid": 2, "type": "urn:miot-spec-v2:property:brightness:0000000D:opple-fanlight:1", "format": "uint8", "access": ["read", "write"], "value-range": [1, 100, 1]}
                ]
            }
        ]
    })
    .to_string();
    let engine = engine_with_spec(
        "20",
        "opple.light.fan1",
        Ipv4Addr::new(192, 168, 1, 20),
        &fan_light,
    );
    let db = mapping::build(&engine, &mut Layout::default());
    let services = db.accessories[1]["services"].as_array().unwrap();
    let bulbs: Vec<_> = services.iter().filter(|s| s["type"] == "43").collect();
    assert_eq!(bulbs.len(), 2, "main light + secondary ambient light");
    let fan = services
        .iter()
        .find(|s| s["type"] == "B7")
        .expect("native Fan v2 service");
    let fan_chars = fan["characteristics"].as_array().unwrap();
    assert!(
        fan_chars.iter().any(|c| c["type"] == "29"),
        "rotation speed"
    );
    assert!(
        fan_chars.iter().any(|c| c["type"] == "28"),
        "rotation direction (wind-reverse)"
    );
    // flex-switch must not leak as a HomeKit switch
    assert!(!db.bindings.values().any(|b| b.key == "2.3"));

    // 2. Four-gang wall switch maps to Switch (49), not Outlet (47), and keeps all 4 physical keys
    let wall_switch = json!({
        "type": "urn:miot-spec-v2:device:switch:0000A003:xiaomi-4gang:1",
        "services": [
            {"iid": 2, "type": "urn:miot-spec-v2:service:switch:0000780C:xiaomi-4gang:1", "description": "First Switch Service", "properties": [
                {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:xiaomi-4gang:1", "format": "bool", "access": ["read", "write"]},
                {"iid": 2, "type": "urn:miot-spec-v2:property:mode:00000008:xiaomi-4gang:1", "format": "uint8", "access": ["read", "write"], "value-list": [
                    {"value": 0, "description": "Wired"}, {"value": 1, "description": "Wireless"}, {"value": 2, "description": "Momentary"}, {"value": 3, "description": "Relay"}
                ]}
            ]},
            {"iid": 3, "type": "urn:miot-spec-v2:service:switch:0000780C:xiaomi-4gang:1", "description": "Second Switch Service", "properties": [
                {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:xiaomi-4gang:1", "format": "bool", "access": ["read", "write"]},
                {"iid": 2, "type": "urn:miot-spec-v2:property:mode:00000008:xiaomi-4gang:1", "format": "uint8", "access": ["read", "write"], "value-list": [
                    {"value": 0, "description": "Wired"}, {"value": 1, "description": "Wireless"}, {"value": 2, "description": "Momentary"}, {"value": 3, "description": "Relay"}
                ]}
            ]},
            {"iid": 4, "type": "urn:miot-spec-v2:service:switch:0000780C:xiaomi-4gang:1", "description": "Third Switch Service", "properties": [
                {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:xiaomi-4gang:1", "format": "bool", "access": ["read", "write"]},
                {"iid": 2, "type": "urn:miot-spec-v2:property:mode:00000008:xiaomi-4gang:1", "format": "uint8", "access": ["read", "write"], "value-list": [
                    {"value": 0, "description": "Wired"}, {"value": 1, "description": "Wireless"}, {"value": 2, "description": "Momentary"}, {"value": 3, "description": "Relay"}
                ]}
            ]},
            {"iid": 5, "type": "urn:miot-spec-v2:service:switch:0000780C:xiaomi-4gang:1", "description": "Fourth Switch Service", "properties": [
                {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:xiaomi-4gang:1", "format": "bool", "access": ["read", "write"]}
            ]}
        ]
    })
    .to_string();
    let sw_engine = engine_with_spec(
        "21",
        "xiaomi.switch.4gang",
        Ipv4Addr::new(192, 168, 1, 21),
        &wall_switch,
    );
    let sw_db = mapping::build(&sw_engine, &mut Layout::default());
    let sw_services = sw_db.accessories[1]["services"].as_array().unwrap();
    assert!(
        !sw_services.iter().any(|s| s["type"] == "47"),
        "must not map wall switch to Outlet"
    );
    assert!(
        sw_services
            .iter()
            .any(|s| s["type"] == "49" && s["primary"] == json!(true))
    );
    for key in ["2.1", "3.1", "4.1", "5.1"] {
        assert!(
            sw_db.bindings.values().any(|b| b.key == key),
            "missing physical switch key {key}"
        );
    }
}

#[test]
fn enhanced_schema_2_upload_local_hints_and_three_state_verification() {
    assert_eq!(MAX_UPLOAD_BYTES, 256 * 1024);

    let gatt_spec = json!({
        "type": "urn:miot-spec-v2:device:light:0000A001:lemesh-wy0a02:1",
        "services": [{
            "iid": 2,
            "type": "urn:miot-spec-v2:service:light:00007802:lemesh-wy0a02:1",
            "properties": [
                {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:lemesh-wy0a02:1", "format": "bool", "access": ["read", "write"], "gatt-access": ["read", "write"]}
            ]
        }]
    })
    .to_string();

    let store = Arc::new(Store::memory());
    store.cache_spec("lemesh.light.wy0a02", &gatt_spec).unwrap();
    store
        .put(
            Device {
                did: "55555555".into(),
                name: "卧室私密灯".into(),
                model: "lemesh.light.wy0a02".into(),
                host: Ipv4Addr::new(10, 0, 5, 22),
                room: "私密主卧".into(),
                port: mijialan_core::packet::PORT,
                bridged: true,
            },
            &Token::parse(TEST_TOKEN).unwrap(),
        )
        .unwrap();
    store
        .set_device_meta(
            "55555555",
            DeviceMeta {
                cloud_pid: Some(16),
                added_via: Some("cloud".into()),
                spec_type: Some("urn:miot-spec-v2:device:light:0000A001:lemesh-wy0a02:1".into()),
                cloud_online: None,
            },
        )
        .unwrap();
    store
        .update(|c| {
            c.skipped = vec![
                SkippedDeviceRecord {
                    model: "miaomiaoce.sensor_ht.t2".into(),
                    reason: "bluetooth".into(),
                },
                SkippedDeviceRecord {
                    model: "miaomiaoce.sensor_ht.t2".into(),
                    reason: "bluetooth".into(),
                },
            ];
        })
        .unwrap();

    let engine = Arc::new(Engine::new(store, false));
    let home = HomeKit::new(engine.clone());
    let ifaces = vec![
        LocalIpv4Interface {
            name: "en0".into(),
            address: u32::from(Ipv4Addr::new(192, 168, 31, 10)),
            netmask: u32::from(Ipv4Addr::new(255, 255, 255, 0)),
            is_tunnel: false,
            is_virtual: false,
        },
        LocalIpv4Interface {
            name: "utun4".into(),
            address: u32::from(Ipv4Addr::new(198, 18, 0, 1)),
            netmask: u32::from(Ipv4Addr::new(255, 255, 0, 0)),
            is_tunnel: true,
            is_virtual: false,
        },
    ];
    let follow_up = FollowUpContext {
        parent_code: "mj 2g9m ah3w".into(),
        outcome: FollowUpOutcome::StillReproducing,
        previous_app_version: Some("0.5.3".into()),
        previous_findings: vec![
            "propertyAckTimeout".into(),
            "deviceOnDifferentSubnet".into(),
        ],
        resolved_findings: vec![],
    };
    let report = upload_report_with_context(
        &engine,
        &home,
        &ApplicationInfo {
            version: "0.5.4".into(),
            build: "20".into(),
            os_version: "15.2".into(),
        },
        UploadPlatform::Macos,
        Some(&DiagnosticFeedback {
            category: Some(FeedbackCategory::Offline),
            message: "联系 138-0013-8000 或 192.168.31.10".into(),
        }),
        Some(&follow_up),
        Some(&ifaces),
    );
    let text = report.to_string();
    assert!(!text.contains("卧室私密灯"));
    assert!(!text.contains("私密主卧"));
    assert!(!text.contains("55555555"));
    assert!(!text.contains("10.0.5.22"));
    assert!(!text.contains("192.168.31.10"));
    assert!(!text.contains("followUpToken"));
    assert_eq!(report["schema"], json!(2));
    assert_eq!(report["network"]["ipv4Interfaces"], json!(1));
    assert_eq!(report["network"]["utunActive"], json!(true));
    assert_eq!(report["skippedDevices"][0]["count"], json!(2));
    assert_eq!(report["skippedDevices"][0]["reason"], json!("bluetooth"));
    assert_eq!(
        report["devices"][0]["protocol"]["specAccess"],
        json!("gattOnly")
    );
    assert_eq!(report["devices"][0]["protocol"]["cloudPid"], json!(16));
    assert_eq!(report["devices"][0]["protocol"]["addedVia"], json!("cloud"));
    assert_eq!(
        report["devices"][0]["lan"]["subnetRelation"],
        json!("differentSubnet")
    );
    assert_eq!(report["devices"][0]["readableCount"], json!(1));
    assert_eq!(report["devices"][0]["unreadCount"], json!(1));
    assert_eq!(
        report["devices"][0]["readings"],
        json!([]),
        "offline unread slots folded"
    );
    assert_eq!(report["followUp"]["parentCode"], json!("MJ-2G9M-AH3W"));
    assert_eq!(
        report["followUp"]["resolvedFindings"],
        json!(["propertyAckTimeout"])
    );

    // Local environment hints detect different subnet + VPN tunnel
    let hints = local_environment_hints(&engine, &home, Some(&ifaces));
    assert!(hints.iter().any(|h| matches!(
        h.kind,
        LocalEnvironmentHintKind::NetworkIsolation {
            different_subnet_count: 1,
            utun_active: true
        }
    )));

    // Windows OS version parsing and LAN discovery blocked hint (firewall / private network).
    assert_eq!(
        mijialan_homekit::diagnostics::coarse_os_version("Windows 10.0.22631"),
        "10.0.22631"
    );
    let zero_disc = mijialan_core::engine::DiscoveryDiagnostics {
        outcome: "completed",
        responding_count: Some(0),
        ..Default::default()
    };
    let win_hints = mijialan_homekit::diagnostics::local_environment_hints_with_discovery(
        &engine,
        &home,
        Some(&ifaces),
        Some(&zero_disc),
        true,
    );
    let blocked = win_hints
        .iter()
        .find(|h| matches!(h.kind, LocalEnvironmentHintKind::LanDiscoveryBlocked { .. }))
        .expect("expected LanDiscoveryBlocked hint");
    assert!(blocked.is_self_service_actionable());
    assert!(blocked.title().contains("专用网络") || blocked.title().contains("Private"));
    assert!(blocked.detail().contains("Windows Defender"));

    let mac_hints = mijialan_homekit::diagnostics::local_environment_hints_with_discovery(
        &engine,
        &home,
        Some(&ifaces),
        Some(&zero_disc),
        false,
    );
    let mac_blocked = mac_hints
        .iter()
        .find(|h| matches!(h.kind, LocalEnvironmentHintKind::LanDiscoveryBlocked { .. }))
        .expect("expected non-Windows LanDiscoveryBlocked hint");
    assert!(!mac_blocked.detail().contains("Windows Defender"));

    // Virtual adapters do not inflate ipv4Interfaces or falsely hide subnet mismatch.
    let virtual_ifaces = vec![
        LocalIpv4Interface {
            name: "WLAN".into(),
            address: u32::from(Ipv4Addr::new(192, 168, 31, 10)),
            netmask: u32::from(Ipv4Addr::new(255, 255, 255, 0)),
            is_tunnel: false,
            is_virtual: false,
        },
        LocalIpv4Interface {
            name: "vEthernet (WSL)".into(),
            address: u32::from(Ipv4Addr::new(192, 168, 50, 1)),
            netmask: u32::from(Ipv4Addr::new(255, 255, 255, 0)),
            is_tunnel: false,
            is_virtual: true,
        },
    ];
    let net_summary = mijialan_homekit::diagnostics::evaluate_network_environment(
        &engine
            .states()
            .into_iter()
            .map(|s| s.device)
            .collect::<Vec<_>>(),
        &virtual_ifaces,
    );
    assert_eq!(net_summary.ipv4_interfaces, 1);

    // Report emits lanDiscoveryBlocked and importedOfflineInCloud findings when present.
    engine.record_discovery_failure("permissionDenied");
    let first_did = engine.states()[0].device.did.clone();
    engine
        .store
        .set_device_meta(
            &first_did,
            mijialan_core::store::DeviceMeta {
                cloud_online: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
    let disc_report = upload_report_with_context(
        &engine,
        &home,
        &ApplicationInfo {
            version: "0.5.4".into(),
            build: "20".into(),
            os_version: "Windows 10.0.22631".into(),
        },
        UploadPlatform::Windows,
        None,
        None,
        Some(&virtual_ifaces),
    );
    let global_findings = disc_report["findings"].as_array().unwrap();
    assert!(global_findings.iter().any(|v| v == "lanDiscoveryBlocked"));
    assert!(
        global_findings
            .iter()
            .any(|v| v == "importedOfflineInCloud")
    );
    assert_eq!(disc_report["macOS"], "10.0.22631");
    assert_eq!(disc_report["platform"], "windows");

    // Code normalization & version comparison
    assert_eq!(
        normalize_report_code("mj 2g9m-ah3w").as_deref(),
        Some("MJ-2G9M-AH3W")
    );
    assert_eq!(normalize_report_code("invalid"), None);
    assert_eq!(
        compare_versions(("0.5.4", "20"), ("0.5.3", "19")),
        Ordering::Greater
    );
    assert_eq!(
        compare_versions(("0.5.4", "20"), ("0.5.4", "19")),
        Ordering::Greater
    );

    // Three-state local verification: protocol fixed while local offline/token remains => Improved
    let previous = BaselineSnapshot {
        paired: true,
        device_count: 3,
        offline_count: 1,
        offline_models: vec!["yeelink.light.lamp4".into()],
        token_rejected_models: vec!["yeelink.light.lamp4".into()],
        protocol_error_models: vec!["dmaker.airfresh.a1".into()],
        different_subnet_count: 0,
        missing_spec_count: 0,
        missing_spec_models: vec![],
        home_failure_count: 2,
        finding_codes: vec!["propertyAckTimeout".into(), "tokenRejected".into()],
    };
    let current_improved = BaselineSnapshot {
        paired: true,
        device_count: 3,
        offline_count: 1,
        offline_models: vec!["yeelink.light.lamp4".into()],
        token_rejected_models: vec!["yeelink.light.lamp4".into()],
        protocol_error_models: vec![],
        different_subnet_count: 0,
        missing_spec_count: 0,
        missing_spec_models: vec![],
        home_failure_count: 0,
        finding_codes: vec!["tokenRejected".into()],
    };
    let check_improved = evaluate_local_fix(
        &previous,
        Some(FeedbackCategory::Status),
        &current_improved,
        SystemTime::now(),
    );
    assert_eq!(check_improved.verdict, VerificationVerdict::Improved);
    assert_eq!(
        check_improved.resolved_protocol_models,
        vec!["dmaker.airfresh.a1"]
    );

    let current_clean = BaselineSnapshot {
        paired: true,
        device_count: 3,
        ..Default::default()
    };
    let check_resolved = evaluate_local_fix(
        &previous,
        Some(FeedbackCategory::Status),
        &current_clean,
        SystemTime::now(),
    );
    assert_eq!(check_resolved.verdict, VerificationVerdict::LooksResolved);

    // Saved record persistence & 30-day expiration
    let tmp = tempfile::tempdir().unwrap();
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let record = SavedDiagnosticRecord {
        code: "MJ-2G9M-AH3W".into(),
        submitted_at_epoch_secs: now_secs,
        expires_at: None,
        app_version: "0.5.3".into(),
        app_build: "19".into(),
        category: Some(FeedbackCategory::Status),
        baseline: previous,
    };
    save_record(Some(tmp.path()), Some(&record));
    assert_eq!(
        load_saved_record(Some(tmp.path()), SystemTime::now()),
        Some(record.clone())
    );
    let expired_time = SystemTime::now() + Duration::from_secs(31 * 86_400);
    assert_eq!(load_saved_record(Some(tmp.path()), expired_time), None);
}

#[test]
fn passive_gateway_classification_zero_bridgeable_hint_and_transient_finding_filtering() {
    use mijialan_core::{Specification, store::SkippedDeviceRecord};
    use mijialan_homekit::diagnostics::{
        FollowUpContext, LocalEnvironmentHintKind, is_session_transient_finding,
        local_environment_hints, upload_report_with_context,
    };

    let passive_gateway_spec = r#"{
      "type": "urn:miot-spec-v2:device:gateway:0000A019:cgllc-s1:1",
      "description": "Gateway",
      "services": [
        {
          "iid": 1,
          "type": "urn:miot-spec-v2:service:device-information:00007801:cgllc-s1:1",
          "description": "Device Information",
          "properties": [
            {"iid": 1, "type": "urn:miot-spec-v2:property:manufacturer:00000001:cgllc-s1:1", "format": "string", "access": ["read"]},
            {"iid": 2, "type": "urn:miot-spec-v2:property:model:00000002:cgllc-s1:1", "format": "string", "access": ["read"]}
          ]
        }
      ]
    }"#;
    let gateway_with_light_spec = r#"{
      "type": "urn:miot-spec-v2:device:gateway:0000A019:test-lightgw:1",
      "description": "Gateway",
      "services": [
        {
          "iid": 1,
          "type": "urn:miot-spec-v2:service:device-information:00007801:test-lightgw:1",
          "properties": []
        },
        {
          "iid": 2,
          "type": "urn:miot-spec-v2:service:light:00007802:test-lightgw:1",
          "properties": [
            {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:test-lightgw:1", "format": "bool", "access": ["read", "write"]}
          ]
        }
      ]
    }"#;
    let unadapted_action_only_gateway_spec = r#"{
      "type": "urn:miot-spec-v2:device:gateway:0000A019:lumi-v3:1",
      "description": "Gateway",
      "services": [
        {
          "iid": 2,
          "type": "urn:miot-spec-v2:service:arming:00007802:lumi-v3:1",
          "actions": [
            {"iid": 1, "type": "urn:miot-spec-v2:action:arm:00002801:lumi-v3:1", "in": []}
          ]
        }
      ]
    }"#;

    let passive = Specification::for_model("cgllc.gateway.s1", passive_gateway_spec).unwrap();
    assert!(passive.is_loaded());
    assert!(passive.has_empty_capability_spec());
    assert!(passive.has_no_usable_capabilities());
    assert!(passive.is_passive_gateway());

    let light_gw =
        Specification::for_model("test.gateway.light1", gateway_with_light_spec).unwrap();
    assert!(light_gw.is_loaded());
    assert!(!light_gw.has_empty_capability_spec());
    assert!(!light_gw.has_no_usable_capabilities());
    assert!(!light_gw.is_passive_gateway());

    let unadapted_gw =
        Specification::for_model("lumi.gateway.v3", unadapted_action_only_gateway_spec).unwrap();
    assert!(unadapted_gw.is_loaded());
    assert!(!unadapted_gw.has_empty_capability_spec());
    assert!(!unadapted_gw.is_passive_gateway());
    assert!(unadapted_gw.has_no_usable_capabilities());

    // End-to-end local hint when only a passive gateway is imported alongside skipped BLE / Mesh / router devices.
    let store = Arc::new(Store::memory());
    store
        .cache_spec("cgllc.gateway.s1", passive_gateway_spec)
        .unwrap();
    let token = Token::parse("00112233445566778899aabbccddeeff").unwrap();
    store
        .put(
            Device {
                did: "gw-1".into(),
                name: "青萍蓝牙网关".into(),
                model: "cgllc.gateway.s1".into(),
                host: Ipv4Addr::new(192, 168, 31, 15),
                room: "客厅".into(),
                port: 54321,
                bridged: true,
            },
            &token,
        )
        .unwrap();
    store
        .update(|cfg| {
            cfg.skipped = vec![
                SkippedDeviceRecord {
                    model: "miaomiaoce.sensor_ht.t2".into(),
                    reason: "bluetooth".into(),
                },
                SkippedDeviceRecord {
                    model: "miaomiaoce.sensor_ht.t2".into(),
                    reason: "bluetooth".into(),
                },
                SkippedDeviceRecord {
                    model: "cleargrass.sensor_ht.dk1".into(),
                    reason: "bluetooth".into(),
                },
                SkippedDeviceRecord {
                    model: "ftd.light.ftdlmp".into(),
                    reason: "bluetoothMesh".into(),
                },
                SkippedDeviceRecord {
                    model: "xiaomi.router.r4a".into(),
                    reason: "unsupportedLanCategory".into(),
                },
            ];
        })
        .unwrap();
    let engine = Engine::new(store, false);
    let home = HomeKit::new(Arc::new(Engine::demo()));
    let hints = local_environment_hints(&engine, &home, Some(&[]));
    let gw_hint = hints
        .iter()
        .find(|h| {
            h.kind
                == LocalEnvironmentHintKind::NoBridgeableHomeKitDevices {
                    passive_gateway_count: 1,
                    skipped_bluetooth_count: 4,
                }
        })
        .expect("expected zero-bridgeable hint for passive gateway home");
    assert!(!gw_hint.is_self_service_actionable());

    // Session-transient pairing findings filtering
    let transient_codes = vec![
        "homeKitResetOutcome:bridgeRunning".to_string(),
        "homeKitPairingAttempt:setupCompletedWithoutVerifiedSession".to_string(),
        "homeKitPairingHomeResult:otherError".to_string(),
        "homeKitResetFailed".to_string(),
    ];
    for code in &transient_codes {
        assert!(is_session_transient_finding(code));
    }
    assert!(!is_session_transient_finding(
        "bridgeNotFoundInLocalBonjour"
    ));
    assert!(!is_session_transient_finding("deviceOnDifferentSubnet"));

    let paired_transient_baseline = BaselineSnapshot {
        paired: true,
        device_count: 1,
        finding_codes: transient_codes.clone(),
        ..Default::default()
    };
    let clean_after_restart = BaselineSnapshot {
        paired: true,
        device_count: 1,
        ..Default::default()
    };
    let empty_bridge_check = evaluate_local_fix(
        &paired_transient_baseline,
        None,
        &clean_after_restart,
        SystemTime::now(),
    );
    assert_eq!(
        empty_bridge_check.verdict,
        VerificationVerdict::NoTechnicalAnomalyRecorded
    );
    assert!(empty_bridge_check.resolved_findings.is_empty());

    let unpaired_baseline = BaselineSnapshot {
        paired: false,
        device_count: 1,
        finding_codes: vec![
            "homeKitPairingAttempt:pairSetupDidNotComplete".into(),
            "homeKitPairingHomeResult:otherError".into(),
        ],
        ..Default::default()
    };
    let still_unpaired = BaselineSnapshot {
        paired: false,
        device_count: 1,
        ..Default::default()
    };
    assert_eq!(
        evaluate_local_fix(&unpaired_baseline, None, &still_unpaired, SystemTime::now()).verdict,
        VerificationVerdict::IssuesPersist
    );
    assert_eq!(
        evaluate_local_fix(
            &unpaired_baseline,
            None,
            &clean_after_restart,
            SystemTime::now()
        )
        .verdict,
        VerificationVerdict::LooksResolved
    );

    let mut follow_up = FollowUpContext::still_reproducing("MJ-5NFC-6FP7".to_string());
    follow_up.previous_app_version = Some("0.5.5".into());
    follow_up.previous_findings = [
        transient_codes.clone(),
        vec!["deviceOnDifferentSubnet".into()],
    ]
    .concat();
    follow_up.resolved_findings =
        [transient_codes, vec!["deviceOnDifferentSubnet".into()]].concat();
    let payload = upload_report_with_context(
        &engine,
        &HomeKit::new(Arc::new(Engine::demo())),
        &ApplicationInfo::default(),
        UploadPlatform::Macos,
        None,
        Some(&follow_up),
        Some(&[]),
    );
    assert_eq!(
        payload["followUp"]["previousFindings"],
        json!(["deviceOnDifferentSubnet"])
    );
    assert_eq!(
        payload["followUp"]["resolvedFindings"],
        json!(["deviceOnDifferentSubnet"])
    );
}
