use mijialan_core::{Device, Engine, Store, Token};
use mijialan_homekit::{
    HomeKit,
    diagnostics::{self, ApplicationInfo},
    mapping::{self, Layout},
};
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, atomic::Ordering},
    time::SystemTime,
};

mod support;

#[test]
fn exported_fields_match_native_without_reading_or_creating_bridge_credentials() {
    let store = Arc::new(Store::memory());
    let token = "00112233445566778899aabbccddeeff";
    store
        .put(
            Device {
                did: "123".into(),
                name: "落地扇".into(),
                model: "dmaker.fan.p28".into(),
                host: Ipv4Addr::new(192, 168, 31, 57),
                room: "private room".into(),
                port: 54321,
                bridged: true,
            },
            &Token::parse(token).unwrap(),
        )
        .unwrap();
    // Deliberately invalid: an exporter must not decode, replace or serialize identity material.
    store
        .vault
        .set(
            "homekit:identity",
            Some("PAIRING_SECRET_MUST_NOT_BE_READ".into()),
        )
        .unwrap();
    let engine = Arc::new(Engine::new(store.clone(), false));
    let bridge = HomeKit::new(engine.clone());
    let data = diagnostics::report(
        &engine,
        &bridge,
        &ApplicationInfo::default(),
        SystemTime::UNIX_EPOCH,
    );
    let text = serde_json::to_string(&data).unwrap();
    for secret in [
        token,
        "192.168.31.57",
        "private room",
        "PAIRING_SECRET_MUST_NOT_BE_READ",
    ] {
        assert!(!text.contains(secret), "{secret}");
    }
    assert_eq!(data["recordedAt"], "1970-01-01T00:00:00.000Z");
    assert_eq!(data["app"]["implementation"], "rust");
    assert_eq!(data["devices"][0]["did"], "123");
    assert_eq!(data["devices"][0]["homeIncluded"], true);
    assert_eq!(data["devices"][0]["homeKitSupported"], true);
    assert!(
        data["devices"][0]["specType"]
            .as_str()
            .unwrap()
            .starts_with("urn:miot-spec")
    );
    assert_eq!(data["bridge"], "stopped");
    assert_eq!(data["pairingStateKnown"], false);
    assert!(!bridge.info().running);
    assert_eq!(
        store.vault.get("homekit:identity").unwrap().unwrap(),
        "PAIRING_SECRET_MUST_NOT_BE_READ"
    );
}

#[test]
fn report_explains_the_same_failures_as_homekit_reads_and_drops_them_after_recovery() {
    let fixture = support::MiotDevice::start();
    let store = Arc::new(Store::memory());
    store
        .put(
            Device {
                did: "77".into(),
                name: "Fixture Purifier".into(),
                model: "zhimi.airpurifier.rma1".into(),
                host: Ipv4Addr::LOCALHOST,
                room: String::new(),
                port: fixture.port,
                bridged: true,
            },
            &Token::parse(support::TOKEN).unwrap(),
        )
        .unwrap();
    let engine = Arc::new(Engine::new(store, false));
    fixture.phase.store(1, Ordering::SeqCst);
    engine.refresh("77").unwrap();
    let bridge = HomeKit::new(engine.clone());
    bridge
        .start_at(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), false)
        .unwrap();
    let original = bridge.info();
    let database = mapping::build(&engine, &mut Layout::default());
    let snapshot = bridge.diagnostic_snapshot(&engine.states());
    assert!(!snapshot.read_failures.is_empty());
    for failure in &snapshot.read_failures {
        assert_eq!(
            database.read(&engine, failure.aid, failure.iid, false),
            Err(failure.status)
        );
        assert!(failure.source.starts_with("p:"));
    }
    let report = diagnostics::report(
        &engine,
        &bridge,
        &ApplicationInfo::default(),
        SystemTime::now(),
    );
    let device = &report["devices"][0];
    assert_eq!(
        device["homeKitReadFailures"].as_array().unwrap().len(),
        snapshot.read_failures.len()
    );
    assert!(device["lastSeen"].as_str().is_some());
    assert_eq!(device["isProbing"], false);
    let text = report.to_string();
    for secret in [
        support::TOKEN,
        original.code.as_str(),
        original.uri.as_str(),
        "127.0.0.1",
    ] {
        assert!(!text.contains(secret));
    }
    fixture.phase.store(0, Ordering::SeqCst);
    engine.refresh("77").unwrap();
    assert!(
        bridge
            .diagnostic_snapshot(&engine.states())
            .read_failures
            .is_empty()
    );
    assert_eq!(bridge.info().uri, original.uri);
    bridge.stop();
    assert_eq!(fixture.writes.load(Ordering::SeqCst), 0);
    assert!(fixture.commands.lock().unwrap().is_empty());
}

