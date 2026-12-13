//! Shareable support reports built from an explicit allow-list, never from device/config serialization.
use chrono::{DateTime, Local, SecondsFormat, Utc};
use mijialan_core::Engine;
use regex::{Captures, Regex};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    fmt,
    io::Write,
    net::Ipv6Addr,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, SystemTime},
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadFailure {
    pub device_id: String,
    pub aid: u64,
    pub iid: u64,
    pub service: String,
    pub characteristic: String,
    pub source: String,
    pub status: i32,
}

#[derive(Clone, Debug, Default)]
pub struct BridgeDiagnostics {
    pub status: String,
    pub paired: bool,
    pub pairing_state_known: bool,
    pub accessories: usize,
    pub keeps_awake: bool,
    pub structure_revision: u64,
    pub read_failures: Vec<ReadFailure>,
    pub state_number: Option<u16>,
    pub controls: Vec<Value>,
}

#[derive(Clone, Copy, Default)]
pub struct Checks {
    pub probe_offline: bool,
    pub browse_bonjour: bool,
}

#[derive(Clone, Debug)]
pub struct ApplicationInfo {
    pub version: String,
    pub build: String,
    pub os_version: String,
}
impl Default for ApplicationInfo {
    fn default() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").into(),
            build: String::new(),
            os_version: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        }
    }
}

pub fn timestamp(time: SystemTime) -> String {
    DateTime::<Utc>::from(time).to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn sensitive(name: &str) -> bool {
    let normalized = name.to_ascii_lowercase().replace('_', "-");
    let compact = normalized.replace(['-', ' '], "");
    if [
        "ipaddress",
        "macaddress",
        "privatekey",
        "publickey",
        "pairingkey",
        "pairingcode",
        "setupcode",
        "setuppin",
        "ltsk",
        "ltpk",
    ]
    .contains(&compact.as_str())
        || [
            "token",
            "password",
            "passwd",
            "secret",
            "credential",
            "credentials",
            "ssid",
        ]
        .iter()
        .any(|suffix| compact.ends_with(suffix))
    {
        return true;
    }
    normalized.split(['-', ' ']).any(|part| {
        [
            "token",
            "password",
            "passwd",
            "secret",
            "ssecurity",
            "servicetoken",
            "passtoken",
            "authorization",
            "credential",
            "credentials",
            "ssid",
            "bssid",
            "ip",
            "mac",
            "pairing",
            "certificate",
        ]
        .contains(&part)
    }) || ["private-key", "public-key", "setup-code"]
        .iter()
        .any(|part| normalized.contains(part))
}

pub fn redact(text: &str) -> String {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| [
        r"(?i)\b[0-9a-f]{32,}\b",
        r"(?i)\b(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}\b",
        r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b",
        r"\b[0-9]{3}-[0-9]{2}-[0-9]{3}\b",
        r#"(?i)X-HM://[^\s"<>]+"#,
        r#"(?i)\b(?:token|password|passwd|secret|ssecurity|servicetoken|passtoken|authorization|(?:private|public)[-_ ]?key|(?:access|refresh)[-_ ]?token|ltsk|ltpk|ssid|bssid|pairing[-_ ]?(?:key|code)|setup[-_ ]?(?:code|pin))["']?\s*[:=]\s*(?:"[^"]*"|'[^']*'|[^\s,;&}]+)"#,
    ].into_iter().map(|pattern| Regex::new(pattern).expect("diagnostic redaction expression")).collect());
    let mut output = text.to_owned();
    for pattern in patterns {
        output = pattern.replace_all(&output, "[redacted]").into_owned();
    }
    static IPV6: OnceLock<Regex> = OnceLock::new();
    IPV6.get_or_init(|| {
        Regex::new(r"(?i)(?:[0-9a-f]{0,4}:){2,}[0-9a-f]{0,4}(?:%[a-z0-9_.-]+)?").unwrap()
    })
    .replace_all(&output, |matched: &Captures<'_>| {
        let candidate = &matched[0];
        if candidate
            .split('%')
            .next()
            .unwrap_or_default()
            .parse::<Ipv6Addr>()
            .is_ok()
        {
            "[redacted]".to_string()
        } else {
            candidate.to_string()
        }
    })
    .into_owned()
}

