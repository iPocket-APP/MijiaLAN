use mijialan_core::{
    Engine, Error, MiioClient, Specification, Store, Token,
    cloud::classify_cloud_device,
    legacy::Profile,
    naming,
    packet::{self, Header},
    spec::ValidationFailureReason,
};
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, UdpSocket},
    sync::Arc,
    thread,
    time::Duration,
};

const TEST_TOKEN: &str = "00112233445566778899aabbccddeeff";

fn airfresh_spec(model_urn: &str, favourite_val: i64, sleep_val: i64) -> String {
    json!({
        "type": model_urn,
        "services": [
            {
                "iid": 2,
                "type": "urn:miot-spec-v2:service:air-fresh:00007822:dmaker-a1:1",
                "properties": [
                    {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:dmaker-a1:1", "format": "bool", "access": ["read", "write"]},
                    {
                        "iid": 2,
                        "type": "urn:miot-spec-v2:property:mode:00000008:dmaker-a1:1",
                        "format": "uint8",
                        "access": ["read", "write"],
                        "value-list": [
                            {"value": 0, "description": "Auto"},
                            {"value": favourite_val, "description": "Favorite"},
                            {"value": sleep_val, "description": "Sleep"}
                        ]
                    },
                    {"iid": 3, "type": "urn:miot-spec-v2:property:heater:00000026:dmaker-a1:1", "format": "bool", "access": ["read", "write"]}
                ]
            },
            {
                "iid": 3,
                "type": "urn:miot-spec-v2:service:environment:0000780A:dmaker-a1:1",
                "properties": [
                    {"iid": 1, "type": "urn:miot-spec-v2:property:pm2.5-density:00000034:dmaker-a1:1", "format": "uint16", "access": ["read"], "value-range": [0, 1000, 1]},
                    {"iid": 2, "type": "urn:miot-spec-v2:property:co2-density:0000004B:dmaker-a1:1", "format": "uint16", "access": ["read"], "value-range": [0, 5000, 1]}
                ]
            },
            {
                "iid": 7,
                "type": "urn:miot-spec-v2:service:air-fresh-favorite:00007864:dmaker-a1:1",
                "properties": [
                    {
                        "iid": 1,
                        "type": "urn:miot-spec-v2:property:fan-level:00000016:dmaker-a1:1",
                        "format": "uint8",
                        "access": ["read", "write"],
                        "value-range": [0, 12, 1]
                    }
                ]
            }
        ]
    })
    .to_string()
}

#[test]
fn legacy_airfresh_profiles_and_philips_candle2_match_native_mappings() {
    assert!(Profile::for_model("philips.light.candle2").is_some());

    let a1 = Profile::for_model("dmaker.airfresh.a1").expect("dmaker.airfresh.a1 profile");
    let a1_speed = a1
        .properties
        .iter()
        .find(|p| p.siid == 7 && p.piid == 1)
        .unwrap();
    // 60..=150 m3/h maps to 0..=12 with rounding and clamping.
    assert_eq!(
        mijialan_core::legacy::read_transform(&a1_speed.read, &json!(60), "uint8"),
        Some(json!(0))
    );
    assert_eq!(
        mijialan_core::legacy::read_transform(&a1_speed.read, &json!(105), "uint8"),
        Some(json!(6))
    );
    assert_eq!(
        mijialan_core::legacy::read_transform(&a1_speed.read, &json!(150), "uint8"),
        Some(json!(12))
    );
    assert_eq!(
        mijialan_core::legacy::read_transform(&a1_speed.read, &json!(200), "uint8"),
        Some(json!(12))
    );
    // Write 1 -> round(1 * 7.5 + 60) = 68 (not trunc 67).
    assert_eq!(
        mijialan_core::legacy::write_transform(a1_speed.write.as_ref().unwrap(), &json!(1)),
        Some(("set_favourite_speed".into(), vec![json!(68)]))
    );
    let a1_power = a1
        .properties
        .iter()
        .find(|p| p.siid == 2 && p.piid == 1)
        .unwrap();
    assert_eq!(
        mijialan_core::legacy::write_transform(a1_power.write.as_ref().unwrap(), &json!(true)),
        Some(("set_power".into(), vec![json!(true)]))
    );
    let a1_mode = a1
        .properties
        .iter()
        .find(|p| p.siid == 2 && p.piid == 2)
        .unwrap();
    assert_eq!(
        mijialan_core::legacy::read_transform(&a1_mode.read, &json!("favourite"), "uint8"),
        Some(json!(1))
    );

    let t2017 = Profile::for_model("dmaker.airfresh.t2017").expect("dmaker.airfresh.t2017 profile");
    let t_mode = t2017
        .properties
        .iter()
        .find(|p| p.siid == 2 && p.piid == 2)
        .unwrap();
    assert_eq!(
        mijialan_core::legacy::read_transform(&t_mode.read, &json!("favourite"), "uint8"),
        Some(json!(2))
    );
    assert_eq!(
        mijialan_core::legacy::read_transform(&t_mode.read, &json!("sleep"), "uint8"),
        Some(json!(1))
    );
    let t_speed = t2017
        .properties
        .iter()
        .find(|p| p.siid == 7 && p.piid == 1)
        .unwrap();
    assert_eq!(
        mijialan_core::legacy::write_transform(t_speed.write.as_ref().unwrap(), &json!(12)),
        Some(("set_favourite_speed".into(), vec![json!(300)]))
    );

    let spec_text = airfresh_spec(
        "urn:miot-spec-v2:device:air-fresh:0000A012:dmaker-a1:3",
        1,
        2,
    );
    let spec = Specification::for_model("dmaker.airfresh.a1", &spec_text).unwrap();
    assert_eq!(
        spec.diagnostic_spec_access("dmaker.airfresh.a1"),
        "legacyMiio"
    );
    assert!(
        spec.properties
            .iter()
            .any(|p| p.siid == 7 && p.piid == 1 && p.writable)
    );
}

#[test]
fn cloud_import_filters_non_lan_protocols_by_pid_and_id_prefixes() {
    let valid_token = TEST_TOKEN;
    let cases = [
        (
            json!({"did":"blt.3.abc","name":"BLE Sensor","model":"miaomiaoce.sensor_ht.t2","token":valid_token,"localip":"192.168.1.5"}),
            "bluetooth",
            true,
        ),
        (
            json!({"did":"101","pid":6,"name":"BLE Lock","model":"lumi.lock.mcn01","token":valid_token,"localip":"192.168.1.6"}),
            "bluetooth",
            true,
        ),
        (
            json!({"did":"102","pid":16,"name":"Mesh Light","model":"lemesh.light.wy0a02","token":valid_token,"localip":"192.168.1.7"}),
            "bluetoothMesh",
            true,
        ),
        (
            json!({"did":"103","pid":"15","name":"IR AC","model":"miir.aircondition.ir01","token":valid_token,"localip":"192.168.1.8"}),
            "infraredVirtual",
            true,
        ),
        (
            json!({"did":"104","pid":17,"name":"Group","model":"xiaomi.light.group","token":valid_token,"localip":"192.168.1.9"}),
            "virtualGroup",
            true,
        ),
        (
            json!({"did":"group.55","name":"Cloud Group","model":"yeelink.light.group","token":valid_token,"localip":"192.168.1.10"}),
            "cloudGroup",
            true,
        ),
        (
            json!({"did":"105","pid":3,"name":"Zigbee Sub","model":"lumi.sensor_switch.v2","token":valid_token,"localip":"192.168.1.11"}),
            "gatewaySubdevice",
            true,
        ),
        (
            json!({"did":"106","parent_id":"999","name":"Sub","model":"lumi.switch.n1","token":valid_token,"localip":"192.168.1.12"}),
            "gatewaySubdevice",
            true,
        ),
        (
            json!({"did":"107","pid":0,"name":"No Token","model":"yeelink.light.lamp4","token":"","localip":"192.168.1.13"}),
            "missingToken",
            false,
        ),
        (
            json!({"did":"108","pid":8,"name":"No IP","model":"yeelink.light.lamp4","token":valid_token,"localip":""}),
            "missingLocalIP",
            false,
        ),
    ];
    for (item, expected_reason, expected_unsupported) in cases {
        let skipped = classify_cloud_device(&item).unwrap_err();
        assert_eq!(skipped.reason_code, expected_reason, "item={item}");
        assert_eq!(skipped.unsupported_lan, expected_unsupported, "item={item}");
    }

    let ok = classify_cloud_device(&json!({
        "did": "200",
        "pid": 8,
        "name": "客厅吸顶灯",
        "model": "yeelink.light.ceiling1",
        "token": valid_token,
        "localip": "192.168.31.42",
        "isOnline": false,
        "spec_type": "urn:miot-spec-v2:device:light:0000A001:yeelink-ceiling1:1"
    }))
    .unwrap();
    assert_eq!(ok.cloud_pid, Some(8));
    assert_eq!(ok.did, "200");
    assert_eq!(ok.host, Ipv4Addr::new(192, 168, 31, 42));
    assert_eq!(ok.cloud_online, Some(false));

    // Non-LAN categories are skipped during import, while gateways remain importable.
    for (model, spec_type) in [
        (
            "xiaomi.router.rd08",
            "urn:miot-spec-v2:device:router:0000A036:xiaomi-rd08:1",
        ),
        (
            "xiaomi.wifispeaker.oh2p",
            "urn:miot-spec-v2:device:speaker:0000A015:xiaomi-oh2p:2",
        ),
        (
            "xiaomi.tv.v1",
            "urn:miot-spec-v2:device:television:0000A010:xiaomi-v1:2",
        ),
        (
            "xiaomi.camera.cw701",
            "urn:miot-spec-v2:device:camera:0000A01C:xiaomi-cw701:1",
        ),
        (
            "xiaomi.controller.oh4w",
            "urn:miot-spec-v2:device:control-panel:0000A099:xiaomi-oh4w:1",
        ),
        ("loock.lock.v1", ""),
    ] {
        let mut item = json!({
            "did": "300",
            "name": "Non-LAN",
            "model": model,
            "token": valid_token,
            "localip": "192.168.31.50",
        });
        if !spec_type.is_empty() {
            item["spec_type"] = json!(spec_type);
        }
        let skipped = classify_cloud_device(&item).unwrap_err();
        assert_eq!(
            skipped.reason_code, "unsupportedLanCategory",
            "model={model}"
        );
        assert!(skipped.unsupported_lan, "model={model}");
    }

    let gateway = classify_cloud_device(&json!({
        "did": "301",
        "pid": 12,
        "name": "有线网关",
        "model": "xiaomi.gateway.hub1",
        "token": valid_token,
        "localip": "192.168.31.51",
    }))
    .unwrap();
    assert_eq!(gateway.cloud_pid, Some(12));
}

#[test]
fn naming_and_spec_hardening_fix_tabs_spaces_zero_readings_and_gatt_only() {
    assert_eq!(
        naming::first_line("我的\t模式2的色温").as_deref(),
        Some("我的模式2的色温")
    );
    assert_eq!(
        naming::comment("我的 模式2亮度").as_deref(),
        Some("我的模式2亮度")
    );
    assert_eq!(
        naming::comment("地图类型 0:实时图 1:指哪图").as_deref(),
        Some("地图类型")
    );

    let gatt_spec = json!({
        "type": "urn:miot-spec-v2:device:light:0000A001:lemesh-wy0a02:1",
        "services": [
            {
                "iid": 2,
                "type": "urn:miot-spec-v2:service:light:00007802:lemesh-wy0a02:1",
                "properties": [
                    {
                        "iid": 1,
                        "type": "urn:miot-spec-v2:property:on:00000006:lemesh-wy0a02:1",
                        "format": "bool",
                        "access": ["read", "write"],
                        "gatt-access": ["read", "write"]
                    },
                    {
                        "iid": 2,
                        "type": "urn:miot-spec-v2:property:brightness:0000000D:lemesh-wy0a02:1",
                        "format": "uint8",
                        "access": ["read", "write"],
                        "gatt-access": ["read", "write"],
                        "unit": "percentage",
                        "value-range": [20, 100, 1]
                    },
                    {
                        "iid": 3,
                        "type": "urn:miot-spec-v2:property:color-temperature:0000000F:lemesh-wy0a02:1",
                        "format": "uint32",
                        "access": ["read", "write"],
                        "gatt-access": ["read", "write"],
                        "unit": "kelvin",
                        "value-range": [2700, 6500, 1]
                    },
                    {
                        "iid": 4,
                        "type": "urn:miot-spec-v2:property:enable-time-period:00000100:lemesh-wy0a02:1",
                        "format": "uint32",
                        "access": ["read", "write"],
                        "gatt-access": ["read"],
                        "value-range": [0, 86400, 1]
                    }
                ]
            }
        ]
    })
    .to_string();
    let spec = Specification::parse(&gatt_spec).unwrap();
    assert!(spec.is_bluetooth_gatt_only);
    assert_eq!(
        spec.diagnostic_spec_access("lemesh.light.wy0a02"),
        "gattOnly"
    );

    let brightness = spec
        .properties
        .iter()
        .find(|p| p.name == "brightness")
        .unwrap();
    assert_eq!(brightness.validate_reading(&json!(0)), Ok(()));
    assert!(brightness.validate(&json!(0)).is_err());

    let ct = spec
        .properties
        .iter()
        .find(|p| p.name == "color-temperature")
        .unwrap();
    assert_eq!(
        ct.validate_reading(&json!(0)),
        Err(ValidationFailureReason::BelowMinimum)
    );

    let time_period = spec
        .properties
        .iter()
        .find(|p| p.name == "enable-time-period")
        .unwrap();
    assert!(!time_period.writable);

    let curtain_spec = json!({
        "type": "urn:miot-spec-v2:device:curtain:0000A00C:dooya-m2:1",
        "services": [{
            "iid": 2,
            "type": "urn:miot-spec-v2:service:curtain:00007816:dooya-m2:1",
            "properties": [{
                "iid": 1,
                "type": "urn:miot-spec-v2:property:speed-level:00000023:dooya-m2:1",
                "format": "uint8",
                "access": ["read", "write"],
                "value-range": [1, 3, 1]
            }]
        }]
    })
    .to_string();
    let curtain = Specification::parse(&curtain_spec).unwrap();
    let title = curtain.properties[0].title.as_ref().unwrap();
    assert_eq!(title.zh, "开合速度");
    assert_eq!(title.en, "Opening Speed");
}

fn spawn_mock_miio(
    handler: impl Fn(&str, &Value) -> Option<Value> + Send + 'static,
    max_encrypted: usize,
) -> (u16, thread::JoinHandle<()>) {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let port = socket.local_addr().unwrap().port();
    let token = Token::parse(TEST_TOKEN).unwrap();
    let handle = thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut handled = 0usize;
        while handled < max_encrypted {
            let Ok((len, peer)) = socket.recv_from(&mut buf) else {
                break;
            };
            if len == packet::HEADER_LEN && buf[..len] == packet::HELLO {
                let mut reply = [0u8; 32];
                reply[..4].copy_from_slice(&[0x21, 0x31, 0x00, 0x20]);
                reply[8..12].copy_from_slice(&77u32.to_be_bytes());
                reply[12..16].copy_from_slice(&100u32.to_be_bytes());
                let _ = socket.send_to(&reply, peer);
                continue;
            }
            let Ok((
                Header {
                    device_id, stamp, ..
                },
                payload,
            )) = packet::decode(&buf[..len], &token)
            else {
                continue;
            };
            let req = mijialan_core::client::parse_json(&payload).unwrap();
            let id = req["id"].as_u64().unwrap();
            let method = req["method"].as_str().unwrap();
            handled += 1;
            if let Some(result) = handler(method, &req["params"]) {
                let mut body = serde_json::to_vec(&json!({"id": id, "result": result})).unwrap();
                body.push(0);
                let out = packet::encode(&body, &token, device_id, stamp + 1).unwrap();
                let _ = socket.send_to(&out, peer);
            }
        }
    });
    (port, handle)
}