#[test]
fn diagnostic_redaction_covers_nested_data_errors_ipv6_and_setup_codes() {
    let values = [
        "00112233445566778899aabbccddeeff",
        "AA:BB:CC:DD:EE:FF",
        "192.168.31.57",
        "fe80::1234%en0",
        "123-45-678",
        "X-HM://001234ABCD",
        "password=hunter2",
        "token: plainSecret",
        "privateKey=Base64PrivateSigningKey==",
    ];
    for value in values {
        let output = diagnostics::redact(value);
        assert!(!output.contains(value), "not redacted: {value} -> {output}");
    }
    for safe in [
        "p:2:1 Direct",
        "urn:miot-spec-v2:device:fan:0000A005:dmaker-p28:1",
        "-70402",
    ] {
        assert_eq!(diagnostics::redact(safe), safe);
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("report.json");
    diagnostics::write_report(&path,&json!({"devices":[{"name":"台灯", "readings":[{"value":{
        "token":"NOT_FOR_EXPORT", "wifi-password":"NOT_FOR_EXPORT", "wifiPassword":"NOT_FOR_EXPORT", "privateKey":"NOT_FOR_EXPORT", "pairingKey":"NOT_FOR_EXPORT", "refreshToken":"NOT_FOR_EXPORT", "state":"on", "address":"192.168.31.57"}}]}]})).unwrap();
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.contains("NOT_FOR_EXPORT"));
    assert!(!text.contains("192.168.31.57"));
    assert!(text.contains("台灯") && text.contains("on"));
}

#[test]
fn exports_are_private_complete_and_do_not_overwrite_existing_files() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory
        .path()
        .join(diagnostics::suggested_name(SystemTime::UNIX_EPOCH));
    assert!(!path.file_name().unwrap().to_string_lossy().contains(':'));
    diagnostics::write_report(&path, &json!({"recordedAt":"now","devices":[]})).unwrap();
    let before = std::fs::read(&path).unwrap();
    assert!(diagnostics::write_report(&path, &json!({"different":true})).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    serde_json::from_slice::<Value>(&before).unwrap();
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o077,
            0
        );
    }
}

#[test]
fn failed_credential_reads_clear_probe_activity_and_do_not_retain_removed_devices() {
    let store = Arc::new(Store::memory());
    store
        .update(|config| {
            config.devices.push(Device {
                did: "no-token".into(),
                name: "Fixture".into(),
                model: "dmaker.fan.p28".into(),
                host: Ipv4Addr::LOCALHOST,
                room: String::new(),
                port: 1,
                bridged: true,
            })
        })
        .unwrap();
    let engine = Engine::new(store, false);
    assert!(engine.refresh("no-token").is_err());
    let probes = engine.probe_diagnostics();
    assert_eq!(probes["no-token"].active_probes, 0);
    assert!(probes["no-token"].last_seen.is_none());
    engine.remove("no-token").unwrap();
    assert!(!engine.probe_diagnostics().contains_key("no-token"));
    assert!(engine.refresh("removed").is_err());
    assert!(!engine.probe_diagnostics().contains_key("removed"));
}