fn public_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact(text)),
        Value::Array(items) => Value::Array(items.iter().map(public_value).collect()),
        Value::Object(items) => Value::Object(
            items
                .iter()
                .filter(|(key, _)| !sensitive(key))
                .map(|(key, value)| (redact(key), public_value(value)))
                .collect(),
        ),
        value => value.clone(),
    }
}

pub fn report(
    engine: &Engine,
    bridge: &crate::HomeKit,
    application: &ApplicationInfo,
    now: SystemTime,
) -> Value {
    report_with_checks(engine, bridge, application, now, Checks::default())
}

pub fn report_with_checks(
    engine: &Engine,
    home: &crate::HomeKit,
    application: &ApplicationInfo,
    now: SystemTime,
    checks: Checks,
) -> Value {
    let offline = if checks.probe_offline {
        engine.probe_offline()
    } else {
        BTreeMap::new()
    };
    let states = engine.states();
    let probes = engine.probe_diagnostics();
    let commands = engine.command_diagnostics();
    let pairing = home.pairing_diagnostics(checks.browse_bonjour);
    let bridge = home.diagnostic_snapshot(&states);
    let mut failures = BTreeMap::<&str, Vec<&ReadFailure>>::new();
    for failure in &bridge.read_failures {
        failures
            .entry(&failure.device_id)
            .or_default()
            .push(failure);
    }
    let devices: Vec<_> = states.iter().map(|state| {
        let document = mijialan_core::Specification::bundled(&state.device.model).map(str::to_owned)
            .or_else(|| engine.store.cached_spec(&state.device.model));
        let spec_type = document.and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| value["type"].as_str().map(str::to_owned));
        let probe = probes.get(&state.device.did);
        let lan = probe.and_then(|probe| probe.lan.as_ref()).map(|lan| json!({
            "lastHelloAt": lan.last_hello.map(timestamp),
            "lastAuthenticatedReplyAt": lan.last_authenticated_reply.map(timestamp),
            "batchLimit": lan.batch_limit, "suppressedProperties": lan.suppressed_properties,
            "readBackoffSeconds": lan.read_backoff_seconds, "lastFallback": lan.last_fallback,
        }));
        let offline_probe = offline.get(&state.device.did).map(|probe| json!({
            "hello": probe.hello, "authenticatedReply": probe.authenticated_reply, "error": probe.error,
        }));
        let history: Vec<_> = commands.get(&state.device.did).into_iter().flatten().map(|command| json!({
            "at": timestamp(command.at), "method": command.method, "address": command.address,
            "outcome": command.outcome, "error": command.error,
        })).collect();
        let readings: Vec<_> = state.spec.properties.iter().filter(|p| p.readable && !sensitive(&p.name)).map(|property| {
            let key = property.key();
            let value = state.values.get(&key).map(|value| public_value(value).to_string());
            let error = state.errors.get(&key);
            let code = if let Some(error) = error {
                error.strip_prefix("设备返回 ").and_then(|code| code.parse::<i64>().ok())
            } else { value.as_ref().map(|_| 0) };
            json!({"id":format!("p:{}:{}", property.siid, property.piid), "name":property.label(),
                "value":value, "code":code, "error":error,
                "updatedAt":probe.and_then(|p| p.last_read).map(timestamp)})
        }).collect();
        let home_failures: Vec<_> = failures.get(state.device.did.as_str()).into_iter().flatten().map(|failure| {
            json!({"service":failure.service, "characteristic":failure.characteristic, "source":failure.source,
                "status":failure.status, "aid":failure.aid, "iid":failure.iid})
        }).collect();
        json!({"did":state.device.did, "model":state.device.model, "name":state.device.name,
            "health":if state.online {"online"} else if state.error.is_some() {"offline"} else {"unknown"},
            "homeIncluded":state.device.bridged, "homeKitSupported":crate::mapping::maps_to_home(state), "specType":spec_type,
            "lastError":state.error, "lastSeen":probe.and_then(|p| p.last_seen).map(timestamp),
            "retryFailures":probe.map_or(0, |p| p.retry_failures),
            "nextRetryAt":probe.and_then(|p| p.next_retry_at).map(timestamp),
            "isProbing":probe.is_some_and(|p| p.active_probes > 0),
            "revision":state.revision, "readings":readings, "homeKitReadFailures":home_failures,
            "lanReadDiagnostics":lan,"offlineProbe":offline_probe,"recentCommands":history})
    }).collect();
    let mut report = json!({"reportVersion":1, "recordedAt":timestamp(now),
        "app":{"version":application.version,"build":application.build,"implementation":"rust"},
        "platform":std::env::consts::OS,"architecture":std::env::consts::ARCH,"osVersion":application.os_version,
        "language":if mijialan_core::localization::english(){"en"}else{"zh-Hans"},"demo":engine.is_demo(),
        "bridge":bridge.status,"paired":bridge.paired,"pairingStateKnown":bridge.pairing_state_known,
        "accessories":bridge.accessories,"keepsMacAwake":bridge.keeps_awake,
        "structureRevision":bridge.structure_revision,
        "homeKitStateNumber":bridge.state_number,"homeKitControls":bridge.controls,
        "homeKitPairingDiagnostics":pairing,
        "valuesRevision":states.iter().fold(0u64, |total, state| total.saturating_add(state.revision)),"devices":devices});
    if cfg!(target_os = "macos") {
        report["macOS"] = json!(application.os_version);
    }
    public_value(&report)
}

