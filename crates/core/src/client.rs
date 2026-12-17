use crate::packet::{self, Error, Result, Token};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    time::{Duration, Instant, SystemTime},
};

type PropertyId = (u32, u32);
const PROPERTIES_PER_REQUEST: usize = 15;
const USER_ACK_TIMEOUT: i64 = -9999;
const CLOCK_MAX_AGE: Duration = Duration::from_secs(120);
const PROPERTY_RETRY_DELAYS_SECS: [u64; 4] = [60, 120, 300, 600];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PropertyFallback {
    pub requested: usize,
    pub rejected_batch_size: usize,
    pub single_attempts: usize,
    pub single_replies: usize,
}

#[derive(Clone, Debug)]
pub struct ClientDiagnostics {
    pub last_hello: Option<SystemTime>,
    pub last_authenticated_reply: Option<SystemTime>,
    pub batch_limit: usize,
    pub suppressed_properties: usize,
    pub read_backoff_seconds: u64,
    pub last_fallback: Option<PropertyFallback>,
    pub reads: u64,
    pub failures: u64,
    pub timeouts: u64,
    pub firmware: Option<String>,
}

#[derive(Default)]
pub(crate) struct PropertyBatch {
    pub items: Vec<Value>,
    pub failures: BTreeMap<PropertyId, String>,
}

/// Mutable ownership serializes requests to one device. Never execute this blocking client on the UI thread.
pub struct MiioClient {
    endpoint: SocketAddrV4,
    token: Token,
    timeout: Duration,
    clock: Option<(packet::Header, Instant)>,
    next_id: u32,
    last_hello: Option<SystemTime>,
    last_authenticated_reply: Option<SystemTime>,
    last_authenticated_instant: Option<Instant>,
    batch_limit: usize,
    unanswered: BTreeMap<PropertyId, Instant>,
    property_retry_at: Option<Instant>,
    consecutive_property_backoffs: usize,
    last_fallback: Option<PropertyFallback>,
    reads: u64,
    failures: u64,
    timeouts: u64,
    firmware: Option<String>,
}

impl MiioClient {
    pub fn new(host: Ipv4Addr, token: Token) -> Self {
        Self::with_port(host, packet::PORT, token)
    }
    pub fn with_port(host: Ipv4Addr, port: u16, token: Token) -> Self {
        Self {
            endpoint: SocketAddrV4::new(host, port),
            token,
            timeout: Duration::from_secs(2),
            clock: None,
            next_id: 100,
            last_hello: None,
            last_authenticated_reply: None,
            last_authenticated_instant: None,
            batch_limit: PROPERTIES_PER_REQUEST,
            unanswered: BTreeMap::new(),
            property_retry_at: None,
            consecutive_property_backoffs: 0,
            last_fallback: None,
            reads: 0,
            failures: 0,
            timeouts: 0,
            firmware: None,
        }
    }
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    pub fn diagnostics(&self) -> ClientDiagnostics {
        let now = Instant::now();
        ClientDiagnostics {
            last_hello: self.last_hello,
            last_authenticated_reply: self.last_authenticated_reply,
            batch_limit: self.batch_limit,
            suppressed_properties: self
                .unanswered
                .values()
                .filter(|until| **until > now)
                .count(),
            read_backoff_seconds: self
                .property_retry_at
                .map_or(0, |until| until.saturating_duration_since(now).as_secs()),
            last_fallback: self.last_fallback.clone(),
            reads: self.reads,
            failures: self.failures,
            timeouts: self.timeouts,
            firmware: self.firmware.clone(),
        }
    }

    pub(crate) fn reset_read_backoff(&mut self) {
        self.batch_limit = PROPERTIES_PER_REQUEST;
        self.unanswered.clear();
        self.property_retry_at = None;
        self.consecutive_property_backoffs = 0;
    }

    pub fn is_backing_off_property_reads(&self) -> bool {
        self.property_retry_at
            .is_some_and(|until| until > Instant::now())
    }

    fn schedule_property_retry_backoff(&mut self) {
        let index = self
            .consecutive_property_backoffs
            .min(PROPERTY_RETRY_DELAYS_SECS.len() - 1);
        self.consecutive_property_backoffs = self.consecutive_property_backoffs.saturating_add(1);
        self.property_retry_at =
            Some(Instant::now() + Duration::from_secs(PROPERTY_RETRY_DELAYS_SECS[index]));
    }

    pub(crate) fn note_read_outcome(&mut self, error: Option<&Error>) {
        self.reads = self.reads.saturating_add(1);
        if let Some(error) = error {
            self.failures = self.failures.saturating_add(1);
            if matches!(error, Error::Timeout | Error::NoEncryptedReply) {
                self.timeouts = self.timeouts.saturating_add(1);
            }
        }
    }