#[test]
fn upload_report_enforces_zero_privacy_schema_2_without_names_values_or_dids() {
    let fixture = support::MiotDevice::start();
    let store = Arc::new(Store::memory());
    let secret_token = support::TOKEN;
    store
        .put(
            Device {
                did: "987654321".into(),
                name: "日曜的主卧空气净化器".into(),
                model: "zhimi.airpurifier.rma1".into(),
                host: Ipv4Addr::LOCALHOST,
                room: "主卧私密房间".into(),
                port: fixture.port,
                bridged: true,
            },
            &Token::parse(secret_token).unwrap(),
        )
        .unwrap();
    store
        .put(
            Device {
                did: "112233445".into(),
                name: "未知实验设备".into(),
                model: "custom.unknown.v1".into(),
                host: Ipv4Addr::new(192, 168, 50, 88),
                room: "书房".into(),
                port: 54321,
                bridged: false,
            },
            &Token::parse(secret_token).unwrap(),
        )
        .unwrap();

    let engine = Arc::new(Engine::new(store, false));
    fixture.phase.store(1, Ordering::SeqCst);
    engine.refresh("987654321").unwrap();

    let bridge = HomeKit::new(engine.clone());
    bridge
        .start_at(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), false)
        .unwrap();

    let app = ApplicationInfo {
        version: "0.5.0".into(),
        build: "18".into(),
        os_version: "Version 15.4.1 (Build 24E263)".into(),
    };
    let payload =
        diagnostics::upload_report(&engine, &bridge, &app, diagnostics::UploadPlatform::Windows);
    bridge.stop();

    assert_eq!(payload["schema"], 2);
    assert_eq!(payload["platform"], "windows");
    assert_eq!(payload["macOS"], "15.4.1");
    assert_eq!(payload["app"], json!({"version": "0.5.0", "build": "18"}));
    assert!(payload.get("recordedAt").is_none());
    assert!(payload.get("language").is_none());

    let devices = payload["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 1);
    let purifier = &devices[0];
    assert_eq!(purifier["id"], "device-1");
    assert_eq!(purifier["model"], "zhimi.airpurifier.rma1");
    assert!(purifier.get("did").is_none());
    assert!(purifier.get("name").is_none());
    assert!(purifier.get("lastSeen").is_none());

    let readings = purifier["readings"].as_array().unwrap();
    assert!(!readings.is_empty());
    for reading in readings {
        assert!(
            reading.get("value").is_none(),
            "raw value must never be uploaded"
        );
        assert!(reading.get("updatedAt").is_none());
        assert!(reading["valueKind"].as_str().is_some());
    }
    let failures = purifier["homeKitReadFailures"].as_array().unwrap();
    assert!(!failures.is_empty());
    for failure in failures {
        assert!(failure.get("aid").is_none());
        assert!(failure.get("iid").is_none());
    }

    let missing = payload["devicesWithoutSpecs"].as_array().unwrap();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0]["id"], "device-2");
    assert_eq!(missing[0]["model"], "custom.unknown.v1");

    let serialized = serde_json::to_string(&payload).unwrap();
    for forbidden in [
        secret_token,
        "987654321",
        "112233445",
        "日曜的主卧空气净化器",
        "未知实验设备",
        "主卧私密房间",
        "书房",
        "192.168.50.88",
        "127.0.0.1",
        "24E263",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "upload payload leaked forbidden text: {forbidden}"
        );
    }
}

#[test]
fn upload_client_enforces_https_fixed_headers_and_parses_receipt_and_rate_limits() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    for rejected in [
        "http://diagnostics.ipocket.xyz/api/v1/diagnostics",
        "http://192.168.1.10:8787/api/v1/diagnostics",
        "ftp://diagnostics.ipocket.xyz/api/v1/diagnostics",
    ] {
        let url = reqwest::Url::parse(rejected).unwrap();
        assert_eq!(
            diagnostics::validate_upload_endpoint(&url),
            Err(diagnostics::UploadError::InsecureEndpoint)
        );
    }
    for allowed in [
        "https://diagnostics.ipocket.xyz/api/v1/diagnostics",
        "http://127.0.0.1:8787/api/v1/diagnostics",
        "http://localhost:8787/api/v1/diagnostics",
    ] {
        let url = reqwest::Url::parse(allowed).unwrap();
        assert!(diagnostics::validate_upload_endpoint(&url).is_ok());
    }

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = reqwest::Url::parse(&format!(
        "http://{}/api/v1/diagnostics",
        server.local_addr().unwrap()
    ))
    .unwrap();

    let handle = std::thread::spawn(move || {
        // First request: 201 Created with receipt
        let (mut stream, _) = server.accept().unwrap();
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap();
        let raw = String::from_utf8_lossy(&buf[..n]).to_lowercase();
        assert!(raw.contains("user-agent: mijialan\r\n"));
        assert!(raw.contains("accept-language: en\r\n"));
        assert!(!raw.contains("cookie:"));
        let body =
            r#"{"code":"MJ-ABCD-2345","expiresAt":"2027-01-12T00:00:00Z","retentionDays":30}"#;
        let reply = format!(
            "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).unwrap();

        // Second request: 429 Too Many Requests with Retry-After: 48
        let (mut stream, _) = server.accept().unwrap();
        let _ = stream.read(&mut buf).unwrap();
        let body = r#"{"error":"rate limit exceeded"}"#;
        let reply = format!(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 48\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).unwrap();
    });

    let receipt = diagnostics::send_upload_payload(b"{}", &endpoint).unwrap();
    assert_eq!(receipt.code, "MJ-ABCD-2345");
    assert_eq!(receipt.retention_days, Some(30));

    let limited = diagnostics::send_upload_payload(b"{}", &endpoint).unwrap_err();
    assert_eq!(limited, diagnostics::UploadError::RateLimited(Some(48)));

    handle.join().unwrap();
}