/// Create an atomic, private report; never overwrite an existing export or follow its symlink.
pub fn write_report(path: &Path, report: &Value) -> anyhow::Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut output = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut output, &public_value(report))?;
    output.write_all(b"\n")?;
    output.as_file().sync_all()?;
    output
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    Ok(path.to_owned())
}

pub fn suggested_name(now: SystemTime) -> String {
    format!(
        "MijiaLAN-Rust-Diagnostics-{}.json",
        DateTime::<Local>::from(now).format("%Y%m%d-%H%M%S%.3f")
    )
}

pub const UPLOAD_SCHEMA_VERSION: u64 = 2;
pub const MAX_UPLOAD_BYTES: usize = 64 * 1024;
pub const MAX_FEEDBACK_MESSAGE_CHARS: usize = 500;
pub const UPLOAD_COOLDOWN: Duration = Duration::from_secs(60);
pub const ENDPOINT_ENV_KEY: &str = "MIJIALAN_DIAGNOSTICS_ENDPOINT";
pub const DEFAULT_UPLOAD_ENDPOINT: &str = "https://diagnostics.ipocket.xyz/api/v1/diagnostics";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FeedbackCategory {
    Pairing,
    Offline,
    Control,
    Status,
    Other,
}

impl FeedbackCategory {
    pub const ALL: [Self; 5] = [
        Self::Pairing,
        Self::Offline,
        Self::Control,
        Self::Status,
        Self::Other,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pairing => "pairing",
            Self::Offline => "offline",
            Self::Control => "control",
            Self::Status => "status",
            Self::Other => "other",
        }
    }

    pub const fn zh_label(self) -> &'static str {
        match self {
            Self::Pairing => "家庭配对",
            Self::Offline => "设备离线",
            Self::Control => "控制无响应",
            Self::Status => "状态显示异常",
            Self::Other => "其他",
        }
    }

    pub const fn en_label(self) -> &'static str {
        match self {
            Self::Pairing => "Home Pairing",
            Self::Offline => "Device Offline",
            Self::Control => "Control Failed",
            Self::Status => "Status Display",
            Self::Other => "Other",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticFeedback {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<FeedbackCategory>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

impl DiagnosticFeedback {
    pub fn sanitized(&self) -> Self {
        Self {
            category: self.category,
            message: sanitize_feedback_message(&self.message),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.category.is_none() && self.message.trim().is_empty()
    }
}

pub fn sanitize_feedback_message(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len().min(2048));
    let mut chars = raw.chars().take(2048).peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                }
                normalized.push('\n');
            }
            '\n' => normalized.push('\n'),
            '\t' => normalized.push(' '),
            c if c.is_control() => {}
            c => normalized.push(c),
        }
    }

    static DIRECT_PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    let direct_patterns = DIRECT_PATTERNS.get_or_init(|| {
        [
            r"(?i)x-hm://[0-9a-z]+",
            r"(?i)(?-u:\b)[0-9a-f]{32,}(?-u:\b)",
            r"(?i)(?-u:\b)(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}(?-u:\b)",
            r"(?i)[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}",
        ]
        .into_iter()
        .map(|p| Regex::new(p).expect("feedback direct redaction regex"))
        .collect()
    });

    static BOUNDED_NUMERIC_PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    let bounded_patterns = BOUNDED_NUMERIC_PATTERNS.get_or_init(|| {
        [
            r"(?P<pre>^|[^0-9])(?:[0-9]{1,3}\.){3}[0-9]{1,3}(?P<post>$|[^0-9])",
            r"(?P<pre>^|[^0-9])[0-9]{3}-[0-9]{2}-[0-9]{3}(?P<post>$|[^0-9])",
            r"(?P<pre>^|[^0-9])1[3-9][0-9][\s-][0-9]{4}[\s-][0-9]{4}(?P<post>$|[^0-9])",
        ]
        .into_iter()
        .map(|p| Regex::new(p).expect("feedback bounded redaction regex"))
        .collect()
    });

    static LONG_DIGITS: OnceLock<Regex> = OnceLock::new();
    let long_digits = LONG_DIGITS.get_or_init(|| Regex::new(r"[0-9]{8,}").unwrap());

    static EXCESS_NEWLINES: OnceLock<Regex> = OnceLock::new();
    let excess_newlines = EXCESS_NEWLINES.get_or_init(|| Regex::new(r"\n{3,}").unwrap());

    let mut cleaned = normalized;
    for pattern in direct_patterns {
        cleaned = pattern.replace_all(&cleaned, "[redacted]").into_owned();
    }
    for pattern in bounded_patterns {
        for _ in 0..8 {
            let next = pattern
                .replace_all(&cleaned, "${pre}[redacted]${post}")
                .into_owned();
            if next == cleaned {
                break;
            }
            cleaned = next;
        }
    }
    cleaned = redact(&cleaned);
    cleaned = long_digits.replace_all(&cleaned, "[redacted]").into_owned();
    cleaned = excess_newlines.replace_all(&cleaned, "\n\n").into_owned();
    truncate_chars(cleaned.trim(), MAX_FEEDBACK_MESSAGE_CHARS)
        .trim()
        .to_owned()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadPlatform {
    Macos,
    Windows,
    Linux,
    Nas,
}

