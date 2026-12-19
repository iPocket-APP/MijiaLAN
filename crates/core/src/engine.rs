use crate::{
    Device, Error, MiioClient, Property, Result, Specification, Store, Token,
    client::ClientDiagnostics,
    legacy::Profile,
    spec::{self, ValidationFailureReason},
    store::{Config, DeviceMeta},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    net::Ipv4Addr,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant, SystemTime},
};

#[derive(Debug, Clone, Serialize)]
pub struct DeviceState {
    pub device: Device,
    pub spec: Specification,
    pub values: BTreeMap<String, Value>,
    pub errors: BTreeMap<String, String>,
    pub online: bool,
    pub error: Option<String>,
    pub revision: u64,
}

/// Ephemeral health metadata for support reports; no address or credential is stored here.
#[derive(Clone, Debug, Default)]
pub struct ProbeDiagnostics {
    pub last_seen: Option<SystemTime>,
    pub last_read: Option<SystemTime>,
    pub retry_failures: u32,
    pub next_retry_at: Option<SystemTime>,
    pub active_probes: usize,
    pub lan: Option<ClientDiagnostics>,
    pub firmware: Option<String>,
    pub read_method: Option<&'static str>,
    pub probe_failure: Option<&'static str>,
    pub token_rejected: bool,
    pub reading_codes: BTreeMap<String, i64>,
    pub validation_failures: BTreeMap<String, ValidationFailureReason>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalIpv4Interface {
    pub name: String,
    pub address: u32,
    pub netmask: u32,
    pub is_tunnel: bool,
    pub is_virtual: bool,
}

pub(crate) fn is_routable_local_ipv4(address: u32) -> bool {
    if address == 0 {
        return false;
    }
    if (address & 0xFF00_0000) == 0x7F00_0000 {
        return false;
    }
    if (address & 0xFFFF_0000) == 0xA9FE_0000 {
        return false;
    }
    true
}

pub fn is_tunnel_interface_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let prefixes = ["utun", "ppp", "ipsec", "tun", "tap", "wg", "tailscale"];
    let needles = [
        "wintun",
        "clash",
        "mihomo",
        "flclash",
        "sing-box",
        "singbox",
        "wireguard",
        "openvpn",
        "zerotier",
        "nekobox",
        "nekoray",
        "v2ray",
    ];
    prefixes.iter().any(|p| lower.starts_with(p))
        || needles.iter().any(|n| lower.contains(n))
        || lower == "meta"
        || lower.starts_with("meta ")
        || lower.starts_with("meta-")
        || lower.starts_with("meta_")
}

pub fn is_virtual_interface_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let needles = [
        "vethernet",
        "wsl",
        "vmware",
        "vmnet",
        "virtualbox",
        "vboxnet",
        "hyper-v",
        "docker",
    ];
    needles.iter().any(|n| lower.contains(n))
        || lower.starts_with("br-")
        || lower.starts_with("virbr")
}

/// Reads active local IPv4 interfaces in memory to compute zero-privacy subnet relationships.
/// Raw IP addresses and interface names are never serialized into uploaded diagnostic payloads.
pub fn active_ipv4_interfaces() -> Vec<LocalIpv4Interface> {
    let Ok(addrs) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for iface in addrs {
        if iface.is_loopback() || iface.oper_status != if_addrs::IfOperStatus::Up {
            continue;
        }
        let if_addrs::IfAddr::V4(v4) = iface.addr else {
            continue;
        };
        let ip = u32::from(v4.ip);
        if !is_routable_local_ipv4(ip) {
            continue;
        }
        let raw_mask = u32::from(v4.netmask);
        let netmask = if raw_mask == 0 { 0xFFFF_FF00 } else { raw_mask };
        let is_tunnel = is_tunnel_interface_name(&iface.name);
        let is_virtual = !is_tunnel && is_virtual_interface_name(&iface.name);
        result.push(LocalIpv4Interface {
            name: iface.name,
            address: ip,
            netmask,
            is_tunnel,
            is_virtual,
        });
    }
    result
}

