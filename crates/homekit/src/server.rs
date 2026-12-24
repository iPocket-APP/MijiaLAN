use crate::{
    crypto::{self, PairSetup, PairVerify, Session},
    mapping::{self, Database, Layout},
};
use anyhow::{Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use ed25519_dalek::SigningKey;
use mdns_sd::{DaemonEvent, IfKind, ServiceDaemon, ServiceInfo};
use mijialan_core::Engine;
use rand::{Rng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

mod pairing_diagnostics;
mod writes;
use pairing_diagnostics::Trace;
pub use pairing_diagnostics::{
    ConnectionDiagnostic, HomeResult, PairingDiagnostics, RetentionBucket, SetupAttempt,
};

#[derive(Clone, Serialize, Deserialize)]
struct Pairing {
    public: [u8; 32],
    admin: bool,
}
#[derive(Serialize, Deserialize)]
struct Identity {
    device_id: String,
    pin: String,
    setup_id: String,
    secret: [u8; 32],
    pairings: BTreeMap<String, Pairing>,
    port: u16,
    #[serde(default = "initial_state_number")]
    state_number: u16,
}

fn initial_state_number() -> u16 {
    1
}

fn new_pin() -> String {
    let mut rng = rand::thread_rng();
    loop {
        let text: String = (0..8)
            .map(|_| char::from(b'0' + rng.gen_range(0..10)))
            .collect();
        if text != "12345678"
            && text != "87654321"
            && text.as_bytes().iter().any(|b| *b != text.as_bytes()[0])
        {
            return format!("{}-{}-{}", &text[..3], &text[3..5], &text[5..]);
        }
    }
}

impl Identity {
    fn create() -> Self {
        let mut rng = rand::thread_rng();
        let pin = new_pin();
        let mut secret = [0; 32];
        rng.fill_bytes(&mut secret);
        let alphabet = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        Self {
            device_id: (0..6)
                .map(|_| format!("{:02X}", rng.r#gen::<u8>()))
                .collect::<Vec<_>>()
                .join(":"),
            pin,
            setup_id: (0..4)
                .map(|_| alphabet[rng.gen_range(0..36)] as char)
                .collect(),
            secret,
            pairings: BTreeMap::new(),
            port: 0,
            state_number: initial_state_number(),
        }
    }
    fn uri(&self) -> String {
        let code: u64 = self.pin.replace('-', "").parse().unwrap();
        let mut number = (2 << 31) | (2 << 27) | code;
        let mut digits = String::new();
        while number > 0 {
            digits.insert(
                0,
                b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"[(number % 36) as usize] as char,
            );
            number /= 36;
        }
        format!("X-HM://{:0>9}{}", digits, self.setup_id)
    }
}
impl Drop for Identity {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.secret.zeroize();
    }
}

pub struct BridgeInfo {
    pub running: bool,
    pub port: u16,
    pub paired: bool,
    pub code: String,
    pub uri: String,
    pub accessories: usize,
    pub error: Option<String>,
}
struct Shared {
    engine: Arc<Engine>,
    identity: Mutex<Identity>,
    layout: Mutex<Layout>,
    database: RwLock<Database>,
    stop: AtomicBool,
    dirty: AtomicBool,
    warning: Mutex<Option<String>>,
    keeps_awake: AtomicBool,
    setup_owner: Mutex<Option<(u64, Instant)>>,
    attempts: Mutex<Vec<Instant>>,
    connections: Mutex<BTreeMap<u64, TcpStream>>,
    writes: Mutex<writes::Pending>,
    address: SocketAddr,
    announced: bool,
    trace: Arc<Mutex<Trace>>,
    controller_departed: AtomicBool,
    recent_tcp_connections: AtomicUsize,
    failed_requests: AtomicUsize,
}
impl Shared {
    fn save_identity(&self, identity: &Identity) -> Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            bail!("家庭桥已停止");
        }
        self.engine
            .store
            .vault
            .set("homekit:identity", Some(serde_json::to_string(identity)?))?;
        self.dirty.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn advance_state_number(&self) {
        let mut identity = self.identity.lock().unwrap();
        if identity.pairings.is_empty() || !self.controller_departed.swap(false, Ordering::AcqRel) {
            return;
        }
        let previous = identity.state_number;
        identity.state_number = previous.checked_add(1).unwrap_or(1);
        if self.save_identity(&identity).is_err() {
            identity.state_number = previous;
            self.controller_departed.store(true, Ordering::Release);
        }
    }
    fn refresh(&self) -> Result<()> {
        let mut layout = self.layout.lock().unwrap();
        let database = mapping::build(&self.engine, &mut layout);
        let signature = serde_json::to_string(&database.accessories)?;
        // Values change independently. The configuration signature contains topology/metadata only.
        let mut topology: Value = serde_json::from_str(&signature)?;
        if let Some(accessories) = topology.as_array_mut() {
            for a in accessories {
                for s in a["services"].as_array_mut().unwrap() {
                    for c in s["characteristics"].as_array_mut().unwrap() {
                        if c["format"] != "string" {
                            c.as_object_mut().unwrap().remove("value");
                        }
                    }
                }
            }
        }
        let signature = topology.to_string();
        if layout.signature != signature {
            layout.version = (layout.version % 65535) + 1;
            layout.signature = signature;
            self.engine
                .store
                .vault
                .set("homekit:layout", Some(serde_json::to_string(&*layout)?))?;
            self.dirty.store(true, Ordering::Relaxed);
        }
        *self.database.write().unwrap() = database;
        Ok(())
    }
}

pub struct HomeKit {
    engine: Arc<Engine>,
    running: Mutex<Option<Arc<Shared>>>,
    lifecycle: Mutex<()>,
    trace: Arc<Mutex<Trace>>,
    error: Mutex<Option<String>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}
impl HomeKit {
    pub fn new(engine: Arc<Engine>) -> Self {
        Self {
            engine,
            running: Mutex::new(None),
            lifecycle: Mutex::new(()),
            trace: Arc::new(Mutex::new(Trace::default())),
            error: Mutex::new(None),
            thread: Mutex::new(None),
        }
    }
    pub fn start(&self) -> Result<()> {
        self.start_at((Ipv4Addr::UNSPECIFIED, 0).into(), true)
    }
    fn load_identity(&self) -> Result<Option<Identity>> {
        self.engine
            .store
            .vault
            .get("homekit:identity")?
            .map(|text| {
                serde_json::from_str(&text).map_err(|_| anyhow!("桥接身份损坏，未覆盖配对数据"))
            })
            .transpose()
    }
    #[cfg(target_os = "linux")]
    pub fn saved_pairing(&self) -> Result<Option<bool>> {
        Ok(self
            .load_identity()?
            .map(|identity| !identity.pairings.is_empty()))
    }
    pub fn start_at(&self, address: SocketAddr, announce: bool) -> Result<()> {
        let _lifecycle = self.lifecycle.lock().unwrap();
        self.start_recording_error(address, announce)
    }

    fn start_recording_error(&self, address: SocketAddr, announce: bool) -> Result<()> {
        let result = self.start_locked(address, announce);
        if let Err(error) = &result {
            *self.error.lock().unwrap() = Some(error.to_string());
        }
        result
    }

    fn start_locked(&self, address: SocketAddr, announce: bool) -> Result<()> {
        let mut running = self.running.lock().unwrap();
        if running.is_some() {
            return Ok(());
        }
        self.trace.lock().unwrap().clear_advertisement();
        let identity = self.load_identity()?.unwrap_or_else(Identity::create);
        let layout = match self.engine.store.vault.get("homekit:layout")? {
            Some(text) => serde_json::from_str(&text)?,
            None => Layout::default(),
        };
        let desired = if address.port() == 0 && identity.port != 0 {
            SocketAddr::new(address.ip(), identity.port)
        } else {
            address
        };
        let dual_stack = (desired.ip() == IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .then(|| bind_listener((Ipv6Addr::UNSPECIFIED, desired.port()).into(), true).ok())
            .flatten();
        let (listener, v4_only) = match dual_stack {
            Some(listener) => (listener, false),
            None => (bind_listener(desired, false)?, desired.is_ipv4()),
        };
        let port = listener.local_addr()?.port();
        let mut identity = identity;
        identity.port = port;
        identity.state_number = identity.state_number.max(1);
        let shared = Arc::new(Shared {
            engine: self.engine.clone(),
            identity: Mutex::new(identity),
            layout: Mutex::new(layout),
            database: RwLock::new(Database {
                accessories: vec![],
                bindings: BTreeMap::new(),
                names: BTreeMap::new(),
                warnings: Vec::new(),
                omitted_services: BTreeMap::new(),
            }),
            stop: AtomicBool::new(false),
            dirty: AtomicBool::new(true),
            warning: Mutex::new(None),
            keeps_awake: AtomicBool::new(false),
            setup_owner: Mutex::new(None),
            attempts: Mutex::new(vec![]),
            connections: Mutex::new(BTreeMap::new()),
            writes: Mutex::new(writes::Pending::default()),
            address,
            announced: announce,
            trace: self.trace.clone(),
            controller_departed: AtomicBool::new(true),
            recent_tcp_connections: AtomicUsize::new(0),
            failed_requests: AtomicUsize::new(0),
        });
        shared.save_identity(&shared.identity.lock().unwrap())?;
        shared.refresh()?;
        let mdns = if announce {
            Some(ServiceDaemon::new()?)
        } else {
            None
        };
        let advertised_ip = (!address.ip().is_unspecified()).then_some(address.ip());
        let mut monitor = None;
        if let Some(mdns) = &mdns {
            if let Some(ip) = advertised_ip {
                mdns.disable_interface(IfKind::All)?;
                mdns.enable_interface(ip)?;
            } else if v4_only {
                mdns.disable_interface(IfKind::IPv6)?;
            } else if address.is_ipv6() {
                mdns.disable_interface(IfKind::IPv4)?;
            }
            monitor = mdns.monitor().ok();
            if let Err(error) = advertise(mdns, &shared, advertised_ip) {
                let _ = mdns.shutdown();
                self.trace.lock().unwrap().advertisement_error();
                return Err(error);
            }
        }
        let worker = shared.clone();
        let thread = std::thread::Builder::new()
            .name("mijia-homekit".into())
            .spawn(move || {
                let mut refresh = Instant::now() - Duration::from_secs(6);
                let mut state_check = Instant::now();
                let mut revisions = worker.engine.state_revisions();
                let mut published = worker
                    .database
                    .read()
                    .unwrap()
                    .control_values(&worker.engine.states());
                let mut structure_revision = worker.layout.lock().unwrap().version;
                let mut awake = None;
                while !worker.stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            worker
                                .recent_tcp_connections
                                .fetch_add(1, Ordering::Relaxed);
                            let mut connections = worker.connections.lock().unwrap();
                            if connections.len() >= 32 {
                                continue;
                            }
                            let id = rand::random();
                            let Ok(copy) = stream.try_clone() else {
                                continue;
                            };
                            connections.insert(id, copy);
                            drop(connections);
                            worker.trace.lock().unwrap().connection_accepted(id);
                            let worker = worker.clone();
                            std::thread::spawn(move || {
                                let mut verified = false;
                                let result = serve(stream, &worker, id, &mut verified);
                                if verified {
                                    worker.controller_departed.store(true, Ordering::Release);
                                }
                                worker
                                    .trace
                                    .lock()
                                    .unwrap()
                                    .connection_closed(id, result.is_err());
                                worker.connections.lock().unwrap().remove(&id);
                                let mut owner = worker.setup_owner.lock().unwrap();
                                if owner.is_some_and(|(owner, _)| owner == id) {
                                    *owner = None;
                                }
                            });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => break,
                    }
                    if refresh.elapsed() > Duration::from_secs(5) {
                        let _ = worker.refresh();
                        if announce && worker.engine.store.config().keep_awake {
                            if awake.is_none() {
                                match keepawake::Builder::default()
                                    .idle(true)
                                    .app_name("MijiaLAN Rust")
                                    .app_reverse_domain("xyz.ipocket.MijiaLAN.Rust")
                                    .reason("HomeKit bridge")
                                    .create()
                                {
                                    Ok(assertion) => {
                                        awake = Some(assertion);
                                        *worker.warning.lock().unwrap() = None;
                                    }
                                    Err(error) => {
                                        *worker.warning.lock().unwrap() =
                                            Some(format!("无法阻止闲置休眠：{error}"));
                                    }
                                }
                            }
                        } else {
                            awake = None;
                            *worker.warning.lock().unwrap() = None;
                        }
                        worker.keeps_awake.store(awake.is_some(), Ordering::Relaxed);
                        refresh = Instant::now();
                    }
                    if state_check.elapsed() >= Duration::from_millis(250) {
                        state_check = Instant::now();
                        let current = worker.engine.state_revisions();
                        let version = worker.layout.lock().unwrap().version;
                        if current != revisions || version != structure_revision {
                            let states = worker.engine.states();
                            let next = worker.database.read().unwrap().control_values(&states);
                            if published.iter().any(|(id, value)| {
                                next.get(id).is_some_and(|current| current != value)
                            }) {
                                worker.advance_state_number();
                            }
                            published = next;
                            revisions = current;
                            structure_revision = version;
                        }
                    }
                    if worker.dirty.swap(false, Ordering::Relaxed)
                        && let Some(mdns) = &mdns
                        && advertise(mdns, &worker, advertised_ip).is_err()
                    {
                        worker.trace.lock().unwrap().advertisement_error();
                    }
                    if let Some(monitor) = &monitor {
                        for event in monitor.try_iter() {
                            match event {
                                DaemonEvent::Announce(..) => {
                                    worker.trace.lock().unwrap().advertised()
                                }
                                DaemonEvent::Error(..) => {
                                    worker.trace.lock().unwrap().advertisement_error()
                                }
                                _ => {}
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                if let Some(mdns) = mdns {
                    let _ = mdns.shutdown();
                }
            })?;
        *self.thread.lock().unwrap() = Some(thread);
        *running = Some(shared);
        *self.error.lock().unwrap() = None;
        Ok(())
    }
    /// Apply a saved selection to a running bridge without closing paired connections.
    pub fn refresh_accessories(&self) -> Result<()> {
        if let Some(shared) = self.running.lock().unwrap().as_ref() {
            shared.refresh()?;
        }
        Ok(())
    }

    pub fn stop(&self) {
        let _lifecycle = self.lifecycle.lock().unwrap();
        self.stop_locked();
    }

    fn stop_locked(&self) {
        if let Some(shared) = self.running.lock().unwrap().take() {
            let identity = shared.identity.lock().unwrap();
            shared.stop.store(true, Ordering::Relaxed);
            drop(identity);
            for (_, stream) in std::mem::take(&mut *shared.connections.lock().unwrap()) {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
            if let Some(thread) = self.thread.lock().unwrap().take() {
                let _ = thread.join();
            }
        }
    }
    /// Only the explicit, confirmed reset control invokes this operation.
    pub fn reset_pairing(&self) -> Result<()> {
        let _lifecycle = self.lifecycle.lock().unwrap();
        let running = self.running.lock().unwrap().clone();
        let settings = running
            .as_ref()
            .map(|shared| (shared.address, shared.announced));
        self.stop_locked();
        let fresh = Identity::create();
        if let Err(error) = self
            .engine
            .store
            .vault
            .set("homekit:identity", Some(serde_json::to_string(&fresh)?))
        {
            if let Some((address, announce)) = settings {
                let _ = self.start_recording_error(address, announce);
            }
            return Err(error.into());
        }
        if let Some((address, announce)) = settings {
            self.start_recording_error(address, announce)?;
        }
        Ok(())
    }

    /// Reissue an unused PIN without replacing the accessory identity or changing its port.
    pub fn refresh_setup_code(&self) -> Result<()> {
        let _lifecycle = self.lifecycle.lock().unwrap();
        let running = self.running.lock().unwrap();
        let shared = running.as_ref().ok_or_else(|| anyhow!("家庭桥尚未启动"))?;
        let mut owner = shared.setup_owner.lock().unwrap();
        let mut identity = shared.identity.lock().unwrap();
        if !identity.pairings.is_empty() {
            bail!("家庭桥已经配对，不能刷新配对码");
        }
        let mut pin = new_pin();
        while pin == identity.pin {
            pin = new_pin();
        }
        let old = std::mem::replace(&mut identity.pin, pin);
        if let Err(error) = shared.save_identity(&identity) {
            identity.pin = old;
            return Err(error);
        }
        *owner = None;
        Ok(())
    }
    pub fn info(&self) -> BridgeInfo {
        if let Some(shared) = self.running.lock().unwrap().as_ref() {
            let identity = shared.identity.lock().unwrap();
            let (accessories, mut warnings) = {
                let database = shared.database.read().unwrap();
                (
                    database.accessories.len().saturating_sub(1),
                    database.warnings.clone(),
                )
            };
            warnings.extend(shared.warning.lock().unwrap().clone());
            BridgeInfo {
                running: true,
                port: identity.port,
                paired: !identity.pairings.is_empty(),
                code: identity.pin.clone(),
                uri: identity.uri(),
                accessories,
                error: (!warnings.is_empty()).then(|| warnings.join("\n")),
            }
        } else {
            BridgeInfo {
                running: false,
                port: 0,
                paired: false,
                code: String::new(),
                uri: String::new(),
                accessories: 0,
                error: self.error.lock().unwrap().clone(),
            }
        }
    }

    /// Public status only: never clones a setup code, pairing URI, identity or key.
    pub fn diagnostic_snapshot(
        &self,
        states: &[mijialan_core::DeviceState],
    ) -> crate::diagnostics::BridgeDiagnostics {
        let running = self.running.lock().unwrap();
        if let Some(shared) = running.as_ref() {
            let (paired, state_number, controller_count) = {
                let identity = shared.identity.lock().unwrap();
                (
                    !identity.pairings.is_empty(),
                    identity.state_number,
                    identity.pairings.len(),
                )
            };
            let structure_revision = shared.layout.lock().unwrap().version;
            let database = shared.database.read().unwrap();
            crate::diagnostics::BridgeDiagnostics {
                status: "running".into(),
                paired,
                pairing_state_known: true,
                accessories: database.accessories.len().saturating_sub(1),
                keeps_awake: shared.keeps_awake.load(Ordering::Relaxed),
                structure_revision,
                read_failures: database.diagnostic_failures(states),
                state_number: Some(state_number),
                controls: database
                    .control_values(states)
                    .into_iter()
                    .map(|((aid, iid), result)| match result {
                        Ok(value) => json!({"aid":aid,"iid":iid,"status":0,"value":value}),
                        Err(status) => json!({"aid":aid,"iid":iid,"status":status}),
                    })
                    .collect(),
                controller_count: Some(controller_count),
                recent_tcp_connections: shared.recent_tcp_connections.load(Ordering::Relaxed),
                failed_requests: shared.failed_requests.load(Ordering::Relaxed),
                published_services: database.published_services(),
                omitted_services: database.omitted_services.clone(),
            }
        } else {
            crate::diagnostics::BridgeDiagnostics {
                status: self
                    .error
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map_or("stopped".into(), |error| format!("failed: {error}")),
                ..Default::default()
            }
        }
    }
}
impl Drop for HomeKit {
    fn drop(&mut self) {
        self.stop();
    }
}

fn advertise(mdns: &ServiceDaemon, shared: &Shared, address: Option<IpAddr>) -> Result<()> {
    let identity = shared.identity.lock().unwrap();
    let version = shared.layout.lock().unwrap().version;
    let hash = Sha512::digest(format!("{}{}", identity.setup_id, identity.device_id).as_bytes());
    let properties: Vec<(String, String)> = vec![
        ("c#".into(), version.to_string()),
        ("ff".into(), "0".into()),
        ("id".into(), identity.device_id.clone()),
        ("md".into(), "MijiaLAN Rust Bridge".into()),
        ("pv".into(), "1.1".into()),
        ("s#".into(), identity.state_number.to_string()),
        (
            "sf".into(),
            if identity.pairings.is_empty() {
                "1"
            } else {
                "0"
            }
            .into(),
        ),
        ("ci".into(), "2".into()),
        ("sh".into(), B64.encode(&hash[..4])),
    ];
    let hostname = format!("mijialan-rust-{}.local.", identity.setup_id.to_lowercase());
    let name = format!("MijiaLAN Rust {}", identity.setup_id);
    let info = ServiceInfo::new(
        "_hap._tcp.local.",
        &name,
        &hostname,
        address.map(|ip| ip.to_string()).as_deref().unwrap_or(""),
        identity.port,
        properties.as_slice(),
    )?;
    let info = if address.is_none() {
        info.enable_addr_auto()
    } else {
        info
    };
    mdns.register(info)?;
    Ok(())
}

fn bind_listener(address: SocketAddr, dual_stack: bool) -> std::io::Result<TcpListener> {
    let socket = socket2::Socket::new(
        socket2::Domain::for_address(address),
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )?;
    if dual_stack {
        socket.set_only_v6(false)?;
    }
    #[cfg(not(target_os = "windows"))]
    socket.set_reuse_address(true)?;
    socket.bind(&address.into())?;
    socket.listen(128)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

struct Request {
    method: String,
    target: String,
    body: Vec<u8>,
}
fn is_http_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

fn request(buffer: &mut Vec<u8>) -> Result<Option<Request>> {
    let Some(end) = buffer.windows(4).position(|s| s == b"\r\n\r\n") else {
        if buffer.len() > 16384 {
            bail!("headers too large");
        }
        return Ok(None);
    };
    if end > 16384 {
        bail!("headers too large");
    }
    let text = std::str::from_utf8(&buffer[..end])?;
    let mut lines = text.split("\r\n");
    let start_line = lines
        .next()
        .filter(|line| !line.is_empty())
        .ok_or_else(|| anyhow!("missing HTTP start"))?;
    let mut first = start_line.split(' ');
    let method = first
        .next()
        .filter(|token| !token.is_empty() && token.bytes().all(is_http_token_byte))
        .ok_or_else(|| anyhow!("invalid HTTP method"))?
        .to_owned();
    let target = first
        .next()
        .filter(|target| target.starts_with('/'))
        .ok_or_else(|| anyhow!("invalid HTTP target"))?
        .to_owned();
    let version = first
        .next()
        .ok_or_else(|| anyhow!("missing HTTP version"))?;
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") || first.next().is_some() {
        bail!("invalid HTTP start line");
    }
    let mut length = None;
    for line in lines {
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| anyhow!("invalid HTTP header"))?;
        if key.is_empty() || !key.bytes().all(is_http_token_byte) {
            bail!("invalid HTTP header name");
        }
        if key.eq_ignore_ascii_case("transfer-encoding") {
            bail!("transfer encoding unsupported");
        }
        if key.eq_ignore_ascii_case("content-length") {
            let digits = value.trim();
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                bail!("invalid content length");
            }
            let parsed = digits
                .parse::<usize>()
                .map_err(|_| anyhow!("content length overflow"))?;
            if let Some(existing) = length {
                if existing != parsed {
                    bail!("conflicting duplicate content length");
                }
            } else {
                length = Some(parsed);
            }
        }
    }
    let length = length.unwrap_or(0);
    if length > 262144 {
        bail!("body too large");
    }
    let offset = end + 4;
    let frame_end = offset
        .checked_add(length)
        .ok_or_else(|| anyhow!("frame size overflow"))?;
    if buffer.len() < frame_end {
        return Ok(None);
    }
    let body = buffer[offset..frame_end].to_vec();
    buffer.drain(..frame_end);
    Ok(Some(Request {
        method,
        target,
        body,
    }))
}
fn response(status: u16, content_type: &str, body: &[u8], event: bool) -> Vec<u8> {
    let phrase = match status {
        200 => "OK",
        204 => "No Content",
        207 => "Multi-Status",
        470 => "Connection Authorization Required",
        _ => "Error",
    };
    let mut data = format!(
        "{}/1.{} {status} {phrase}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
        if event { "EVENT" } else { "HTTP" },
        if event { 0 } else { 1 },
        body.len()
    )
    .into_bytes();
    data.extend_from_slice(body);
    data
}
fn json_response(status: u16, value: Value) -> Vec<u8> {
    response(
        status,
        "application/hap+json",
        value.to_string().as_bytes(),
        false,
    )
}
fn pairing_response(body: &[u8]) -> Vec<u8> {
    response(200, "application/pairing+tlv8", body, false)
}
fn pairing_error(state: u8, error: u8) -> Vec<u8> {
    pairing_response(&crypto::tlv(&[(6, &[state]), (7, &[error])]))
}

struct Connection {
    id: u64,
    setup: Option<PairSetup>,
    verify: Option<PairVerify>,
    session: Option<Session>,
    activate: Option<Session>,
    controller: Option<(String, [u8; 32])>,
    subscriptions: BTreeMap<(u64, u64), Value>,
}
impl Connection {
    fn authenticated(&self, shared: &Shared) -> bool {
        self.controller.as_ref().is_some_and(|(id, public)| {
            shared
                .identity
                .lock()
                .unwrap()
                .pairings
                .get(id)
                .is_some_and(|p| p.public == *public)
        })
    }
    fn route(&mut self, r: Request, shared: &Arc<Shared>) -> Result<Vec<u8>> {
        if r.method == "POST" && r.target == "/pair-setup" {
            let fields = crypto::parse(&r.body)?;
            let state = crypto::field(&fields, 6)?.first().copied().unwrap_or(0);
            let mut owner = shared.setup_owner.lock().unwrap();
            if !shared.identity.lock().unwrap().pairings.is_empty() {
                return Ok(pairing_error(state.saturating_add(1), 6));
            }
            if owner.is_some_and(|(id, at)| id != self.id && at.elapsed() < Duration::from_secs(30))
            {
                return Ok(pairing_error(state.saturating_add(1), 7));
            }
            if state == 1 {
                let mut attempts = shared.attempts.lock().unwrap();
                attempts.retain(|at| at.elapsed() < Duration::from_secs(60));
                if attempts.len() >= 8 {
                    return Ok(pairing_error(2, 5));
                }
                attempts.push(Instant::now());
                if crypto::field(&fields, 0)? != [0] {
                    return Ok(pairing_error(2, 1));
                }
                *owner = Some((self.id, Instant::now()));
                let (setup, body) = PairSetup::start(&shared.identity.lock().unwrap().pin)?;
                self.setup = Some(setup);
                return Ok(pairing_response(&body));
            }
            if owner.is_none_or(|(id, at)| id != self.id || at.elapsed() > Duration::from_secs(30))
            {
                return Ok(pairing_error(state.saturating_add(1), 2));
            }
            let result = (|| -> Result<Vec<u8>> {
                let setup = self
                    .setup
                    .as_mut()
                    .ok_or_else(|| anyhow!("setup not started"))?;
                if state == 3 {
                    return Ok(pairing_response(&setup.prove(&r.body)?));
                }
                if state == 5 {
                    let mut identity = shared.identity.lock().unwrap();
                    let signing = SigningKey::from_bytes(&identity.secret);
                    let (id, public, body) =
                        setup.finish(&r.body, &identity.device_id, &signing)?;
                    identity.pairings.insert(
                        id.clone(),
                        Pairing {
                            public,
                            admin: true,
                        },
                    );
                    if let Err(error) = shared.save_identity(&identity) {
                        identity.pairings.remove(&id);
                        return Err(error);
                    }
                    drop(identity);
                    shared
                        .trace
                        .lock()
                        .unwrap()
                        .record_pair_setup_completed(self.id, &id);
                    *owner = None;
                    return Ok(pairing_response(&body));
                }
                bail!("unknown setup state")
            })();
            return Ok(match result {
                Ok(v) => v,
                Err(_) => {
                    self.setup = None;
                    *owner = None;
                    pairing_error(state.saturating_add(1), 2)
                }
            });
        }
        if r.method == "POST" && r.target == "/pair-verify" {
            let result = (|| -> Result<Vec<u8>> {
                let fields = crypto::parse(&r.body)?;
                match crypto::field(&fields, 6)? {
                    [1] => {
                        let identity = shared.identity.lock().unwrap();
                        let (verify, body) = PairVerify::start(
                            &r.body,
                            &identity.device_id,
                            &SigningKey::from_bytes(&identity.secret),
                        )?;
                        self.verify = Some(verify);
                        Ok(pairing_response(&body))
                    }
                    [3] => {
                        let verify = self
                            .verify
                            .take()
                            .ok_or_else(|| anyhow!("verify not started"))?;
                        let (id, signature) = verify.controller(&r.body)?;
                        let identity = shared.identity.lock().unwrap();
                        let pairing = identity
                            .pairings
                            .get(&id)
                            .ok_or_else(|| anyhow!("unknown controller"))?;
                        let session = verify.finish(&id, &pairing.public, &signature)?;
                        let paired_public = pairing.public;
                        drop(identity);
                        shared
                            .trace
                            .lock()
                            .unwrap()
                            .record_pair_verify_completed(self.id, &id);
                        self.controller = Some((id, paired_public));
                        self.activate = Some(session);
                        Ok(pairing_response(&crypto::tlv(&[(6, &[4])])))
                    }
                    _ => bail!("unknown verify state"),
                }
            })();
            return Ok(result
                .unwrap_or_else(|_| pairing_error(if self.verify.is_some() { 4 } else { 2 }, 2)));
        }
        if r.target == "/identify"
            && r.method == "POST"
            && shared.identity.lock().unwrap().pairings.is_empty()
        {
            return Ok(response(204, "application/hap+json", &[], false));
        }
        if !self.authenticated(shared) || self.session.is_none() {
            return Ok(json_response(470, json!({"status":-70401})));
        }
        if r.target == "/pairings" && r.method == "POST" {
            let mut identity = shared.identity.lock().unwrap();
            if !identity
                .pairings
                .get(&self.controller.as_ref().unwrap().0)
                .is_some_and(|p| p.admin)
            {
                return Ok(pairing_error(2, 2));
            }
            let fields = crypto::parse(&r.body)?;
            let original = identity.pairings.clone();
            match crypto::field(&fields, 0)? {
                [3] => {
                    if identity.pairings.len() >= 16 {
                        return Ok(pairing_error(2, 4));
                    }
                    let id = std::str::from_utf8(crypto::field(&fields, 1)?)?.to_string();
                    let public: [u8; 32] = crypto::field(&fields, 3)?
                        .try_into()
                        .map_err(|_| anyhow!("invalid key"))?;
                    let permissions = crypto::field(&fields, 11)?;
                    if permissions != [0] && permissions != [1] {
                        return Ok(pairing_error(2, 2));
                    }
                    if identity
                        .pairings
                        .get(&id)
                        .is_some_and(|p| p.public != public)
                    {
                        return Ok(pairing_error(2, 1));
                    }
                    identity.pairings.insert(
                        id,
                        Pairing {
                            public,
                            admin: permissions == [1],
                        },
                    );
                }
                [4] => {
                    let id = std::str::from_utf8(crypto::field(&fields, 1)?)?;
                    identity.pairings.remove(id);
                    if !identity.pairings.values().any(|p| p.admin) {
                        identity.pairings.clear();
                    }
                }
                [5] => {
                    let mut body = crypto::tlv(&[(6, &[2])]);
                    for (index, (id, p)) in identity.pairings.iter().enumerate() {
                        if index > 0 {
                            body.extend_from_slice(&[255, 0]);
                        }
                        body.extend_from_slice(&crypto::tlv(&[
                            (1, id.as_bytes()),
                            (3, &p.public),
                            (11, &[u8::from(p.admin)]),
                        ]));
                    }
                    return Ok(pairing_response(&body));
                }
                _ => return Ok(pairing_error(2, 1)),
            }
            if !identity.pairings.values().any(|p| p.admin) {
                identity.pairings.clear();
            }
            if let Err(error) = shared.save_identity(&identity) {
                identity.pairings = original;
                return Err(error);
            }
            return Ok(pairing_response(&crypto::tlv(&[(6, &[2])])));
        }
        if r.target == "/accessories" && r.method == "GET" {
            let payload = shared.database.read().unwrap().json(&shared.engine);
            shared
                .trace
                .lock()
                .unwrap()
                .record_accessory_database(self.id, 200);
            return Ok(json_response(200, payload));
        }
        if r.target.starts_with("/characteristics?") && r.method == "GET" {
            let ids = r
                .target
                .split('?')
                .nth(1)
                .unwrap_or_default()
                .split('&')
                .find_map(|f| f.strip_prefix("id="))
                .unwrap_or_default();
            let database = shared.database.read().unwrap();
            let mut values = Vec::new();
            let mut errors = false;
            for id in ids.split(',').take(2048) {
                let Some((aid, iid)) = id
                    .split_once('.')
                    .and_then(|(a, i)| Some((a.parse::<u64>().ok()?, i.parse::<u64>().ok()?)))
                else {
                    continue;
                };
                let mut item = json!({"aid":aid,"iid":iid});
                let attribute = database.attribute(aid, iid);
                let result = shared.read(&database, aid, iid);
                if let Some(attribute) = attribute {
                    for flag in [
                        "type",
                        "perms",
                        "format",
                        "minValue",
                        "maxValue",
                        "minStep",
                        "unit",
                        "valid-values",
                    ] {
                        if (r.target.contains("meta=1")
                            || flag == "type" && r.target.contains("type=1")
                            || flag == "perms" && r.target.contains("perms=1"))
                            && attribute.get(flag).is_some()
                        {
                            item[flag] = attribute[flag].clone();
                        }
                    }
                }
                match result {
                    Ok(v) => item["value"] = v,
                    Err(status) => {
                        item["status"] = json!(status);
                        errors = true;
                    }
                }
                values.push(item);
            }
            if errors {
                for item in &mut values {
                    if item.get("status").is_none() {
                        item["status"] = json!(0);
                    }
                }
            }
            return Ok(json_response(
                if errors { 207 } else { 200 },
                json!({"characteristics":values}),
            ));
        }
        if r.target == "/characteristics" && r.method == "PUT" {
            let body: Value = serde_json::from_slice(&r.body)?;
            let items = body["characteristics"]
                .as_array()
                .ok_or_else(|| anyhow!("missing characteristics"))?;
            if items.len() > 2048 {
                bail!("too many writes");
            }
            // Match native CharacteristicProtocol:
            // 0 = turning On/Active on (goes first so brightness/speed lands on a powered device),
            // 2 = turning On/Active off (goes last, and suppresses companion operating writes in the
            // same service so "Turn Off" scenes never switch modes or power the device back on),
            // 1 = everything else.
            let mut contexts: Vec<Option<(u64, String)>> = Vec::with_capacity(items.len());
            let mut ranks: Vec<u8> = Vec::with_capacity(items.len());
            let mut service_power_ranks: BTreeMap<(u64, u64), u8> = BTreeMap::new();
            {
                let database = shared.database.read().unwrap();
                for item in items {
                    let context = item["aid"]
                        .as_u64()
                        .zip(item["iid"].as_u64())
                        .and_then(|(aid, iid)| database.service_info(aid, iid));
                    let rank = power_rank(
                        item.get("value"),
                        context.as_ref().map(|(_, kind)| kind.as_str()),
                    );
                    if let (Some(aid), Some((service_iid, _))) = (item["aid"].as_u64(), &context)
                        && rank != 1
                    {
                        service_power_ranks.insert((aid, *service_iid), rank);
                    }
                    contexts.push(context);
                    ranks.push(rank);
                }
            }
            let mut order: Vec<usize> = (0..items.len()).collect();
            order.sort_by_key(|&index| (ranks[index], index));
            let mut ordered_results: Vec<Option<Value>> = vec![None; items.len()];
            for index in order {
                let item = &items[index];
                let (Some(aid), Some(iid)) = (item["aid"].as_u64(), item["iid"].as_u64()) else {
                    continue;
                };
                // Release the database borrow before a successful rename
                // refreshes its metadata and configuration number.
                let (binding, name_key, attribute) = {
                    let database = shared.database.read().unwrap();
                    (
                        database.bindings.get(&(aid, iid)).cloned(),
                        database.names.get(&(aid, iid)).cloned(),
                        database.attribute(aid, iid).cloned(),
                    )
                };
                let suppressed_by_power_off =
                    contexts[index]
                        .as_ref()
                        .is_some_and(|(service_iid, char_type)| {
                            service_power_ranks.get(&(aid, *service_iid)) == Some(&2)
                                && is_suppressed_during_power_off(char_type)
                        });
                let mut status = 0;
                if let Some(binding) = binding {
                    if let Some(value) = item.get("value") {
                        let result = attribute
                            .as_ref()
                            .ok_or(-70409)
                            .and_then(|a| mapping::validate_write(a, value))
                            .and_then(|requested| {
                                shared.accept_write(
                                    (aid, iid),
                                    binding,
                                    requested,
                                    suppressed_by_power_off,
                                )
                            });
                        match result {
                            Err(error) => status = error,
                            Ok(shown) => {
                                if let Some(last) = self.subscriptions.get_mut(&(aid, iid)) {
                                    *last = shown.map_or(
                                        Value::Null,
                                        |value| json!({"aid":aid,"iid":iid,"value":value}),
                                    );
                                }
                            }
                        }
                    }
                } else if let Some(name_key) = name_key {
                    if let Some(value) = item.get("value") {
                        if let Some(name) = value
                            .as_str()
                            .filter(|n| !n.trim().is_empty() && n.len() <= 64)
                        {
                            if shared
                                .engine
                                .store
                                .update(|c| {
                                    c.homekit_names.insert(name_key, name.into());
                                })
                                .is_err()
                                || shared.refresh().is_err()
                            {
                                status = -70402;
                            }
                        } else {
                            status = -70410;
                        }
                    }
                } else if attribute.is_none() {
                    status = -70409;
                } else if item.get("value").is_some() && iid != 2 {
                    status = -70404;
                }
                if let Some(ev) = item.get("ev") {
                    let supports_events = attribute.as_ref().is_some_and(|a| {
                        a["perms"]
                            .as_array()
                            .is_some_and(|p| p.iter().any(|p| p == "ev"))
                    });
                    if status == 0 && !supports_events {
                        status = -70406;
                    } else if status == 0 {
                        match ev.as_bool() {
                            Some(true) if self.subscriptions.len() < 2048 => {
                                self.subscriptions.insert((aid, iid), Value::Null);
                            }
                            Some(true) => status = -70407,
                            Some(false) => {
                                self.subscriptions.remove(&(aid, iid));
                            }
                            None => status = -70410,
                        }
                    }
                }
                ordered_results[index] = Some(json!({"aid":aid,"iid":iid,"status":status}));
            }
            let results: Vec<Value> = ordered_results.into_iter().flatten().collect();
            let errors = results.iter().any(|v| v["status"] != 0);
            if errors {
                shared.failed_requests.fetch_add(1, Ordering::Relaxed);
            }
            return Ok(if errors {
                json_response(207, json!({"characteristics":results}))
            } else {
                response(204, "application/hap+json", &[], false)
            });
        }
        Ok(json_response(404, json!({"status":-70409})))
    }
}

fn power_rank(value: Option<&Value>, char_type: Option<&str>) -> u8 {
    let (Some(value), Some(kind)) = (value, char_type) else {
        return 1;
    };
    if kind != "25" && kind != "B0" {
        return 1;
    }
    if let Some(on) = value.as_bool() {
        return if on { 0 } else { 2 };
    }
    if let Some(n) = value.as_i64() {
        return if n != 0 { 0 } else { 2 };
    }
    if let Some(n) = value.as_u64() {
        return if n != 0 { 0 } else { 2 };
    }
    if let Some(n) = value.as_f64() {
        return if n != 0. { 0 } else { 2 };
    }
    1
}

/// Companion operating writes (speed, target mode, brightness, thresholds, swing) are suppressed
/// when the same PUT request turns their service off; power (`25`/`B0`), display units (`36`),
/// child lock (`A7`) and naming (`E3`) stay.
fn is_suppressed_during_power_off(char_type: &str) -> bool {
    !matches!(char_type, "25" | "B0" | "36" | "A7" | "E3")
}

fn serve(mut stream: TcpStream, shared: &Arc<Shared>, id: u64, verified: &mut bool) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_millis(250)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    stream.set_nodelay(true)?;
    let mut connection = Connection {
        id,
        setup: None,
        verify: None,
        session: None,
        activate: None,
        controller: None,
        subscriptions: BTreeMap::new(),
    };
    let mut wire = Vec::new();
    let mut plain = Vec::new();
    let mut input = [0; 8192];
    let mut last = Instant::now();
    while !shared.stop.load(Ordering::Relaxed) {
        if connection.session.is_some() && !connection.authenticated(shared) {
            break;
        }
        if let Some(session) = &mut connection.session {
            while wire.len() >= 2 {
                let len = u16::from_le_bytes([wire[0], wire[1]]) as usize;
                if len > 1024 {
                    bail!("oversized HAP frame");
                }
                if wire.len() < len + 18 {
                    break;
                }
                let frame: Vec<_> = wire.drain(..len + 18).collect();
                plain.extend_from_slice(&session.decode_frame(&frame)?);
            }
        } else {
            plain.append(&mut wire);
        }
        while let Some(request) = request(&mut plain)? {
            let exchange = pairing_diagnostics::exchange(&request);
            let response = connection.route(request, shared);
            if let Some((phase, state)) = exchange {
                shared
                    .trace
                    .lock()
                    .unwrap()
                    .handshake(id, phase, state, response.as_deref().ok());
            }
            let response = response?;
            if let Some(session) = &mut connection.session {
                stream.write_all(&session.encode(&response)?)?;
            } else {
                stream.write_all(&response)?;
            }
            if let Some(session) = connection.activate.take() {
                *verified = true;
                connection.session = Some(session);
                wire.append(&mut plain);
                break;
            }
        }
        if plain.len() > 278528 || wire.len() > 278528 {
            bail!("buffer limit");
        }
        if let Some(session) = &mut connection.session {
            let database = shared.database.read().unwrap();
            let mut changed = Vec::new();
            for ((aid, iid), last_value) in &mut connection.subscriptions {
                let result = shared.read(&database, *aid, *iid);
                let item = match result {
                    Ok(value) => json!({"aid":aid,"iid":iid,"value":value}),
                    Err(status) => json!({"aid":aid,"iid":iid,"status":status}),
                };
                if *last_value != item {
                    *last_value = item.clone();
                    changed.push(item);
                }
            }
            drop(database);
            if !changed.is_empty() {
                let body = json!({"characteristics":changed}).to_string();
                let event = response(200, "application/hap+json", body.as_bytes(), true);
                stream.write_all(&session.encode(&event)?)?;
            }
        }
        match stream.read(&mut input) {
            Ok(0) => break,
            Ok(n) => {
                wire.extend_from_slice(&input[..n]);
                last = Instant::now();
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                if connection.session.is_none() && last.elapsed() > Duration::from_secs(60) {
                    break;
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    let mut owner = shared.setup_owner.lock().unwrap();
    if owner.is_some_and(|(id, _)| id == connection.id) {
        *owner = None;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hap_http_parser_accepts_well_formed_requests_and_pipelined_frames() {
        let mut buf =
            b"GET /accessories HTTP/1.1\r\nHost: bridge.local\r\n\r\nPOST /identify HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}".to_vec();
        let first = request(&mut buf).unwrap().unwrap();
        assert_eq!(first.method, "GET");
        assert_eq!(first.target, "/accessories");
        assert!(first.body.is_empty());

        let second = request(&mut buf).unwrap().unwrap();
        assert_eq!(second.method, "POST");
        assert_eq!(second.target, "/identify");
        assert_eq!(second.body, b"{}");
        assert!(buf.is_empty());
    }

    #[test]
    fn hap_http_parser_rejects_malformed_lengths_smuggling_and_oversized_frames() {
        for invalid in [
            "POST /pair-setup HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            "POST /pair-setup HTTP/1.1\r\nContent-Length: +4\r\n\r\ntest",
            "POST /pair-setup HTTP/1.1\r\nContent-Length: 99999999999999999999999999\r\n\r\n",
            "POST /pair-setup HTTP/1.1\r\nContent-Length: 262145\r\n\r\n",
            "POST /pair-setup HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 4\r\n\r\ntest",
            "POST /pair-setup HTTP/1.1\r\nContent-Length : 2\r\n\r\n{}",
            "POST /pair-setup HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            "GET accessories HTTP/1.1\r\n\r\n",
            "GET /accessories HTTP/2.0\r\n\r\n",
        ] {
            let mut buf = invalid.as_bytes().to_vec();
            assert!(
                request(&mut buf).is_err(),
                "expected malformed frame to be rejected: {invalid:?}"
            );
        }

        let mut oversized_headers = format!(
            "GET /accessories HTTP/1.1\r\nX-Pad: {}\r\n\r\n",
            "a".repeat(16385)
        )
        .into_bytes();
        assert!(request(&mut oversized_headers).is_err());
    }
}