impl UploadPlatform {
    pub const fn current_desktop() -> Self {
        if cfg!(target_os = "macos") {
            Self::Macos
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Nas => "nas",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadReceipt {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retention_days: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadError {
    DemoMode,
    InvalidPayload,
    InsecureEndpoint,
    PayloadTooLarge,
    RateLimited(Option<u64>),
    Rejected {
        status: u16,
        message: Option<String>,
    },
    InvalidResponse,
    Network(String),
}

impl fmt::Display for UploadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let english = mijialan_core::localization::english();
        match self {
            Self::DemoMode => f.write_str(if english {
                "Online diagnostic reports are disabled in demo mode."
            } else {
                "演示模式不发送在线诊断报告"
            }),
            Self::InvalidPayload => f.write_str(if english {
                "Could not build the diagnostic report."
            } else {
                "无法生成诊断报告"
            }),
            Self::InsecureEndpoint => f.write_str(if english {
                "The diagnostics endpoint must use HTTPS."
            } else {
                "诊断服务地址必须使用 HTTPS"
            }),
            Self::PayloadTooLarge => f.write_str(if english {
                "The diagnostic report is too large to send directly. Please export it as a file instead."
            } else {
                "诊断报告体积过大，请改用导出文件"
            }),
            Self::RateLimited(Some(seconds)) if *seconds > 0 => {
                if english {
                    write!(
                        f,
                        "Too many reports sent recently. Please try again in {seconds} s."
                    )
                } else {
                    write!(f, "发送过于频繁，请 {seconds} 秒后再试")
                }
            }
            Self::RateLimited(_) => f.write_str(if english {
                "Too many reports sent recently. Please try again later."
            } else {
                "发送过于频繁，请稍后再试"
            }),
            Self::Rejected {
                status,
                message: Some(message),
            } if !message.is_empty() => {
                if english {
                    write!(f, "Server rejected the report ({status}): {message}")
                } else {
                    write!(f, "服务暂时拒绝接收（{status}）：{message}")
                }
            }
            Self::Rejected { status, .. } => {
                if english {
                    write!(f, "Server returned HTTP {status}.")
                } else {
                    write!(f, "服务返回错误（HTTP {status}）")
                }
            }
            Self::InvalidResponse => f.write_str(if english {
                "Received an unexpected response from the diagnostics service."
            } else {
                "诊断服务返回了无法识别的响应"
            }),
            Self::Network(reason) => {
                if english {
                    write!(f, "Network error: {reason}")
                } else {
                    write!(f, "网络错误：{reason}")
                }
            }
        }
    }
}

impl std::error::Error for UploadError {}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn sanitize_model(raw: &str) -> String {
    let valid = !raw.is_empty()
        && raw.len() <= 96
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if valid {
        raw.to_owned()
    } else {
        "unknown.model".into()
    }
}

fn reading_value_kind(value: Option<&Value>) -> &'static str {
    match value {
        None => "none",
        Some(Value::Bool(_)) => "bool",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
        Some(Value::Null) => "null",
    }
}

fn extract_numeric_version(text: &str) -> Option<String> {
    static VERSION_RE: OnceLock<Regex> = OnceLock::new();
    let re =
        VERSION_RE.get_or_init(|| Regex::new(r"\b([0-9]{1,5}(?:\.[0-9]{1,6}){1,3})\b").unwrap());
    re.captures(text).map(|cap| cap[1].to_owned())
}

/// Extracts a coarse numeric OS version matching `^[0-9]{1,5}(?:\.[0-9]{1,6}){1,3}$`,
/// stripping build identifiers, kernel suffixes, and hostnames.
pub fn coarse_os_version(hint: &str) -> String {
    if let Some(version) = extract_numeric_version(hint) {
        return version;
    }
    #[cfg(target_os = "macos")]
    if let Ok(plist) = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist")
        && let Some((_, tail)) = plist.split_once("<key>ProductVersion</key>")
        && let Some(version) = extract_numeric_version(tail)
    {
        return version;
    }
    #[cfg(target_os = "linux")]
    if let Ok(release) = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        && let Some(version) = extract_numeric_version(&release)
    {
        return version;
    }
    "0.0".into()
}

/// Builds the zero-privacy `schema: 2` upload payload:
/// strips custom device/room names, live sensor/control values, activity timestamps,
/// local port numbers, OS build/language fingerprints, and real Xiaomi device IDs (`did`).
pub fn upload_report(
    engine: &Engine,
    home: &crate::HomeKit,
    application: &ApplicationInfo,
    platform: UploadPlatform,
) -> Value {
    upload_report_with_feedback(engine, home, application, platform, None)
}

pub fn upload_report_with_feedback(
    engine: &Engine,
    home: &crate::HomeKit,
    application: &ApplicationInfo,
    platform: UploadPlatform,
    feedback: Option<&DiagnosticFeedback>,
) -> Value {
    let states = engine.states();
    let probes = engine.probe_diagnostics();
    let bridge = home.diagnostic_snapshot(&states);
    let mut failures_by_did = BTreeMap::<&str, Vec<&ReadFailure>>::new();
    for failure in &bridge.read_failures {
        failures_by_did
            .entry(&failure.device_id)
            .or_default()
            .push(failure);
    }

    struct Annotated<'a> {
        state: &'a mijialan_core::DeviceState,
        model: String,
        spec_type: Option<String>,
        has_spec: bool,
    }