    fn socket(&self) -> Result<UdpSocket> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_write_timeout(Some(self.timeout))?;
        socket.connect(self.endpoint)?;
        Ok(socket)
    }

    pub fn handshake(&mut self) -> Result<packet::Header> {
        let socket = self.socket()?;
        socket.send(&packet::HELLO)?;
        let deadline = Instant::now() + self.timeout;
        let mut buffer = [0u8; 65535];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::Timeout);
            }
            socket.set_read_timeout(Some(remaining))?;
            let len = socket.recv(&mut buffer).map_err(network_error)?;
            if len != packet::HEADER_LEN {
                continue;
            }
            if let Ok(header) = packet::header(&buffer[..len]) {
                if header.device_id == 0 || header.device_id == u32::MAX {
                    continue;
                }
                self.clock = Some((header, Instant::now()));
                self.last_hello = Some(SystemTime::now());
                return Ok(header);
            }
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        // Read retries are safe. Ambiguous writes/actions are surfaced rather than executed twice.
        let attempts = if matches!(
            method,
            "miIO.info" | "get_properties" | "get_prop" | "get_status"
        ) {
            2
        } else {
            1
        };
        self.call_with_attempts(method, params, attempts)
    }

    pub(crate) fn call_with_attempts(
        &mut self,
        method: &str,
        params: Value,
        attempts: usize,
    ) -> Result<Value> {
        let mut hello_answered = false;
        for attempt in 0..attempts {
            if self
                .clock
                .is_none_or(|(_, at)| at.elapsed() > Duration::from_secs(120))
            {
                self.handshake()?;
                hello_answered = true;
            }
            match self.send(method, params.clone()) {
                Err(Error::Timeout) => {
                    self.clock = None;
                    if attempt + 1 == attempts {
                        return Err(if hello_answered {
                            Error::NoEncryptedReply
                        } else {
                            Error::Timeout
                        });
                    }
                }
                result => return result,
            }
        }
        Err(Error::Timeout)
    }

    fn send(&mut self, method: &str, params: Value) -> Result<Value> {
        let (clock, at) = self.clock.ok_or(Error::Timeout)?;
        self.next_id = self.next_id % 9999 + 1;
        let id = self.next_id;
        let mut body = serde_json::to_vec(&json!({"id": id, "method": method, "params": params}))
            .map_err(|_| Error::Response("无法编码请求".into()))?;
        body.push(0);
        let stamp = clock
            .stamp
            .wrapping_add(at.elapsed().as_secs() as u32)
            .wrapping_add(1);
        let request = packet::encode(&body, &self.token, clock.device_id, stamp)?;
        let socket = self.socket()?;
        socket.send(&request)?;
        let deadline = Instant::now() + self.timeout;
        let mut buffer = [0u8; 65535];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::Timeout);
            }
            socket.set_read_timeout(Some(remaining))?;
            let length = socket.recv(&mut buffer).map_err(network_error)?;
            if length <= packet::HEADER_LEN {
                continue;
            }
            let (header, payload) = packet::decode(&buffer[..length], &self.token)?;
            if header.device_id != clock.device_id {
                continue;
            }
            let json = parse_json(&payload)?;
            if json["id"].as_u64() != Some(id as u64) {
                continue;
            }
            self.clock = Some((header, Instant::now()));
            self.last_authenticated_reply = Some(SystemTime::now());
            self.last_authenticated_instant = Some(Instant::now());
            if let Some(error) = json.get("error") {
                return Err(Error::Device {
                    code: error["code"].as_i64().unwrap_or(-1),
                    message: error["message"].as_str().unwrap_or("未知设备错误").into(),
                });
            }
            return json
                .get("result")
                .cloned()
                .ok_or_else(|| Error::Response("响应缺少 result".into()));
        }
    }

    pub fn info(&mut self) -> Result<Value> {
        let result = self.call("miIO.info", json!([]))?;
        if let Some(fw) = result["fw_ver"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.firmware = Some(fw.to_owned());
        }
        Ok(result)
    }

    pub fn get_properties(&mut self, did: &str, properties: &[(u32, u32)]) -> Result<Vec<Value>> {
        Ok(self.read_properties(did, properties)?.items)
    }

    pub(crate) fn read_properties(
        &mut self,
        did: &str,
        properties: &[PropertyId],
    ) -> Result<PropertyBatch> {
        let mut batch = PropertyBatch::default();
        if properties.is_empty() {
            return Ok(batch);
        }
        let now = Instant::now();
        if self.property_retry_at.is_some_and(|until| until > now) {
            return Err(Error::PropertyReadBackoff);
        }
        self.property_retry_at = None;
        self.unanswered.retain(|_, until| *until > now);
        let mut requested = Vec::new();
        for &property in properties {
            if self.unanswered.contains_key(&property) {
                batch
                    .failures
                    .insert(property, "设备未应答此属性（-9999）".into());
            } else {
                requested.push(property);
            }
        }
        if requested.is_empty() {
            return Err(Error::PropertyReadBackoff);
        }
        let mut fallback = None;
        let mut first_failure = None;
        let mut silent_drop = false;
        let mut unanswered = Vec::new();
        let mut answered = false;
        let mut start = 0;
        let batch_attempts = if self.consecutive_property_backoffs > 0 {
            1
        } else {
            2
        };
        while start < requested.len() {
            let end = (start + self.batch_limit).min(requested.len());
            let chunk = &requested[start..end];
            start = end;
            let error = match self.read_chunk(did, chunk, batch_attempts) {
                Ok(items) => {
                    answered = true;
                    batch.items.extend(items);
                    continue;
                }
                Err(error) => error,
            };
            let ack_timeout = matches!(
                error,
                Error::Device {
                    code: USER_ACK_TIMEOUT,
                    ..
                }
            );
            if matches!(error, Error::NoEncryptedReply)
                && self
                    .last_authenticated_instant
                    .is_some_and(|at| at.elapsed() <= CLOCK_MAX_AGE)
            {
                silent_drop = true;
                for &property in chunk {
                    batch.failures.insert(property, error.to_string());
                }
                first_failure.get_or_insert(error);
                break;
            }
            let transport_failure = matches!(
                error,
                Error::Timeout | Error::NoEncryptedReply | Error::Io(_) | Error::Checksum
            );
            for &property in chunk {
                batch.failures.insert(property, error.to_string());
            }
            first_failure.get_or_insert(error);
            if transport_failure {
                break;
            }
            if !ack_timeout {
                continue;
            }
            let (deadline, stats) = fallback.get_or_insert_with(|| {
                (
                    Instant::now() + Duration::from_millis(1500),
                    PropertyFallback {
                        requested: properties.len(),
                        rejected_batch_size: chunk.len(),
                        single_attempts: 0,
                        single_replies: 0,
                    },
                )
            });
            if let [property] = chunk {
                unanswered.push(*property);
                continue;
            }
            let original_timeout = self.timeout;
            let mut replies = 0;
            for &property in chunk {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() || stats.single_attempts >= PROPERTIES_PER_REQUEST {
                    break;
                }
                stats.single_attempts += 1;
                self.set_timeout(
                    original_timeout
                        .min(remaining)
                        .min(Duration::from_millis(300)),
                );
                match self.read_chunk(did, &[property], 1) {
                    Ok(items) => {
                        replies += 1;
                        stats.single_replies += 1;
                        answered = true;
                        batch.failures.remove(&property);
                        batch.items.extend(items);
                    }
                    Err(Error::Device {
                        code: USER_ACK_TIMEOUT,
                        ..
                    }) => unanswered.push(property),
                    Err(_) => break,
                }
            }
            self.timeout = original_timeout;
            if replies > 0 {
                self.batch_limit = self.batch_limit.min((chunk.len() / 2).max(1));
            }
        }
        if let Some((_, stats)) = fallback {
            self.last_fallback = Some(stats);
        }
        if answered {
            let has_available_value = batch
                .items
                .iter()
                .any(|item| item["code"].as_i64() == Some(0) && item.get("value").is_some());
            if !batch.items.is_empty() && !has_available_value {
                // Every requested property returned a negative code (e.g. -4003 / -4004 across the whole spec):
                // back off background polling instead of hammering an unsupported LAN table every few seconds.
                self.schedule_property_retry_backoff();
            } else {
                self.consecutive_property_backoffs = 0;
                let deadline = Instant::now() + Duration::from_secs(600);
                self.unanswered
                    .extend(unanswered.into_iter().map(|p| (p, deadline)));
            }
            return Ok(batch);
        }
        let error = first_failure.unwrap_or(Error::PropertyReadBackoff);
        if silent_drop
            || matches!(
                error,
                Error::Device {
                    code: USER_ACK_TIMEOUT,
                    ..
                }
            )
        {
            self.schedule_property_retry_backoff();
        }
        Err(error)
    }

    fn read_chunk(
        &mut self,
        did: &str,
        properties: &[PropertyId],
        attempts: usize,
    ) -> Result<Vec<Value>> {
        let params: Vec<_> = properties
            .iter()
            .map(|(siid, piid)| json!({"did": did, "siid": siid, "piid": piid}))
            .collect();
        let response = self.call_with_attempts("get_properties", json!(params), attempts)?;
        let Value::Array(mut items) = response else {
            return Err(Error::Response("属性结果不是数组".into()));
        };
        items.retain(|item| {
            let siid = item["siid"].as_u64().and_then(|id| u32::try_from(id).ok());
            let piid = item["piid"].as_u64().and_then(|id| u32::try_from(id).ok());
            siid.zip(piid).is_some_and(|id| properties.contains(&id))
        });
        Ok(items)
    }

    pub(crate) fn action(
        &mut self,
        did: &str,
        siid: u32,
        aiid: u32,
        inputs: &[(u32, Value)],
    ) -> Result<()> {
        let arguments: Vec<_> = inputs
            .iter()
            .map(|(piid, value)| json!({"piid":piid,"value":value}))
            .collect();
        let result = self.call(
            "action",
            json!({"did":did,"siid":siid,"aiid":aiid,"in":arguments}),
        )?;
        match result["code"].as_i64() {
            Some(0 | 1) => Ok(()),
            Some(code) => Err(Error::Device {
                code,
                message: "设备拒绝动作".into(),
            }),
            None => Err(Error::Response("动作响应缺少返回码".into())),
        }
    }

    pub fn set_property(&mut self, did: &str, siid: u32, piid: u32, value: Value) -> Result<()> {
        let response = self.call(
            "set_properties",
            json!([{"did": did, "siid": siid, "piid": piid, "value": value}]),
        )?;
        let items = response
            .as_array()
            .filter(|v| v.len() == 1)
            .ok_or_else(|| Error::Response("写入返回结果数量不符".into()))?;
        let Some(fields) = items[0].as_object() else {
            return Err(Error::Response("写入响应缺少返回码".into()));
        };
        if fields.get("siid").and_then(Value::as_u64) != Some(siid as u64)
            || fields.get("piid").and_then(Value::as_u64) != Some(piid as u64)
        {
            return Err(Error::Response("写入结果与请求属性不匹配".into()));
        }
        if let Some(raw_code) = fields.get("code") {
            match raw_code.as_i64() {
                Some(0 | 1) => return Ok(()),
                Some(code) => {
                    return Err(Error::Device {
                        code,
                        message: "设备拒绝写入".into(),
                    });
                }
                None => return Err(Error::Response("写入响应缺少返回码".into())),
            }
        }
        // Some LAN firmware acknowledges `set_properties` by echoing the written property without a `code` field.
        // Accept such an entry only when it has no `error` and its `did`/`value` (if present) match the request.
        if fields.get("error").is_some_and(|v| !v.is_null()) {
            return Err(Error::Response("写入响应缺少返回码".into()));
        }
        if let Some(reply_did) = fields.get("did").filter(|v| !v.is_null()) {
            let matches_did = reply_did.as_str().is_some_and(|s| s == did)
                || reply_did.as_i64().is_some_and(|n| n.to_string() == did)
                || reply_did.as_u64().is_some_and(|n| n.to_string() == did);
            if !matches_did {
                return Err(Error::Response("写入结果与请求属性不匹配".into()));
            }
        }
        if let Some(reply_val) = fields.get("value").filter(|v| !v.is_null()) {
            let same_val = reply_val == &value
                || reply_val
                    .as_f64()
                    .zip(value.as_f64())
                    .is_some_and(|(a, b)| a.is_finite() && b.is_finite() && (a - b).abs() < 1e-5);
            if !same_val {
                return Err(Error::Response("写入响应缺少返回码".into()));
            }
        }
        Ok(())
    }
}

fn network_error(error: std::io::Error) -> Error {
    if matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ) {
        Error::Timeout
    } else {
        Error::Io(error)
    }
}

pub fn parse_json(payload: &[u8]) -> Result<Value> {
    let end = payload
        .iter()
        .position(|b| *b == 0)
        .unwrap_or(payload.len());
    let text = String::from_utf8_lossy(&payload[..end]);
    let repaired = text
        .replace(",,\"otu_stat\"", ",\"otu_stat\"")
        .replace("\"value\":00", "\"value\":0");
    let value: Value = serde_json::from_str(&text)
        .or_else(|_| serde_json::from_str(&repaired))
        .map_err(|_| Error::Response("设备返回了无效 JSON".into()))?;
    if !value.is_object() {
        return Err(Error::Response("设备响应不是对象".into()));
    }
    Ok(value)
}