#[test]
fn feedback_sanitization_strips_secrets_contacts_cjk_adjacent_identifiers_and_bounds_length() {
    use diagnostics::{
        DiagnosticFeedback, FeedbackCategory, MAX_FEEDBACK_MESSAGE_CHARS, sanitize_feedback_message,
    };

    let mixed = concat!(
        "路由器192.168.31.57连不上，配对码123-45-678或X-HM://001234ABCD扫不上\r\n\r\n\r\n",
        "令牌00112233445566778899aabbccddeeff网卡AA:BB:CC:DD:EE:FF，",
        "手机138-1234-5678 139 8765 4321直连13612345678，",
        "邮箱user.name+tag@example.com，账号did是987654321，错误码 -70402 正常保留\x00\x07"
    );
    let cleaned = sanitize_feedback_message(mixed);
    for secret in [
        "192.168.31.57",
        "123-45-678",
        "X-HM://001234ABCD",
        "00112233445566778899aabbccddeeff",
        "AA:BB:CC:DD:EE:FF",
        "138-1234-5678",
        "139 8765 4321",
        "13612345678",
        "user.name+tag@example.com",
        "987654321",
        "\r",
        "\x00",
        "\x07",
        "\n\n\n",
    ] {
        assert!(
            !cleaned.contains(secret),
            "feedback leaked forbidden fragment: {secret} in {cleaned}"
        );
    }
    assert!(cleaned.contains("-70402"), "technical error code preserved");
    assert!(cleaned.contains("路由器") && cleaned.contains("扫不上"));

    let overlong = "故".repeat(620);
    let truncated = sanitize_feedback_message(&overlong);
    assert_eq!(truncated.chars().count(), MAX_FEEDBACK_MESSAGE_CHARS);

    let store = Arc::new(Store::memory());
    let engine = Arc::new(Engine::new(store, false));
    let bridge = HomeKit::new(engine.clone());
    let app = ApplicationInfo {
        version: "0.5.1".into(),
        build: "19".into(),
        os_version: "15.4".into(),
    };

    let empty_fb = DiagnosticFeedback {
        category: None,
        message: "   \n\t  ".into(),
    };
    let without_fb = diagnostics::upload_report_with_feedback(
        &engine,
        &bridge,
        &app,
        diagnostics::UploadPlatform::Macos,
        Some(&empty_fb),
    );
    assert!(without_fb.get("feedback").is_none());

    let category_only = DiagnosticFeedback {
        category: Some(FeedbackCategory::Pairing),
        message: "   ".into(),
    };
    let with_cat = diagnostics::upload_report_with_feedback(
        &engine,
        &bridge,
        &app,
        diagnostics::UploadPlatform::Macos,
        Some(&category_only),
    );
    assert_eq!(with_cat["feedback"], json!({"category": "pairing"}));

    let full_fb = DiagnosticFeedback {
        category: Some(FeedbackCategory::Offline),
        message: "净化器在 192.168.1.9 唤醒后离线，联系 me@test.org".into(),
    };
    let with_full = diagnostics::upload_report_with_feedback(
        &engine,
        &bridge,
        &app,
        diagnostics::UploadPlatform::Windows,
        Some(&full_fb),
    );
    assert_eq!(with_full["feedback"]["category"], "offline");
    let msg = with_full["feedback"]["message"].as_str().unwrap();
    assert!(!msg.contains("192.168.1.9") && !msg.contains("me@test.org"));
}