    let mut annotated: Vec<_> = states
        .iter()
        .map(|state| {
            let document = mijialan_core::Specification::bundled(&state.device.model)
                .map(str::to_owned)
                .or_else(|| engine.store.cached_spec(&state.device.model));
            let spec_type = document
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .and_then(|value| {
                    value["type"]
                        .as_str()
                        .map(|t| truncate_chars(&redact(t), 200))
                })
                .filter(|t| !t.trim().is_empty());
            let has_spec = !state.spec.kind.is_empty()
                || !state.spec.properties.is_empty()
                || !state.spec.actions.is_empty();
            Annotated {
                state,
                model: sanitize_model(&state.device.model),
                spec_type,
                has_spec,
            }
        })
        .collect();

    annotated.sort_by(|a, b| {
        (
            !a.has_spec,
            a.model.as_str(),
            a.spec_type.as_deref().unwrap_or(""),
            a.state.device.did.as_str(),
        )
            .cmp(&(
                !b.has_spec,
                b.model.as_str(),
                b.spec_type.as_deref().unwrap_or(""),
                b.state.device.did.as_str(),
            ))
    });

    let mut devices = Vec::new();
    let mut without_specs = Vec::new();
    let mut next_ordinal = 1usize;

    for entry in annotated {
        if entry.has_spec && devices.len() >= 200 {
            continue;
        }
        if !entry.has_spec && without_specs.len() >= 200 {
            continue;
        }
        let anon_id = format!("device-{next_ordinal}");
        next_ordinal += 1;

        if !entry.has_spec {
            let mut item = Map::new();
            item.insert("id".into(), json!(anon_id));
            item.insert("model".into(), json!(entry.model));
            if let Some(spec_type) = entry.spec_type {
                item.insert("specType".into(), json!(spec_type));
            }
            without_specs.push(Value::Object(item));
            continue;
        }

        let state = entry.state;
        let probe = probes.get(&state.device.did);
        let readings: Vec<Value> = state
            .spec
            .properties
            .iter()
            .filter(|p| p.readable && !sensitive(&p.name))
            .take(120)
            .map(|property| {
                let key = property.key();
                let value = state.values.get(&key);
                let error = state.errors.get(&key);
                let code = if let Some(err) = error {
                    err.strip_prefix("设备返回 ")
                        .and_then(|code| code.parse::<i64>().ok())
                } else {
                    value.map(|_| 0i64)
                };
                let mut reading = Map::new();
                reading.insert(
                    "id".into(),
                    json!(truncate_chars(
                        &format!("p:{}:{}", property.siid, property.piid),
                        64
                    )),
                );
                reading.insert(
                    "name".into(),
                    json!(truncate_chars(&redact(property.english_label()), 128)),
                );
                reading.insert("valueKind".into(), json!(reading_value_kind(value)));
                if let Some(code) = code.filter(|c| (-1_000_000..=1_000_000).contains(c)) {
                    reading.insert("code".into(), json!(code));
                }
                if let Some(err) = error {
                    let clean = truncate_chars(&redact(err), 512);
                    if !clean.is_empty() {
                        reading.insert("error".into(), json!(clean));
                    }
                }
                Value::Object(reading)
            })
            .collect();

        let home_failures: Vec<Value> = failures_by_did
            .get(state.device.did.as_str())
            .into_iter()
            .flatten()
            .take(60)
            .map(|failure| {
                let service = if failure.service.trim().is_empty() {
                    "unknown".into()
                } else {
                    truncate_chars(&redact(&failure.service), 64)
                };
                let characteristic = if failure.characteristic.trim().is_empty() {
                    "unknown".into()
                } else {
                    truncate_chars(&redact(&failure.characteristic), 64)
                };
                let source = if failure.source.trim().is_empty() {
                    "unknown".into()
                } else {
                    truncate_chars(&redact(&failure.source), 128)
                };
                json!({
                    "service": service,
                    "characteristic": characteristic,
                    "source": source,
                    "status": failure.status.clamp(-1_000_000, 1_000_000),
                })
            })
            .collect();

        let health = if state.online {
            "online"
        } else if state.error.is_some() {
            "offline"
        } else {
            "unknown"
        };

        let mut row = Map::new();
        row.insert("id".into(), json!(anon_id));
        row.insert("model".into(), json!(entry.model));
        row.insert("health".into(), json!(health));
        row.insert("homeIncluded".into(), json!(state.device.bridged));
        row.insert(
            "homeKitSupported".into(),
            json!(crate::mapping::maps_to_home(state)),
        );
        if let Some(spec_type) = entry.spec_type {
            row.insert("specType".into(), json!(spec_type));
        }
        if let Some(last_error) = state
            .error
            .as_deref()
            .map(|e| truncate_chars(&redact(e), 512))
            .filter(|e| !e.is_empty())
        {
            row.insert("lastError".into(), json!(last_error));
        }
        if let Some(probe) = probe {
            row.insert(
                "retryFailures".into(),
                json!(probe.retry_failures.min(1_000_000)),
            );
            row.insert("isProbing".into(), json!(probe.active_probes > 0));
        }
        row.insert("readings".into(), Value::Array(readings));
        row.insert("homeKitReadFailures".into(), Value::Array(home_failures));
        devices.push(Value::Object(row));
    }