#[test]
fn set_property_accepts_code_omitted_echo_and_rejects_mismatched_echo() {
    let (port, handle) = spawn_mock_miio(
        |method, params| match method {
            "set_properties" => {
                let val = &params[0]["value"];
                if val == &json!(true) {
                    Some(json!([{"did": "77", "siid": 2, "piid": 1, "value": true}]))
                } else {
                    Some(
                        json!([{"did": "77", "siid": 2, "piid": 1, "value": true, "error": "bad"}]),
                    )
                }
            }
            _ => None,
        },
        2,
    );
    let mut client =
        MiioClient::with_port(Ipv4Addr::LOCALHOST, port, Token::parse(TEST_TOKEN).unwrap());
    client.set_timeout(Duration::from_millis(500));
    assert!(client.set_property("77", 2, 1, json!(true)).is_ok());
    assert!(client.set_property("77", 2, 1, json!(false)).is_err());
    handle.join().unwrap();
}

#[test]
fn silent_drop_after_miio_info_backs_off_while_keeping_device_online() {
    // Simulates isa.camera.hlzoom: answers hello and miIO.info, then silently drops get_properties.
    let (port, handle) = spawn_mock_miio(
        |method, _| match method {
            "miIO.info" => Some(json!({"model": "isa.camera.hlzoom", "fw_ver": "4.3.2_0100"})),
            "get_properties" => None,
            _ => None,
        },
        4,
    );
    let store = Arc::new(Store::memory());
    let cam_spec = json!({
        "type": "urn:miot-spec-v2:device:camera:0000A01C:isa-hlzoom:1",
        "services": [{
            "iid": 2,
            "type": "urn:miot-spec-v2:service:camera-control:0000782F:isa-hlzoom:1",
            "properties": [{
                "iid": 1,
                "type": "urn:miot-spec-v2:property:on:00000006:isa-hlzoom:1",
                "format": "bool",
                "access": ["read", "write"]
            }]
        }]
    })
    .to_string();
    store.cache_spec("isa.camera.hlzoom", &cam_spec).unwrap();
    let engine = Engine::new(store, false);
    // `add` runs miIO.info (authenticated!) then refresh (get_properties silent drop).
    let device = engine
        .add(
            "Camera",
            Ipv4Addr::LOCALHOST,
            Token::parse(TEST_TOKEN).unwrap(),
            port,
        )
        .unwrap();
    let state = engine.state(&device.did).unwrap();
    assert!(
        state.online,
        "silent get_properties drop after miIO.info must stay online during backoff"
    );
    assert!(!engine.is_token_rejected(&device.did));
    let probes = engine.probe_diagnostics();
    let probe = probes.get(&device.did).unwrap();
    assert_eq!(probe.firmware.as_deref(), Some("4.3.2_0100"));
    assert!(probe.lan.as_ref().unwrap().read_backoff_seconds > 0);
    // A second immediate refresh during backoff returns without marking offline.
    let again = engine.refresh(&device.did).unwrap();
    assert!(again.online);
    drop(handle);
}

#[test]
fn all_negative_property_codes_trigger_bounded_backoff() {
    let (port, handle) = spawn_mock_miio(
        |method, _| match method {
            "get_properties" => Some(json!([{"siid": 2, "piid": 1, "code": -4004}])),
            _ => None,
        },
        2,
    );
    let mut client =
        MiioClient::with_port(Ipv4Addr::LOCALHOST, port, Token::parse(TEST_TOKEN).unwrap());
    client.set_timeout(Duration::from_millis(500));
    let items = client.get_properties("77", &[(2, 1)]).unwrap();
    assert_eq!(items.len(), 1);
    assert!(client.is_backing_off_property_reads());
    assert!(matches!(
        client.get_properties("77", &[(2, 1)]),
        Err(Error::PropertyReadBackoff)
    ));
    drop(handle);
}