#[derive(Clone, Debug, Default)]
pub struct DiscoveryDiagnostics {
    pub outcome: &'static str,
    pub responding_count: Option<usize>,
    pub matched_dids: Option<BTreeSet<String>>,
    pub changed_dids: BTreeSet<String>,
    pub failure_kind: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct OfflineProbe {
    pub hello: bool,
    pub authenticated_reply: bool,
    pub error: Option<String>,
    pub failure_kind: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct CommandRecord {
    pub at: SystemTime,
    pub method: &'static str,
    pub source: &'static str,
    pub address: String,
    pub outcome: &'static str,
    pub error: Option<String>,
}

pub struct Engine {
    pub store: Arc<Store>,
    clients: Mutex<HashMap<String, Arc<Mutex<MiioClient>>>>,
    states: RwLock<BTreeMap<String, DeviceState>>,
    probe_requests: Mutex<BTreeSet<String>>,
    probes: Mutex<BTreeMap<String, ProbeDiagnostics>>,
    commands: Mutex<BTreeMap<String, VecDeque<CommandRecord>>>,
    rediscovery: Mutex<Option<DiscoveryDiagnostics>>,
    demo: bool,
}

impl Engine {
    pub fn open() -> Result<Self> {
        Ok(Self::new(Arc::new(Store::open()?), false))
    }
    pub fn new(store: Arc<Store>, demo: bool) -> Self {
        crate::localization::configure(&store.config().language);
        let states = store
            .config()
            .devices
            .into_iter()
            .map(|device| {
                let text = Specification::bundled(&device.model)
                    .map(str::to_owned)
                    .or_else(|| store.cached_spec(&device.model));
                let spec = text
                    .as_deref()
                    .and_then(|text| Specification::for_model(&device.model, text).ok())
                    .unwrap_or_default();
                (
                    device.did.clone(),
                    DeviceState {
                        device,
                        spec,
                        values: BTreeMap::new(),
                        errors: BTreeMap::new(),
                        online: false,
                        error: None,
                        revision: 0,
                    },
                )
            })
            .collect();
        Self {
            store,
            clients: Mutex::new(HashMap::new()),
            states: RwLock::new(states),
            probe_requests: Mutex::new(BTreeSet::new()),
            probes: Mutex::new(BTreeMap::new()),
            commands: Mutex::new(BTreeMap::new()),
            rediscovery: Mutex::new(None),
            demo,
        }
    }
    pub fn demo() -> Self {
        let store = Arc::new(Store::memory());
        for (index, name, model, room) in [
            (1, "书桌台灯", "yeelink.light.lamp4", "书房"),
            (2, "循环风扇", "dmaker.fan.p28", "客厅"),
            (3, "空气净化器", "zhimi.airpurifier.rma1", "卧室"),
            (4, "智能插座", "chuangmi.plug.m3", "客厅"),
        ] {
            store
                .put(
                    Device {
                        did: index.to_string(),
                        name: name.into(),
                        model: model.into(),
                        host: Ipv4Addr::new(192, 168, 31, 20 + index),
                        room: room.into(),
                        port: crate::packet::PORT,
                        bridged: true,
                    },
                    &Token::parse("00112233445566778899aabbccddeeff").unwrap(),
                )
                .unwrap();
        }
        let engine = Self::new(store, true);
        for state in engine.states.write().unwrap().values_mut() {
            state.online = true;
            for property in &state.spec.properties {
                let value = if property.format == "bool" {
                    json!(property.name == "on")
                } else if let Some(choice) = property.choices.first() {
                    choice.value.clone()
                } else if let Some([min, max, step]) = property.range {
                    numeric(
                        min + (((max - min) * 0.45) / step).round() * step,
                        &property.format,
                    )
                } else {
                    json!(0)
                };
                state.values.insert(property.key(), value);
            }
        }
        engine
    }
    pub fn is_demo(&self) -> bool {
        self.demo
    }
    /// A credential-free control-center fixture, isolated from the real device store.
    pub fn demo_control_center() -> Self {
        let store = Arc::new(Store::memory());
        for (index, name, model, room) in [
            (1, "插座", "chuangmi.plug.m3", "卧室"),
            (2, "台灯", "yeelink.light.lamp4", "卧室"),
            (
                3,
                "米家智能空气净化器 4 Lite",
                "zhimi.airpurifier.rma1",
                "卧室",
            ),
            (4, "米家智能破壁料理机", "chunmi.juicer.a1", "厨房"),
            (5, "米家智能多功能养生壶", "chunmi.health_pot.a1", "客厅"),
            (6, "空调插座", "lumi.acpartner.mcn02", "卧室"),
            (
                7,
                "米家智能空气炸锅 5.5L 可视版",
                "careli.fryer.maf07c",
                "厨房",
            ),
            (
                8,
                "米家智能微压 IH 电饭煲 3L",
                "chunmi.cooker.cmwy3",
                "厨房",
            ),
            (9, "米家智能直流变频循环扇 落地式", "dmaker.fan.p28", "卧室"),
            (10, "客厅-米家智能插座 3", "cuco.plug.v3", "客厅"),
            (11, "卧室-米家智能插座 3", "cuco.plug.v3", "卧室"),
        ] {
            store
                .put(
                    Device {
                        did: format!("{index:02}"),
                        name: name.into(),
                        model: model.into(),
                        host: Ipv4Addr::new(192, 0, 2, 20 + index),
                        room: room.into(),
                        port: crate::packet::PORT,
                        bridged: true,
                    },
                    &Token::parse("00112233445566778899aabbccddeeff").unwrap(),
                )
                .unwrap();
        }
        let engine = Self::new(store, true);
        for state in engine.states.write().unwrap().values_mut() {
            if state.device.did != "02" && state.device.did != "03" && state.device.did != "06" {
                state.error = Some(Error::Timeout.to_string());
                continue;
            }
            state.online = true;
            if state.device.did == "03" {
                state.values.extend([
                    ("2.1".into(), json!(false)),
                    ("2.2".into(), json!(0)),
                    ("2.4".into(), json!(1)),
                    ("3.1".into(), json!(52)),
                    ("3.4".into(), json!(8)),
                    ("3.7".into(), json!(23.4)),
                    ("4.1".into(), json!(76)),
                    ("4.3".into(), json!(44)),
                    ("4.4".into(), json!(137)),
                    ("6.1".into(), json!(true)),
                    ("8.1".into(), json!(false)),
                    ("9.1".into(), json!(0)),
                    ("9.2".into(), json!(14)),
                    ("13.2".into(), json!(1)),
                ]);
                continue;
            }
            for property in &state.spec.properties {
                let value = if property.format == "bool" {
                    json!(property.name == "on")
                } else if property.name == "brightness" {
                    json!(71)
                } else if property.name == "color-temperature" {
                    json!(3500)
                } else if property.name == "target-temperature" {
                    json!(29)
                } else if let Some(choice) = property.choices.first() {
                    choice.value.clone()
                } else if let Some([min, _, _]) = property.range {
                    numeric(min, &property.format)
                } else {
                    json!(0)
                };
                state.values.insert(property.key(), value);
            }
        }
        engine
    }
    pub fn set_bridged(&self, did: &str, bridged: bool) -> Result<()> {
        self.update_bridge_selection(|config| {
            if let Some(device) = config.devices.iter_mut().find(|d| d.did == did) {
                device.bridged = bridged;
            }
        })
    }
    /// Persist device and service choices together, then update the device snapshots.
    pub fn update_bridge_selection(&self, change: impl FnOnce(&mut Config)) -> Result<()> {
        self.store.update(change)?;
        let mut states = self.states.write().unwrap();
        for device in self.store.config().devices {
            if let Some(state) = states.get_mut(&device.did) {
                state.device.bridged = device.bridged;
            }
        }
        Ok(())
    }
    pub fn states(&self) -> Vec<DeviceState> {
        self.states.read().unwrap().values().cloned().collect()
    }
    pub fn state(&self, did: &str) -> Option<DeviceState> {
        self.states.read().unwrap().get(did).cloned()
    }
    pub fn is_online(&self, did: &str) -> bool {
        self.states
            .read()
            .unwrap()
            .get(did)
            .is_some_and(|state| state.online)
    }
    pub fn state_revisions(&self) -> BTreeMap<String, u64> {
        self.states
            .read()
            .unwrap()
            .iter()
            .map(|(did, state)| (did.clone(), state.revision))
            .collect()
    }
    fn device(&self, did: &str) -> Result<Device> {
        self.store
            .config()
            .devices
            .into_iter()
            .find(|d| d.did == did)
            .ok_or_else(|| Error::Validation("设备不存在".into()))
    }
    fn client(&self, device: &Device) -> Result<Arc<Mutex<MiioClient>>> {
        let mut clients = self.clients.lock().unwrap();
        if let Some(client) = clients.get(&device.did) {
            return Ok(client.clone());
        }
        let client = Arc::new(Mutex::new(MiioClient::with_port(
            device.host,
            device.port,
            self.store.token(&device.did)?,
        )));
        clients.insert(device.did.clone(), client.clone());
        Ok(client)
    }
    pub fn add(&self, name: &str, host: Ipv4Addr, token: Token, port: u16) -> Result<Device> {
        if self.demo {
            return Err(Error::Validation("演示模式不添加真实设备".into()));
        }
        let mut client = MiioClient::with_port(host, port, token.clone());
        let hello = client.handshake()?;
        let info = client.info()?;
        let model = info["model"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::Response("设备信息缺少型号".into()))?;
        let device = Device {
            did: hello.device_id.to_string(),
            name: if name.trim().is_empty() {
                model.into()
            } else {
                name.trim().into()
            },
            model: model.into(),
            host,
            room: String::new(),
            port,
            bridged: true,
        };
        self.import(device.clone(), &token)?;
        let _ = self.store.set_device_meta(
            &device.did,
            DeviceMeta {
                cloud_pid: None,
                added_via: Some("manual".into()),
                spec_type: self
                    .state(&device.did)
                    .map(|s| s.spec.spec_type)
                    .filter(|s| !s.is_empty()),
                cloud_online: None,
            },
        );
        if let Some(fw) = client.diagnostics().firmware {
            self.probes
                .lock()
                .unwrap()
                .entry(device.did.clone())
                .or_default()
                .firmware = Some(fw);
        }
        self.clients
            .lock()
            .unwrap()
            .insert(device.did.clone(), Arc::new(Mutex::new(client)));
        let _ = self.refresh(&device.did);
        Ok(device)
    }
    pub fn import(&self, mut device: Device, token: &Token) -> Result<()> {
        if let Some(old) = self
            .store
            .config()
            .devices
            .iter()
            .find(|d| d.did == device.did)
        {
            if device.name.is_empty() {
                device.name = old.name.clone();
            }
            if device.room.is_empty() {
                device.room = old.room.clone();
            }
            device.bridged = old.bridged;
        }
        self.store.put(device.clone(), token)?;
        self.clients.lock().unwrap().remove(&device.did);
        let spec = self.load_spec(&device.model, false).unwrap_or_default();
        let did = device.did.clone();
        self.states.write().unwrap().insert(
            did.clone(),
            DeviceState {
                device,
                spec,
                values: BTreeMap::new(),
                errors: BTreeMap::new(),
                online: false,
                error: None,
                revision: 0,
            },
        );
        self.probe_requests.lock().unwrap().insert(did);
        Ok(())
    }
    fn load_spec(&self, model: &str, network: bool) -> Result<Specification> {
        if let Some(text) = Specification::bundled(model) {
            return Specification::for_model(model, text);
        }
        if let Some(text) = self.store.cached_spec(model) {
            return Specification::for_model(model, &text);
        }
        if !network {
            return Err(Error::Spec("规格尚未缓存".into()));
        }
        let text = spec::fetch(model)?;
        self.store.cache_spec(model, &text)?;
        Specification::for_model(model, &text)
    }
    pub fn refresh(&self, did: &str) -> Result<DeviceState> {
        {
            let mut probes = self.probes.lock().unwrap();
            probes.entry(did.into()).or_default().active_probes += 1;
        }
        let result = self.refresh_device(did);
        let states = self.states.read().unwrap();
        let mut probes = self.probes.lock().unwrap();
        if !states.contains_key(did) {
            probes.remove(did);
        } else {
            let probe = probes.entry(did.into()).or_default();
            probe.active_probes = probe.active_probes.saturating_sub(1);
            if result.is_ok() {
                let now = SystemTime::now();
                probe.last_read = Some(now);
                probe.last_seen = Some(now);
                probe.token_rejected = false;
                probe.probe_failure = None;
            }
        }
        result
    }
    pub fn probe_diagnostics(&self) -> BTreeMap<String, ProbeDiagnostics> {
        self.probes.lock().unwrap().clone()
    }

    pub fn discovery_diagnostics(&self) -> Option<DiscoveryDiagnostics> {
        if self.demo {
            return Some(DiscoveryDiagnostics {
                outcome: "preview",
                ..Default::default()
            });
        }
        self.rediscovery.lock().unwrap().clone()
    }

    pub fn record_discovery_failure(&self, failure_kind: &'static str) {
        *self.rediscovery.lock().unwrap() = Some(DiscoveryDiagnostics {
            outcome: "failed",
            failure_kind: Some(failure_kind),
            ..Default::default()
        });
    }

    /// True when a previously imported device has finished probing as unreachable, has never answered
    /// over LAN miIO, was not verified via manual LAN handshake or explicit Wi-Fi `pid`, and has a purely GATT-backed spec.
    pub fn is_unsupported_bluetooth_mesh(&self, did: &str) -> bool {
        let Some(state) = self.state(did) else {
            return false;
        };
        if state.online || state.error.is_none() || !state.spec.is_bluetooth_gatt_only {
            return false;
        }
        let probes = self.probes.lock().unwrap();
        if probes.get(did).and_then(|p| p.last_seen).is_some() {
            return false;
        }
        if let Some(meta) = self.store.device_meta(did) {
            if meta.added_via.as_deref() == Some("manual") {
                return false;
            }
            if matches!(meta.cloud_pid, Some(0 | 8)) {
                return false;
            }
        }
        true
    }

    pub fn is_token_rejected(&self, did: &str) -> bool {
        let Some(state) = self.state(did) else {
            return false;
        };
        if state.online {
            return false;
        }
        if self
            .probes
            .lock()
            .unwrap()
            .get(did)
            .is_some_and(|p| p.token_rejected)
        {
            return true;
        }
        let raw = state.error.as_deref().unwrap_or_default();
        raw.contains("Token") || raw.contains("凭据") || raw.contains("校验")
    }

    pub fn command_diagnostics(&self) -> BTreeMap<String, VecDeque<CommandRecord>> {
        self.commands.lock().unwrap().clone()
    }

    fn record_command(
        &self,
        did: &str,
        method: &'static str,
        source: &'static str,
        address: String,
        result: &Result<()>,
        success: &'static str,
    ) {
        if !self.states.read().unwrap().contains_key(did) {
            return;
        }
        let mut commands = self.commands.lock().unwrap();
        let records = commands.entry(did.into()).or_default();
        if records.len() == 20 {
            records.pop_front();
        }
        records.push_back(CommandRecord {
            at: SystemTime::now(),
            method,
            source,
            address,
            outcome: if result.is_ok() { success } else { "failed" },
            error: result.as_ref().err().map(ToString::to_string),
        });
    }

    /// A short independent probe does not alter the polling schedule or cached readings.
    pub fn probe_offline(&self) -> BTreeMap<String, OfflineProbe> {
        if self.demo {
            return BTreeMap::new();
        }
        let devices: Vec<_> = self
            .states()
            .into_iter()
            .filter(|state| !state.online)
            .map(|state| state.device)
            .collect();
        let mut results = BTreeMap::new();
        for devices in devices.chunks(8) {
            std::thread::scope(|scope| {
                let workers: Vec<_> = devices
                    .iter()
                    .map(|device| scope.spawn(|| (device.did.clone(), self.probe_device(device))))
                    .collect();
                results.extend(workers.into_iter().filter_map(|worker| worker.join().ok()));
            });
        }
        results
    }

    fn probe_device(&self, device: &Device) -> OfflineProbe {
        let mut probe = OfflineProbe {
            hello: false,
            authenticated_reply: false,
            error: None,
            failure_kind: None,
        };
        let result = (|| {
            let token = self.store.token(&device.did)?;
            let mut client = MiioClient::with_port(device.host, device.port, token);
            client.set_timeout(Duration::from_millis(750));
            client.handshake()?;
            probe.hello = true;
            let result = client.call_with_attempts("miIO.info", json!([]), 1);
            probe.authenticated_reply = client.diagnostics().last_authenticated_reply.is_some();
            if let Ok(ref info) = result
                && let Some(fw) = info["fw_ver"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                self.probes
                    .lock()
                    .unwrap()
                    .entry(device.did.clone())
                    .or_default()
                    .firmware = Some(fw.to_owned());
            }
            result.map(|_| ())
        })();
        if let Err(ref error) = result {
            probe.failure_kind = probe_failure_kind(error);
            probe.error = Some(error.to_string());
        }
        probe
    }

    pub fn retry(&self, did: &str) -> Result<DeviceState> {
        let client = self.clients.lock().unwrap().get(did).cloned();
        if let Some(client) = client {
            client.lock().unwrap().reset_read_backoff();
        }
        self.refresh(did)
    }
    fn record_retry_schedule(&self, did: &str, failures: u32, delay: Duration) {
        let mut probes = self.probes.lock().unwrap();
        // A removed device may still have a completed worker waiting for the poller.
        if let Some(probe) = probes.get_mut(did) {
            probe.retry_failures = failures;
            probe.next_retry_at = SystemTime::now().checked_add(delay);
        }
    }
    fn refresh_device(&self, did: &str) -> Result<DeviceState> {
        if self.demo {
            return self
                .state(did)
                .ok_or_else(|| Error::Validation("设备不存在".into()));
        }
        let device = self.device(did)?;
        let client = self
            .client(&device)
            .inspect_err(|error| self.mark_unavailable(did, error))?;
        // Keep I/O and its publication in the same per-device order. Otherwise
        // an old failed read can publish after a successful command/recovery.
        let mut client = client.lock().unwrap();
        let result = (|| {
            let spec = match self
                .state(did)
                .map(|s| s.spec)
                .filter(|s| !s.properties.is_empty())
            {
                Some(existing) => existing,
                None => {
                    let loaded = self.load_spec(&device.model, true)?;
                    if let Some(current) = self.states.write().unwrap().get_mut(did)
                        && current.device.model == device.model
                        && current.spec.properties.is_empty()
                    {
                        current.spec = loaded.clone();
                        current.revision += 1;
                    }
                    loaded
                }
            };
            let profile = Profile::for_model(&device.model);
            let read_method: &'static str = if profile.is_some() {
                "legacyMiio"
            } else {
                "get_properties"
            };
            let mut errors = BTreeMap::new();
            let mut reading_codes = BTreeMap::new();
            let mut validation_failures = BTreeMap::new();
            let values = if let Some(profile) = profile {
                let raw_values = profile.read(&mut client, &spec)?;
                let mut validated = BTreeMap::new();
                for (key, value) in raw_values {
                    if let Some(prop) = spec.properties.iter().find(|p| p.key() == key)
                        && let Err(reason) = prop.validate_reading(&value)
                    {
                        validation_failures.insert(key.clone(), reason);
                        errors.insert(
                            key.clone(),
                            reason.message(&prop.format, json_value_type(&value)),
                        );
                    }
                    validated.insert(key, value);
                }
                validated
            } else {
                let props: Vec<_> = spec
                    .properties
                    .iter()
                    .filter(|p| p.readable)
                    .map(|p| (p.siid, p.piid))
                    .collect();
                let response = client.read_properties(did, &props)?;
                let mut values = BTreeMap::new();
                for p in &spec.properties {
                    if p.readable {
                        let reason = response
                            .failures
                            .get(&(p.siid, p.piid))
                            .cloned()
                            .unwrap_or_else(|| "设备未返回此属性".into());
                        errors.insert(p.key(), reason);
                    }
                }
                for item in response.items {
                    let key = format!("{}.{}", item["siid"], item["piid"]);
                    if let Some(code) = item["code"].as_i64() {
                        reading_codes.insert(key.clone(), code);
                    }
                    if item["code"].as_i64() == Some(0) && item.get("value").is_some() {
                        let val = item["value"].clone();
                        let mut valid = true;
                        if let Some(prop) = spec.properties.iter().find(|p| p.key() == key)
                            && let Err(reason) = prop.validate_reading(&val)
                        {
                            validation_failures.insert(key.clone(), reason);
                            errors.insert(
                                key.clone(),
                                reason.message(&prop.format, json_value_type(&val)),
                            );
                            valid = false;
                        }
                        values.insert(key.clone(), val);
                        if valid {
                            errors.remove(&key);
                        }
                    } else if !values.contains_key(&key) {
                        errors.insert(key, format!("设备返回 {}", item["code"]));
                    }
                }
                values
            };
            {
                let mut probes = self.probes.lock().unwrap();
                let entry = probes.entry(did.into()).or_default();
                entry.read_method = Some(read_method);
                entry.reading_codes = reading_codes.clone();
                entry.validation_failures = validation_failures.clone();
            }
            if values.is_empty() {
                if let Some(current) = self.states.write().unwrap().get_mut(did) {
                    current.errors = errors;
                }
                return Err(Error::Response("设备没有返回可用属性".into()));
            }
            let revision = self.state(did).map_or(1, |s| s.revision + 1);
            Ok((
                DeviceState {
                    device,
                    spec,
                    values,
                    errors,
                    online: true,
                    error: None,
                    revision,
                },
                read_method,
                reading_codes,
                validation_failures,
            ))
        })();
        match &result {
            Ok(_) => client.note_read_outcome(None),
            Err(Error::PropertyReadBackoff) => {}
            Err(error) => client.note_read_outcome(Some(error)),
        }
        let client_diag = client.diagnostics();
        let backing_off_reads = client.is_backing_off_property_reads();
        {
            let mut probes = self.probes.lock().unwrap();
            let entry = probes.entry(did.into()).or_default();
            if let Some(fw) = client_diag.firmware.clone() {
                entry.firmware = Some(fw);
            }
            entry.lan = Some(client_diag);
            match &result {
                Ok((_, read_method, codes, validations)) => {
                    entry.read_method = Some(*read_method);
                    entry.reading_codes = codes.clone();
                    entry.validation_failures = validations.clone();
                    entry.probe_failure = None;
                    entry.token_rejected = false;
                }
                Err(Error::PropertyReadBackoff) => {}
                Err(Error::NoEncryptedReply) if backing_off_reads => {
                    entry.probe_failure = None;
                    entry.token_rejected = false;
                }
                Err(error) => {
                    entry.probe_failure = probe_failure_kind(error);
                    if matches!(
                        error,
                        Error::Checksum | Error::NoEncryptedReply | Error::InvalidToken
                    ) {
                        entry.token_rejected = true;
                    }
                }
            }
        }
        match result {
            Ok((mut state, _, _, _)) => {
                let mut states = self.states.write().unwrap();
                let current = states
                    .get_mut(did)
                    .ok_or_else(|| Error::Validation("设备已移除".into()))?;
                if current.device.model != state.device.model {
                    return Err(Error::Validation("设备配置已变更".into()));
                }
                state.device = current.device.clone();
                state.revision = current.revision + 1;
                *current = state.clone();
                Ok(state)
            }
            Err(Error::PropertyReadBackoff) => self.state(did).ok_or(Error::PropertyReadBackoff),
            Err(error @ Error::NoEncryptedReply) if backing_off_reads => {
                // Device answered hello and recently authenticated miIO.info, then silently dropped get_properties
                // (e.g. isa.camera.hlzoom). Keep it reachable while backing off property reads so polling does not loop.
                if let Some(current) = self.states.write().unwrap().get_mut(did) {
                    current.online = true;
                    current.error = Some(error.to_string());
                    current.revision += 1;
                    return Ok(current.clone());
                }
                Err(error)
            }
            Err(error) => {
                self.mark_unavailable(did, &error);
                Err(error)
            }
        }
    }
    fn mark_unavailable(&self, did: &str, error: &Error) {
        if let Some(state) = self.states.write().unwrap().get_mut(did) {
            state.online = false;
            state.error = Some(error.to_string());
            state.revision += 1;
        }
    }
    pub fn write(&self, did: &str, key: &str, value: Value) -> Result<()> {
        let state = self
            .state(did)
            .ok_or_else(|| Error::Validation("设备不存在".into()))?;
        let property = state
            .spec
            .properties
            .iter()
            .find(|p| p.key() == key)
            .ok_or_else(|| Error::Validation("属性不存在".into()))?;
        property.validate(&value)?;
        let client = if self.demo {
            None
        } else {
            Some(self.client(&state.device)?)
        };
        let mut client = client.as_ref().map(|c| c.lock().unwrap());
        if let Some(client) = client.as_mut() {
            let result = send_property(client, &state.device, property, &value);
            self.record_command(did, "property", "mac", key.into(), &result, "accepted");
            result?;
        }
        if let Some(state) = self.states.write().unwrap().get_mut(did) {
            state.values.insert(key.into(), value);
            state.errors.remove(key);
            state.revision += 1;
        }
        Ok(())
    }
    /// Apply a HomeKit write and publish the settled values together. Power is
    /// evaluated inside the same device queue as the brightness write.
    pub fn write_confirmed(
        &self,
        did: &str,
        writes: &[(String, Value)],
        power: Option<&str>,
    ) -> Result<()> {
        let device = self.device(did)?;
        let client = if self.demo {
            None
        } else {
            Some(self.client(&device)?)
        };
        let mut client = client.as_ref().map(|client| client.lock().unwrap());
        let matches_device = |state: &DeviceState| {
            state.device.host == device.host
                && state.device.port == device.port
                && state.device.model == device.model
        };
        let state = self
            .state(did)
            .filter(|state| state.online && matches_device(state))
            .ok_or_else(|| Error::Validation("设备离线或配置已变更".into()))?;
        let power = power
            .filter(|key| {
                state.values.get(*key).and_then(Value::as_bool) != Some(true)
                    || state.errors.contains_key(*key)
            })
            .map(|key| (key.to_owned(), json!(true)));
        let plan = power
            .iter()
            .chain(writes)
            .map(|(key, value)| {
                let property = state
                    .spec
                    .properties
                    .iter()
                    .find(|p| p.key() == *key)
                    .ok_or_else(|| Error::Validation("属性不存在".into()))?;
                property.validate(value)?;
                Ok((property, value))
            })
            .collect::<Result<Vec<_>>>()?;

        let mut readings = BTreeMap::new();
        let result = plan.into_iter().try_for_each(|(property, value)| {
            let key = property.key();
            let Some(client) = client.as_deref_mut() else {
                readings.insert(key, value.clone());
                return Ok(());
            };
            let result = (|| {
                send_property(client, &device, property, value)?;
                if !property.readable {
                    return Ok(());
                }
                let mut confirmed = false;
                for attempt in 0..3 {
                    if attempt != 0 {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    if let Some(actual) = read_property(client, &device, property)? {
                        confirmed = &actual == value
                            || actual
                                .as_f64()
                                .zip(value.as_f64())
                                .is_some_and(|(a, b)| (a - b).abs() < 0.000001);
                        readings.insert(key.clone(), actual);
                        if confirmed {
                            break;
                        }
                    }
                }
                if !confirmed {
                    return Err(Error::Response("设备已接受指令，但尚未确认状态变化".into()));
                }
                Ok(())
            })();
            let success = if property.readable {
                "confirmed"
            } else {
                "accepted"
            };
            self.record_command(did, "property", "appleHome", key, &result, success);
            result
        });
        if !readings.is_empty() {
            let mut states = self.states.write().unwrap();
            let current = states
                .get_mut(did)
                .filter(|state| matches_device(state))
                .ok_or_else(|| Error::Validation("设备配置已变更".into()))?;
            for (key, value) in readings {
                current.errors.remove(&key);
                current.values.insert(key, value);
            }
            current.revision += 1;
        }
        result
    }
    pub fn remove(&self, did: &str) -> Result<()> {
        self.store.remove(did)?;
        self.clients.lock().unwrap().remove(did);
        self.states.write().unwrap().remove(did);
        self.probes.lock().unwrap().remove(did);
        self.commands.lock().unwrap().remove(did);
        Ok(())
    }
    pub fn action(&self, did: &str, siid: u32, aiid: u32, inputs: Vec<Value>) -> Result<()> {
        let state = self
            .state(did)
            .ok_or_else(|| Error::Validation("设备不存在".into()))?;
        let action = state
            .spec
            .actions
            .iter()
            .find(|a| a.siid == siid && a.aiid == aiid)
            .ok_or_else(|| Error::Validation("动作不存在".into()))?;
        if inputs.len() != action.inputs.len() {
            return Err(Error::Validation("请先设置动作所需参数".into()));
        }
        for (property, value) in action.inputs.iter().zip(&inputs) {
            property.validate(value)?;
        }
        if state.device.model == crate::kettle::MODEL && siid == 2 {
            match (aiid, inputs.as_slice()) {
                (1, [menu]) => {
                    let menu = menu
                        .as_u64()
                        .filter(|menu| *menu < 6)
                        .ok_or_else(|| Error::Validation("养生壶菜单无效".into()))?;
                    return self.run_kettle(&state, crate::kettle::Command::Start(menu as u8));
                }
                (2, []) => return self.run_kettle(&state, crate::kettle::Command::Stop(None)),
                _ => {}
            }
        }
        if self.demo {
            return Ok(());
        }
        let client = self.client(&state.device)?;
        let params: Vec<_> = action
            .inputs
            .iter()
            .zip(inputs)
            .map(|(property, value)| (property.piid, value))
            .collect();
        let result = {
            let mut client = client.lock().unwrap();
            if let Some(profile) = Profile::for_model(&state.device.model) {
                profile.invoke(&mut client, siid, aiid)
            } else {
                client.action(did, siid, aiid, &params)
            }
        };
        if state.spec.kind != "vacuum" {
            self.record_command(
                did,
                "action",
                "mac",
                format!("{siid}.{aiid}"),
                &result,
                "accepted",
            );
            return result;
        }
        if let Err(error) = result {
            // An action with an ambiguous reply is never sent again.
            let _ = self.refresh(did);
            let result = Err(error);
            self.record_command(
                did,
                "action",
                "mac",
                format!("{siid}.{aiid}"),
                &result,
                "accepted",
            );
            return result;
        }
        let status = crate::vacuum::status_property(&state.spec);
        let before = status.and_then(|p| {
            state
                .values
                .get(&p.key())
                .and_then(|v| crate::vacuum::status_description(p, v))
        });
        for attempt in 0..6 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(350));
            }
            let Ok(current) = self.refresh(did) else {
                break;
            };
            let description = crate::vacuum::status_property(&current.spec).and_then(|p| {
                current
                    .values
                    .get(&p.key())
                    .and_then(|v| crate::vacuum::status_description(p, v))
            });
            if crate::vacuum::confirms(&action.name, description, before) {
                self.record_command(
                    did,
                    "action",
                    "mac",
                    format!("{siid}.{aiid}"),
                    &Ok(()),
                    "confirmed",
                );
                return Ok(());
            }
        }
        let result = Err(Error::Response("设备已接受动作，但尚未确认状态变化".into()));
        self.record_command(
            did,
            "action",
            "mac",
            format!("{siid}.{aiid}"),
            &result,
            "accepted",
        );
        result
    }

    pub fn set_kettle_menu(&self, did: &str, menu: u8, on: bool) -> Result<()> {
        let state = self
            .state(did)
            .filter(|state| state.device.model == crate::kettle::MODEL && state.online)
            .ok_or_else(|| Error::Validation("养生壶离线或型号不支持".into()))?;
        if menu >= 6 {
            return Err(Error::Validation("养生壶菜单无效".into()));
        }
        let command = if on {
            crate::kettle::Command::Start(menu)
        } else {
            crate::kettle::Command::Stop(Some(menu))
        };
        self.run_kettle(&state, command)
    }

    fn run_kettle(&self, state: &DeviceState, command: crate::kettle::Command) -> Result<()> {
        use crate::kettle::{Command, Reading};
        let did = &state.device.did;
        let unavailable = || Error::Response("无法读取养生壶状态".into());
        if self.demo {
            let reading = Reading::from_state(state).ok_or_else(unavailable)?;
            if command.needed(reading)?
                && let Some(state) = self.states.write().unwrap().get_mut(did)
            {
                let status = if let Command::Start(menu) = command {
                    state
                        .values
                        .insert(crate::kettle::MENU_ID.into(), json!(menu + 1));
                    state
                        .values
                        .insert(crate::kettle::RECIPE_TYPE.into(), json!(0));
                    2
                } else {
                    1
                };
                state
                    .values
                    .insert(crate::kettle::STATUS.into(), json!(status));
                state.revision += 1;
            }
            return Ok(());
        }
        let client = self.client(&state.device)?;
        let mut client = client.lock().unwrap();
        let (action, inputs) = command.action();
        let result = (|| {
            let reading = self
                .read_kettle(&mut client, &state.device)?
                .ok_or_else(unavailable)?;
            if !command.needed(reading)? {
                return Ok(());
            }
            client.action(did, 2, action, &inputs)?;
            for attempt in 0..3 {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_millis(350));
                }
                if self
                    .read_kettle(&mut client, &state.device)?
                    .is_some_and(|reading| command.confirmed(reading))
                {
                    return Ok(());
                }
            }
            Err(Error::Response(
                "养生壶已接受指令，但尚未确认菜单状态".into(),
            ))
        })();
        self.record_command(
            did,
            "action",
            "appleHome",
            format!("2.{action}"),
            &result,
            "confirmed",
        );
        result
    }

    fn read_kettle(
        &self,
        client: &mut MiioClient,
        device: &Device,
    ) -> Result<Option<crate::kettle::Reading>> {
        use crate::kettle::{READINGS, Reading};
        let batch = client.read_properties(&device.did, &READINGS)?;
        let values: BTreeMap<_, _> = batch
            .items
            .into_iter()
            .filter(|item| item["code"] == 0 && item.get("value").is_some())
            .map(|item| {
                (
                    format!("{}.{}", item["siid"], item["piid"]),
                    item["value"].clone(),
                )
            })
            .collect();
        let reading = Reading::from_values(&values);
        if let Some(state) = self
            .states
            .write()
            .unwrap()
            .get_mut(&device.did)
            .filter(|state| {
                state.device.model == device.model
                    && state.device.host == device.host
                    && state.device.port == device.port
            })
        {
            for (siid, piid) in READINGS {
                let key = format!("{siid}.{piid}");
                if let Some(value) = values.get(&key) {
                    state.errors.remove(&key);
                    state.values.insert(key, value.clone());
                } else {
                    state.errors.insert(key, "设备未返回此属性".into());
                }
            }
            state.revision += 1;
        } else {
            return Err(Error::Validation("设备配置已变更".into()));
        }
        Ok(reading)
    }
    pub fn update_discovered_hosts(
        &self,
        devices: &[crate::discovery::DiscoveredDevice],
    ) -> Result<()> {
        let mut changed = Vec::new();
        let mut seen = BTreeSet::new();
        self.store.update(|config| {
            for device in &mut config.devices {
                if let Some(found) = devices
                    .iter()
                    .find(|d| d.device_id.to_string() == device.did)
                {
                    seen.insert(device.did.clone());
                    if device.host != found.host {
                        device.host = found.host;
                        changed.push(device.clone());
                    }
                }
            }
        })?;
        let changed_ids: BTreeSet<_> = changed.iter().map(|d| d.did.clone()).collect();
        *self.rediscovery.lock().unwrap() = Some(DiscoveryDiagnostics {
            outcome: "completed",
            responding_count: Some(devices.len()),
            matched_dids: Some(seen.clone()),
            changed_dids: changed_ids.clone(),
            failure_kind: None,
        });
        for device in changed {
            self.clients.lock().unwrap().remove(&device.did);
            if let Some(state) = self.states.write().unwrap().get_mut(&device.did) {
                state.device.host = device.host;
            }
        }
        let states = self.states.read().unwrap();
        let retry = seen
            .into_iter()
            .filter(|did| changed_ids.contains(did) || states.get(did).is_some_and(|s| !s.online))
            .collect::<Vec<_>>();
        drop(states);
        for did in &retry {
            if let Some(client) = self.clients.lock().unwrap().get(did).cloned() {
                client.lock().unwrap().reset_read_backoff();
            }
        }
        self.probe_requests.lock().unwrap().extend(retry);
        Ok(())
    }
    pub fn refresh_all(&self) {
        std::thread::scope(|scope| {
            for device in self.store.config().devices {
                scope.spawn(move || {
                    let _ = self.refresh(&device.did);
                });
            }
        });
    }
    /// Queues an immediate poll for every configured device, resetting exponential backoff after wake/network recovery.
    pub fn schedule_immediate_probes(&self) {
        let dids: Vec<_> = self
            .store
            .config()
            .devices
            .into_iter()
            .map(|device| device.did)
            .collect();
        for did in &dids {
            if let Some(client) = self.clients.lock().unwrap().get(did).cloned() {
                client.lock().unwrap().reset_read_backoff();
            }
        }
        self.probe_requests.lock().unwrap().extend(dids);
    }
    pub fn start_polling(self: &Arc<Self>) -> Poller {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        if !self.demo {
            let engine = Arc::downgrade(self);
            let stopped = stop.clone();
            std::thread::spawn(move || {
                let mut schedule: HashMap<String, (Instant, u32)> = HashMap::new();
                let mut active: HashMap<String, std::thread::JoinHandle<bool>> = HashMap::new();
                let mut discovery: Option<std::thread::JoinHandle<()>> = None;
                let mut discovery_due = Instant::now() + Duration::from_secs(30);
                let started_at = Instant::now();
                let mut initial_discovery_triggered = false;
                let mut initial_completed = 0usize;
                let mut initial_failed = 0usize;
                let mut last_wall = SystemTime::now();
                let mut last_tick = Instant::now();
                while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    let Some(engine) = engine.upgrade() else {
                        break;
                    };
                    let now_wall = SystemTime::now();
                    let wall_jump = now_wall.duration_since(last_wall).unwrap_or_default()
                        > Duration::from_secs(15);
                    let tick_jump = last_tick.elapsed() > Duration::from_secs(15);
                    last_wall = now_wall;
                    last_tick = Instant::now();
                    if wall_jump || tick_jump {
                        // System resumed from sleep: reset exponential backoff and trigger LAN rediscovery.
                        engine.schedule_immediate_probes();
                        discovery_due = Instant::now();
                    }
                    let completed: Vec<_> = active
                        .iter()
                        .filter(|(_, task)| task.is_finished())
                        .map(|(did, _)| did.clone())
                        .collect();
                    for did in completed {
                        let success = active.remove(&did).unwrap().join().unwrap_or(false);
                        if !initial_discovery_triggered {
                            initial_completed += 1;
                            if !success {
                                initial_failed += 1;
                            }
                        }
                        let entry = schedule.entry(did.clone()).or_insert((Instant::now(), 0));
                        entry.1 = if success { 0 } else { (entry.1 + 1).min(12) };
                        let delay = Duration::from_secs(if success {
                            15
                        } else {
                            (15u64 << entry.1).min(86400)
                        });
                        entry.0 = Instant::now() + delay;
                        engine.record_retry_schedule(&did, entry.1, delay);
                    }
                    if !initial_discovery_triggered
                        && discovery.is_none()
                        && started_at.elapsed() >= Duration::from_secs(3)
                        && (initial_failed >= 2
                            || (initial_failed >= 1 && initial_failed * 2 >= initial_completed))
                    {
                        discovery_due = Instant::now();
                        initial_discovery_triggered = true;
                    }
                    // Discovery can bring forward an offline probe, including at the same IP.
                    // Leave an in-flight request pending until its result has been consumed.
                    engine.probe_requests.lock().unwrap().retain(|did| {
                        if active.contains_key(did) {
                            true
                        } else {
                            schedule.insert(did.clone(), (Instant::now(), 0));
                            engine.record_retry_schedule(did, 0, Duration::ZERO);
                            false
                        }
                    });
                    if discovery.as_ref().is_some_and(|task| task.is_finished()) {
                        let _ = discovery.take().unwrap().join();
                    }
                    if discovery.is_none()
                        && discovery_due <= Instant::now()
                        && !engine.store.config().devices.is_empty()
                    {
                        let engine = engine.clone();
                        discovery = Some(std::thread::spawn(
                            move || match crate::discovery::discover(Duration::from_secs(2)) {
                                Ok(found) => {
                                    let _ = engine.update_discovered_hosts(&found);
                                }
                                Err(error) => {
                                    engine.record_discovery_failure(
                                        probe_failure_kind(&error).unwrap_or("ioError"),
                                    );
                                }
                            },
                        ));
                        discovery_due = Instant::now() + Duration::from_secs(300);
                        initial_discovery_triggered = true;
                    }
                    let devices = engine.store.config().devices;
                    let included: std::collections::BTreeSet<_> =
                        devices.iter().map(|d| d.did.clone()).collect();
                    schedule.retain(|did, _| included.contains(did));
                    let mut due = Vec::new();
                    for device in devices {
                        if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                        let entry = schedule
                            .entry(device.did.clone())
                            .or_insert((Instant::now(), 0));
                        if entry.0 <= Instant::now() && !active.contains_key(&device.did) {
                            due.push((
                                !engine
                                    .states
                                    .read()
                                    .unwrap()
                                    .get(&device.did)
                                    .is_some_and(|s| s.online),
                                entry.1,
                                entry.0,
                                device.did,
                            ));
                        }
                    }
                    due.sort();
                    // Each device publishes inside refresh, without waiting for other reads.
                    // Bound simultaneous LAN probes and never queue a second poll for one device.
                    for (_, _, _, did) in due.into_iter().take(8_usize.saturating_sub(active.len()))
                    {
                        let worker = engine.clone();
                        let key = did.clone();
                        active.insert(
                            did,
                            std::thread::spawn(move || worker.refresh(&key).is_ok()),
                        );
                    }
                    drop(engine);
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
        }
        Poller(stop)
    }
}

pub struct Poller(Arc<std::sync::atomic::AtomicBool>);
impl Drop for Poller {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
fn send_property(
    client: &mut MiioClient,
    device: &Device,
    property: &Property,
    value: &Value,
) -> Result<()> {
    if let Some(profile) = Profile::for_model(&device.model) {
        profile.write(client, property, value)
    } else {
        client.set_property(&device.did, property.siid, property.piid, value.clone())
    }
}

fn read_property(
    client: &mut MiioClient,
    device: &Device,
    property: &Property,
) -> Result<Option<Value>> {
    if let Some(profile) = Profile::for_model(&device.model) {
        let spec = Specification {
            kind: String::new(),
            properties: vec![property.clone()],
            actions: Vec::new(),
            compatibility: Vec::new(),
            ..Default::default()
        };
        return Ok(profile.read(client, &spec)?.remove(&property.key()));
    }
    let values = client.get_properties(&device.did, &[(property.siid, property.piid)])?;
    Ok(values.into_iter().find_map(|mut item| {
        (item["siid"].as_u64() == Some(property.siid.into())
            && item["piid"].as_u64() == Some(property.piid.into())
            && item["code"].as_i64() == Some(0))
        .then(|| item.as_object_mut()?.remove("value"))
        .flatten()
    }))
}

pub fn numeric(value: f64, format: &str) -> Value {
    if !value.is_finite() {
        return Value::Null;
    }
    if format == "float" {
        json!(value)
    } else if value.round() >= i64::MIN as f64 && value.round() < 9223372036854775808. {
        json!(value.round() as i64)
    } else {
        Value::Null
    }
}

fn json_value_type(value: &Value) -> &'static str {
    match value {
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        Value::Null => "null",
    }
}

pub(crate) fn probe_failure_kind(error: &Error) -> Option<&'static str> {
    match error {
        Error::Timeout => Some("timeout"),
        Error::NoEncryptedReply => Some("helloWithoutEncryptedReply"),
        Error::Checksum => Some("checksumMismatch"),
        Error::InvalidToken => Some("invalidToken"),
        Error::Io(io) => match io.kind() {
            std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionRefused => {
                Some("portRefused")
            }
            std::io::ErrorKind::PermissionDenied => Some("permissionDenied"),
            _ => {
                let msg = io.to_string().to_ascii_lowercase();
                if msg.contains("unreachable")
                    || msg.contains("no route")
                    || msg.contains("host is down")
                {
                    Some("hostUnreachable")
                } else if msg.contains("permission") || msg.contains("denied") {
                    Some("permissionDenied")
                } else {
                    Some("networkError")
                }
            }
        },
        Error::Device { .. } => Some("deviceError"),
        Error::Response(_) => Some("badResponse"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunnel_and_virtual_interface_classifiers_cover_windows_names() {
        for tunnel in [
            "utun3",
            "Meta",
            "meta-tun",
            "sing-box",
            "singbox0",
            "FlClash",
            "Clash Meta",
            "mihomo",
            "WireGuard Tunnel",
            "wg0",
            "OpenVPN TAP-Windows6",
            "ZeroTier One",
            "Tailscale",
            "nekobox",
            "v2rayN",
            "wintun",
        ] {
            assert!(
                is_tunnel_interface_name(tunnel),
                "expected tunnel: {tunnel}"
            );
        }
        assert!(!is_tunnel_interface_name("en0"));
        assert!(!is_tunnel_interface_name("WLAN"));
        assert!(!is_tunnel_interface_name("Ethernet"));
        assert!(!is_tunnel_interface_name("metal"));

        for virt in [
            "vEthernet (WSL)",
            "vEthernet (Default Switch)",
            "VMware Network Adapter VMnet8",
            "VirtualBox Host-Only Network",
            "vboxnet0",
            "Hyper-V Virtual Ethernet",
            "docker0",
            "br-1234abcd",
            "virbr0",
        ] {
            assert!(is_virtual_interface_name(virt), "expected virtual: {virt}");
        }
        assert!(!is_virtual_interface_name("WLAN"));
    }

    #[test]
    fn probe_failure_kind_distinguishes_port_refused_and_permission_denied() {
        let reset = Error::Io(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
        let refused = Error::Io(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
        let denied = Error::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert_eq!(probe_failure_kind(&reset), Some("portRefused"));
        assert_eq!(probe_failure_kind(&refused), Some("portRefused"));
        assert_eq!(probe_failure_kind(&denied), Some("permissionDenied"));
    }
}