    let bridge_status = {
        let cleaned = truncate_chars(&redact(&bridge.status), 160);
        if cleaned.trim().is_empty() {
            "stopped".into()
        } else {
            cleaned
        }
    };

    let mut root = Map::new();
    root.insert("schema".into(), json!(UPLOAD_SCHEMA_VERSION));
    if platform != UploadPlatform::Macos {
        root.insert("platform".into(), json!(platform.as_str()));
    }
    root.insert(
        "app".into(),
        json!({
            "version": truncate_chars(&redact(&application.version), 32),
            "build": truncate_chars(&redact(&application.build), 32),
        }),
    );
    root.insert(
        "macOS".into(),
        json!(coarse_os_version(&application.os_version)),
    );
    root.insert("bridge".into(), json!(bridge_status));
    root.insert("accessories".into(), json!(bridge.accessories.min(500)));
    root.insert("paired".into(), json!(bridge.paired));
    root.insert("keepsMacAwake".into(), json!(bridge.keeps_awake));
    root.insert("devices".into(), Value::Array(devices));
    root.insert("devicesWithoutSpecs".into(), Value::Array(without_specs));
    if let Some(feedback) = feedback {
        let clean = feedback.sanitized();
        let mut fb = Map::new();
        if let Some(category) = clean.category {
            fb.insert("category".into(), json!(category.as_str()));
        }
        if !clean.message.is_empty() {
            fb.insert("message".into(), json!(clean.message));
        }
        if !fb.is_empty() {
            root.insert("feedback".into(), Value::Object(fb));
        }
    }
    Value::Object(root)
}

pub fn validate_upload_endpoint(url: &Url) -> Result<(), UploadError> {
    let scheme = url.scheme();
    let Some(host) = url.host_str().filter(|h| !h.is_empty()) else {
        return Err(UploadError::InsecureEndpoint);
    };
    if scheme == "https" {
        return Ok(());
    }
    if scheme == "http"
        && (host == "127.0.0.1"
            || host.eq_ignore_ascii_case("localhost")
            || host == "::1"
            || host == "[::1]")
    {
        return Ok(());
    }
    Err(UploadError::InsecureEndpoint)
}

pub fn resolved_upload_endpoint() -> Result<Url, UploadError> {
    let raw = std::env::var(ENDPOINT_ENV_KEY)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    let text = raw.as_deref().unwrap_or(DEFAULT_UPLOAD_ENDPOINT);
    let url = Url::parse(text).map_err(|_| UploadError::InsecureEndpoint)?;
    validate_upload_endpoint(&url)?;
    Ok(url)
}

/// Posts a zero-privacy `schema: 2` JSON payload using an ephemeral, cookie-free HTTP client
/// with fixed non-identifying headers (`User-Agent: MijiaLAN`, `Accept-Language: en`).
pub fn send_upload_payload(payload: &[u8], endpoint: &Url) -> Result<UploadReceipt, UploadError> {
    validate_upload_endpoint(endpoint)?;
    if payload.len() > MAX_UPLOAD_BYTES {
        return Err(UploadError::PayloadTooLarge);
    }
    let is_loopback = matches!(
        endpoint.host_str(),
        Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
    );
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none());
    if is_loopback {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|e| UploadError::Network(redact(&e.without_url().to_string())))?;

    let response = client
        .post(endpoint.clone())
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Accept", "application/json")
        .header("User-Agent", "MijiaLAN")
        .header("Accept-Language", "en")
        .body(payload.to_vec())
        .send()
        .map_err(|e| UploadError::Network(redact(&e.without_url().to_string())))?;

    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("Retry-After")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    let body = response
        .bytes()
        .map_err(|e| UploadError::Network(redact(&e.without_url().to_string())))?;

    match status {
        200 | 201 => {
            let value: Value =
                serde_json::from_slice(&body).map_err(|_| UploadError::InvalidResponse)?;
            let code = value["code"]
                .as_str()
                .map(str::trim)
                .filter(|c| !c.is_empty() && c.len() <= 32)
                .ok_or(UploadError::InvalidResponse)?
                .to_owned();
            Ok(UploadReceipt {
                code,
                expires_at: value["expiresAt"].as_str().map(str::to_owned),
                retention_days: value["retentionDays"]
                    .as_u64()
                    .and_then(|d| u32::try_from(d).ok()),
            })
        }
        413 => Err(UploadError::PayloadTooLarge),
        429 => Err(UploadError::RateLimited(retry_after)),
        _ => {
            let message = serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|v| v["error"].as_str().map(|s| truncate_chars(&redact(s), 200)));
            Err(UploadError::Rejected { status, message })
        }
    }
}

pub fn upload(
    engine: &Engine,
    home: &crate::HomeKit,
    application: &ApplicationInfo,
    platform: UploadPlatform,
    endpoint: Option<&Url>,
) -> Result<UploadReceipt, UploadError> {
    upload_with_feedback(engine, home, application, platform, None, endpoint)
}

pub fn upload_with_feedback(
    engine: &Engine,
    home: &crate::HomeKit,
    application: &ApplicationInfo,
    platform: UploadPlatform,
    feedback: Option<&DiagnosticFeedback>,
    endpoint: Option<&Url>,
) -> Result<UploadReceipt, UploadError> {
    if engine.is_demo() {
        return Err(UploadError::DemoMode);
    }
    let clean_feedback = match feedback {
        Some(fb) => {
            let clean = fb.sanitized();
            if clean.is_empty() {
                return Err(UploadError::InvalidPayload);
            }
            Some(clean)
        }
        None => None,
    };
    let target = match endpoint {
        Some(url) => {
            validate_upload_endpoint(url)?;
            url.clone()
        }
        None => resolved_upload_endpoint()?,
    };
    engine.refresh_all();
    let report =
        upload_report_with_feedback(engine, home, application, platform, clean_feedback.as_ref());
    let payload = serde_json::to_vec(&report).map_err(|_| UploadError::InvalidPayload)?;
    send_upload_payload(&payload, &target)
}
