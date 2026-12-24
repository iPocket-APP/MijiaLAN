//! Shareable support reports built from an explicit allow-list, never from device/config serialization.
use chrono::{DateTime, Local, SecondsFormat, Utc};
use mijialan_core::{
    Engine,
    engine::{LocalIpv4Interface, active_ipv4_interfaces},
};
use regex::{Captures, Regex};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    io::Write,
    net::Ipv6Addr,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, SystemTime},
};

mod followup;
pub use followup::*;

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
    pub controller_count: Option<usize>,
    pub recent_tcp_connections: usize,
    pub failed_requests: usize,
    pub published_services: BTreeMap<String, Vec<crate::mapping::PublishedServiceSummary>>,
    pub omitted_services: BTreeMap<String, usize>,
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
pub const MAX_UPLOAD_BYTES: usize = 256 * 1024;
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

    pub const fn placeholder(category: Option<Self>, english: bool) -> &'static str {
        match (category, english) {
            (Some(Self::Pairing), false) => {
                "可选：iPhone「家庭」扫码后提示什么（如找不到配件/无法添加）？家里有 HomePod 或 Apple TV 吗？\n请勿填写密码、手机号等个人信息。"
            }
            (Some(Self::Pairing), true) => {
                "Optional: What did Home show after scanning (e.g. accessory not found / unable to add)? Do you have a HomePod or Apple TV?\nDo not include passwords, phone numbers, or personal info."
            }
            (Some(Self::Offline), false) => {
                "可选：哪类设备显示离线？它在手机「米家」里能正常控制吗？电脑和设备连在同一个路由器下吗？\n请勿填写密码、手机号等个人信息。"
            }
            (Some(Self::Offline), true) => {
                "Optional: Which device is offline? Does it work in the Xiaomi Home app, and is this computer on the same router?\nDo not include passwords, phone numbers, or personal info."
            }
            (Some(Self::Control), false) => {
                "可选：在桌面面板还是苹果「家庭」里操作哪个开关/滑块没有反应？\n请勿填写密码、手机号等个人信息。"
            }
            (Some(Self::Control), true) => {
                "Optional: Which control failed to respond, and was it in the desktop panel or Apple Home?\nDo not include passwords, phone numbers, or personal info."
            }
            (Some(Self::Status), false) => {
                "可选：哪项状态或挡位与设备实际情况不一致（例如已关闭仍显示开启、在「家庭」显示感叹号）？\n请勿填写密码、手机号等个人信息。"
            }
            (Some(Self::Status), true) => {
                "Optional: Which state or reading differs from the real device (e.g. shows On while off, or has an alert in Home)?\nDo not include passwords, phone numbers, or personal info."
            }
            (Some(Self::Other), false) => {
                "可选：请简要描述遇到的问题或复现步骤。\n请勿填写密码、手机号等个人信息。"
            }
            (Some(Self::Other), true) => {
                "Optional: Briefly describe the issue or steps to reproduce.\nDo not include passwords, phone numbers, or personal info."
            }
            (None, false) => {
                "例如：哪台设备在「家庭」里显示感叹号，或扫码配对时提示什么。\n请勿填写密码、手机号等个人信息。"
            }
            (None, true) => {
                "e.g. Which accessory shows an alert in Home, or what message appeared during pairing.\nPlease do not include passwords, phone numbers, or personal info."
            }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadError {
    DemoMode,
    InvalidPayload,
    InvalidParentCode,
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
            Self::InvalidParentCode => f.write_str(if english {
                "Invalid parent diagnostic code format (expected MJ-XXXX-XXXX)."
            } else {
                "关联诊断码格式不正确（应为 MJ-XXXX-XXXX）"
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

fn is_safe_enum_token(text: &str, allow_colon: bool) -> bool {
    let limit = if allow_colon { 80 } else { 48 };
    !text.is_empty()
        && text.len() <= limit
        && text.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'-' | b'.' | b'_')
                || (allow_colon && b == b':')
        })
}

fn sanitize_command_error_code(raw: &str) -> Option<String> {
    let scrubbed = sanitize_feedback_message(raw).replace('\n', " ");
    let trimmed = truncate_chars(scrubbed.trim(), 128);
    (!trimmed.is_empty()).then_some(trimmed)
}

fn build_upload_and_baseline(
    engine: &Engine,
    home: &crate::HomeKit,
    application: &ApplicationInfo,
    platform: UploadPlatform,
    feedback: Option<&DiagnosticFeedback>,
    follow_up: Option<&FollowUpContext>,
    interfaces_override: Option<&[LocalIpv4Interface]>,
) -> (Value, BaselineSnapshot) {
    let states = engine.states();
    let config = engine.store.config();
    let probes = engine.probe_diagnostics();
    let commands = engine.command_diagnostics();
    let discovery = engine.discovery_diagnostics();
    let bridge = home.diagnostic_snapshot(&states);
    let pairing = home.pairing_diagnostics(false);
    let mut failures_by_did = BTreeMap::<&str, Vec<&ReadFailure>>::new();
    for failure in &bridge.read_failures {
        failures_by_did
            .entry(&failure.device_id)
            .or_default()
            .push(failure);
    }

    let owned_interfaces = if interfaces_override.is_none() && !engine.is_demo() {
        Some(active_ipv4_interfaces())
    } else {
        None
    };
    let resolved_interfaces = interfaces_override.or(owned_interfaces.as_deref());
    let all_devices: Vec<mijialan_core::Device> = states.iter().map(|s| s.device.clone()).collect();
    let network_summary =
        resolved_interfaces.map(|ifaces| evaluate_network_environment(&all_devices, ifaces));

    struct Annotated<'a> {
        state: &'a mijialan_core::DeviceState,
        model: String,
        spec_type: Option<String>,
        has_spec: bool,
    }

    let mut annotated: Vec<_> = states
        .iter()
        .map(|state| {
            let cached_type = (!state.spec.spec_type.is_empty())
                .then(|| truncate_chars(&redact(&state.spec.spec_type), 200));
            let spec_type = cached_type
                .or_else(|| {
                    config
                        .device_meta
                        .get(&state.device.did)
                        .and_then(|m| m.spec_type.as_deref())
                        .map(|t| truncate_chars(&redact(t), 200))
                })
                .or_else(|| {
                    mijialan_core::Specification::bundled(&state.device.model)
                        .map(str::to_owned)
                        .or_else(|| engine.store.cached_spec(&state.device.model))
                        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                        .and_then(|value| {
                            value["type"]
                                .as_str()
                                .map(|t| truncate_chars(&redact(t), 200))
                        })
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

    let discovery_matches = discovery.as_ref().and_then(|d| d.matched_dids.as_ref());
    let address_changes = discovery.as_ref().map(|d| &d.changed_dids);

    let mut devices = Vec::new();
    let mut without_specs = Vec::new();
    let mut global_findings = Vec::new();
    let mut global_finding_seen = BTreeSet::new();
    let mut push_global_finding = |code: &str| {
        if is_safe_enum_token(code, true)
            && global_findings.len() < 32
            && global_finding_seen.insert(code.to_owned())
        {
            global_findings.push(code.to_owned());
        }
    };

    let has_offline_or_missing = annotated.iter().any(|e| !e.has_spec || !e.state.online);
    let has_non_token_offline = annotated
        .iter()
        .any(|e| e.has_spec && !e.state.online && !engine.is_token_rejected(&e.state.device.did));
    if let Some(net) = &network_summary {
        if net.ipv4_interfaces == 0 && !annotated.is_empty() {
            push_global_finding("noLocalIPv4Interface");
        }
        if net.utun_active && has_offline_or_missing {
            push_global_finding("vpnTunnelActive");
        }
    }
    if has_non_token_offline
        && let Some(disc) = &discovery
        && (disc.outcome == "failed"
            || (disc.outcome == "completed" && disc.responding_count == Some(0)))
    {
        push_global_finding("lanDiscoveryBlocked");
    }
    if let Some(stage) = pairing.attempt_stage {
        push_global_finding(&format!("homeKitPairingAttempt:{stage}"));
    }
    if let Some(home_result) = pairing
        .setup_attempt
        .as_ref()
        .and_then(|attempt| attempt.home_result)
    {
        push_global_finding(&format!(
            "homeKitPairingHomeResult:{}",
            home_result.as_str()
        ));
    }

    let mut offline_count = 0usize;
    let mut offline_models = BTreeSet::new();
    let mut token_rejected_models = BTreeSet::new();
    let mut protocol_error_models = BTreeSet::new();
    let mut missing_spec_models = BTreeSet::new();

    let mut next_ordinal = 1usize;

    for entry in &annotated {
        if entry.has_spec && devices.len() >= 200 {
            continue;
        }
        if !entry.has_spec && without_specs.len() >= 200 {
            continue;
        }
        let anon_id = format!("device-{next_ordinal}");
        next_ordinal += 1;
        let state = entry.state;
        let did = state.device.did.as_str();
        let meta = config.device_meta.get(did);
        let probe = probes.get(did);
        let subnet_rel = network_summary
            .as_ref()
            .and_then(|net| net.subnet_by_did.get(did).copied());

        if !entry.has_spec {
            missing_spec_models.insert(entry.model.clone());
            let mut item = Map::new();
            item.insert("id".into(), json!(anon_id));
            item.insert("model".into(), json!(entry.model));
            if let Some(spec_type) = &entry.spec_type {
                item.insert("specType".into(), json!(spec_type));
            }
            if let Some(pid) = meta.and_then(|m| m.cloud_pid).filter(|p| *p <= 65535) {
                item.insert("cloudPid".into(), json!(pid));
            }
            if let Some(via) = meta
                .and_then(|m| m.added_via.as_deref())
                .filter(|v| matches!(*v, "cloud" | "manual"))
            {
                item.insert("addedVia".into(), json!(via));
            }
            if let Some(matches) = discovery_matches {
                item.insert("discoveryMatched".into(), json!(matches.contains(did)));
            }
            if let Some(fail) = probe
                .and_then(|p| p.probe_failure)
                .filter(|k| is_safe_enum_token(k, false))
            {
                item.insert("probeFailure".into(), json!(fail));
            }
            if let Some(rel) = subnet_rel {
                item.insert("subnetRelation".into(), json!(rel.as_str()));
            }
            without_specs.push(Value::Object(item));
            continue;
        }

        let token_rejected = engine.is_token_rejected(did);
        if !state.online {
            offline_count += 1;
            offline_models.insert(entry.model.clone());
            if token_rejected {
                token_rejected_models.insert(entry.model.clone());
            }
        }

        let readable_props: Vec<&mijialan_core::Property> = state
            .spec
            .properties
            .iter()
            .filter(|p| p.readable && !sensitive(&p.name))
            .collect();
        let readable_count = readable_props.len();
        let mut unread_count = 0usize;
        let mut has_any_valid_reading = false;
        let mut has_negative_code = false;
        let mut has_ack_timeout = false;
        let mut has_validation_failure = false;

        let mut readings = Vec::new();
        for property in &readable_props {
            let key = property.key();
            let value = state.values.get(&key);
            let error = state.errors.get(&key);
            let validation_reason = probe.and_then(|p| p.validation_failures.get(&key).copied());
            let code = probe
                .and_then(|p| p.reading_codes.get(&key).copied())
                .or_else(|| {
                    error.and_then(|err| {
                        err.strip_prefix("设备返回 ")
                            .and_then(|c| c.parse::<i64>().ok())
                    })
                })
                .or_else(|| value.map(|_| 0i64));
            if value.is_some() && error.is_none() && validation_reason.is_none() {
                has_any_valid_reading = true;
            }
            if code.is_some_and(|c| c < 0) {
                has_negative_code = true;
            }
            if code == Some(-9999) && value.is_none() {
                has_ack_timeout = true;
            }
            if validation_reason.is_some() {
                has_validation_failure = true;
            }
            let is_blank =
                value.is_none() && code.is_none() && error.is_none() && validation_reason.is_none();
            if is_blank {
                unread_count += 1;
                if !state.online {
                    // Fold unread blank slots on offline devices to preserve payload budget.
                    continue;
                }
            }
            if readings.len() >= 120 {
                continue;
            }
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
            if let Some(reason) = validation_reason {
                reading.insert("validationReason".into(), json!(reason.as_str()));
            }
            readings.push(Value::Object(reading));
        }

        let device_failures = failures_by_did.get(did).map(Vec::as_slice).unwrap_or(&[]);
        let mut folded_offline_failures = 0usize;
        let home_failures: Vec<Value> = device_failures
            .iter()
            .filter(|f| {
                if !state.online && f.status == -70402 {
                    folded_offline_failures += 1;
                    false
                } else {
                    true
                }
            })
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

        if (state.online && !device_failures.is_empty())
            || (readable_count > 0 && !has_any_valid_reading && has_negative_code)
        {
            protocol_error_models.insert(entry.model.clone());
        }

        let mut device_findings = Vec::new();
        let mut device_finding_seen = BTreeSet::new();
        let mut add_finding = |code: &str| {
            if is_safe_enum_token(code, true)
                && device_findings.len() < 16
                && device_finding_seen.insert(code.to_owned())
            {
                device_findings.push(code.to_owned());
            }
            push_global_finding(code);
        };
        if engine.is_unsupported_bluetooth_mesh(did) {
            add_finding("bluetoothMeshUnsupported");
        }
        if !state.online
            && probe.and_then(|p| p.last_seen).is_none()
            && meta.and_then(|m| m.cloud_online) == Some(false)
        {
            add_finding("importedOfflineInCloud");
        }
        if !state.online && subnet_rel == Some(SubnetRelation::DifferentSubnet) {
            add_finding("deviceOnDifferentSubnet");
        }
        let active_backoff = probe
            .and_then(|p| p.lan.as_ref())
            .is_some_and(|lan| lan.read_backoff_seconds > 0);
        if has_ack_timeout || active_backoff {
            add_finding("propertyAckTimeout");
        }
        if has_validation_failure {
            add_finding("deviceReadingValidationFailed");
        }
        if address_changes.is_some_and(|changed| changed.contains(did)) {
            add_finding("deviceFoundAtDifferentAddress");
        }
        if !state.online
            && let Some(fail) = probe.and_then(|p| p.probe_failure)
        {
            match fail {
                "helloWithoutEncryptedReply" => {
                    add_finding("deviceHelloAnsweredWithoutAuthenticatedReply");
                }
                "checksumMismatch" => add_finding("deviceReplyFailedAuthentication"),
                "invalidToken" => add_finding("deviceTokenInvalidFormat"),
                "timeout" | "hostUnreachable"
                    if discovery_matches.is_some_and(|m| !m.contains(did)) =>
                {
                    add_finding("deviceSilentOnUnicastAndDiscovery");
                }
                _ => {}
            }
        }
        if let Some(services) = bridge.published_services.get(did)
            && !services.is_empty()
            && !services.iter().any(|s| s.primary)
        {
            add_finding("noPrimaryHomeService");
        }

        let health = if state.online {
            "online"
        } else if token_rejected {
            "tokenRejected"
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
        row.insert("readableCount".into(), json!(readable_count.min(1000)));
        row.insert("unreadCount".into(), json!(unread_count.min(1000)));
        if folded_offline_failures > 0 {
            row.insert(
                "offlineReadFailureCount".into(),
                json!(folded_offline_failures.min(1000)),
            );
        }
        if let Some(spec_type) = &entry.spec_type {
            row.insert("specType".into(), json!(spec_type));
        }

        let mut proto = Map::new();
        proto.insert(
            "specAccess".into(),
            json!(state.spec.diagnostic_spec_access(&state.device.model)),
        );
        if let Some(pid) = meta.and_then(|m| m.cloud_pid).filter(|p| *p <= 65535) {
            proto.insert("cloudPid".into(), json!(pid));
        }
        if let Some(via) = meta
            .and_then(|m| m.added_via.as_deref())
            .filter(|v| matches!(*v, "cloud" | "manual"))
        {
            proto.insert("addedVia".into(), json!(via));
        }
        row.insert("protocol".into(), Value::Object(proto));

        if !device_findings.is_empty() {
            row.insert("findings".into(), json!(device_findings));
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

        let mut lan_dict = Map::new();
        if let Some(probe) = probe {
            if let Some(method) = probe
                .read_method
                .filter(|m| matches!(*m, "get_properties" | "legacyMiio"))
            {
                lan_dict.insert("readMethod".into(), json!(method));
            }
            if let Some(fw) = probe
                .firmware
                .as_deref()
                .or_else(|| probe.lan.as_ref().and_then(|l| l.firmware.as_deref()))
            {
                let clean_fw = truncate_chars(redact(fw).trim(), 64);
                if !clean_fw.is_empty() {
                    lan_dict.insert("firmware".into(), json!(clean_fw));
                }
            }
            if let Some(fail) = probe.probe_failure.filter(|k| is_safe_enum_token(k, false)) {
                lan_dict.insert("probeFailure".into(), json!(fail));
            }
            if let Some(lan) = &probe.lan {
                lan_dict.insert("reads".into(), json!(lan.reads.min(10_000_000)));
                lan_dict.insert("failures".into(), json!(lan.failures.min(10_000_000)));
                lan_dict.insert("timeouts".into(), json!(lan.timeouts.min(10_000_000)));
                lan_dict.insert("batchLimit".into(), json!(lan.batch_limit.clamp(1, 64)));
                lan_dict.insert(
                    "suppressedProperties".into(),
                    json!(lan.suppressed_properties.min(500)),
                );
                lan_dict.insert(
                    "backoffSeconds".into(),
                    json!(lan.read_backoff_seconds.min(86_400)),
                );
            }
        }
        if let Some(matches) = discovery_matches {
            lan_dict.insert("discoveryMatched".into(), json!(matches.contains(did)));
        }
        if let Some(rel) = subnet_rel {
            lan_dict.insert("subnetRelation".into(), json!(rel.as_str()));
        }
        if !lan_dict.is_empty() {
            row.insert("lan".into(), Value::Object(lan_dict));
        }

        if let Some(services) = bridge.published_services.get(did) {
            let svc_rows: Vec<Value> = services
                .iter()
                .take(100)
                .map(|svc| {
                    let clean_type = truncate_chars(redact(&svc.service_type).trim(), 48);
                    let sources: Vec<String> = svc
                        .sources
                        .iter()
                        .map(|s| truncate_chars(redact(s).trim(), 96))
                        .filter(|s| !s.is_empty())
                        .take(32)
                        .collect();
                    json!({
                        "type": if clean_type.is_empty() { "Service" } else { clean_type.as_str() },
                        "primary": svc.primary,
                        "sources": sources,
                    })
                })
                .collect();
            let mut home_dict = Map::new();
            home_dict.insert("services".into(), Value::Array(svc_rows));
            if let Some(excluded) = config
                .homekit_excluded_services
                .get(did)
                .map(BTreeSet::len)
                .filter(|&n| n > 0)
            {
                home_dict.insert("excludedCount".into(), json!(excluded.min(200)));
            }
            if let Some(&omitted) = bridge.omitted_services.get(did).filter(|&&n| n > 0) {
                home_dict.insert("omittedCount".into(), json!(omitted.min(500)));
            }
            row.insert("home".into(), Value::Object(home_dict));
        }

        if let Some(device_cmds) = commands.get(did) {
            let recent: Vec<Value> = device_cmds
                .iter()
                .rev()
                .take(15)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .filter_map(|cmd| {
                    let prefix = if cmd.method == "action" { "a:" } else { "p:" };
                    let cap = truncate_chars(
                        &redact(&format!("{prefix}{}", cmd.address.replace('.', ":"))),
                        64,
                    );
                    if cap.is_empty() {
                        return None;
                    }
                    let source = if matches!(cmd.source, "mac" | "appleHome") {
                        cmd.source
                    } else {
                        "mac"
                    };
                    let outcome = if matches!(
                        cmd.outcome,
                        "prepared" | "accepted" | "confirmed" | "failed"
                    ) {
                        cmd.outcome
                    } else {
                        "failed"
                    };
                    let mut entry = Map::new();
                    entry.insert("source".into(), json!(source));
                    entry.insert("capability".into(), json!(cap));
                    entry.insert("outcome".into(), json!(outcome));
                    if let Some(err) = cmd.error.as_deref().and_then(sanitize_command_error_code) {
                        entry.insert("errorCode".into(), json!(err));
                    }
                    Some(Value::Object(entry))
                })
                .collect();
            if !recent.is_empty() {
                row.insert("recentCommands".into(), Value::Array(recent));
            }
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

    if let Some(net) = &network_summary {
        root.insert(
            "network".into(),
            json!({
                "ipv4Interfaces": net.ipv4_interfaces.min(64),
                "utunActive": net.utun_active,
                "multipleDeviceSubnets": net.multiple_device_subnets,
                "duplicateHostCount": net.duplicate_host_count.min(500),
            }),
        );
    }

    if let Some(disc) = &discovery
        && matches!(disc.outcome, "completed" | "failed" | "preview")
    {
        let mut disc_dict = Map::new();
        disc_dict.insert("outcome".into(), json!(disc.outcome));
        if let Some(responding) = disc.responding_count {
            disc_dict.insert("respondingCount".into(), json!(responding.min(5000)));
        }
        if let Some(matched) = &disc.matched_dids {
            disc_dict.insert("matchedCount".into(), json!(matched.len().min(5000)));
        }
        if !disc.changed_dids.is_empty() || disc.matched_dids.is_some() {
            disc_dict.insert(
                "addressChangedCount".into(),
                json!(disc.changed_dids.len().min(5000)),
            );
        }
        if let Some(fail) = disc.failure_kind.filter(|k| is_safe_enum_token(k, false)) {
            disc_dict.insert("failureKind".into(), json!(fail));
        }
        root.insert("lanDiscovery".into(), Value::Object(disc_dict));
    }

    if bridge.pairing_state_known || bridge.recent_tcp_connections > 0 || bridge.failed_requests > 0
    {
        let mut hk_dict = Map::new();
        if let Some(controllers) = bridge.controller_count {
            hk_dict.insert("controllerCount".into(), json!(controllers.min(200)));
        }
        hk_dict.insert(
            "recentTCPConnections".into(),
            json!(bridge.recent_tcp_connections.min(10_000)),
        );
        hk_dict.insert(
            "failedRequests".into(),
            json!(bridge.failed_requests.min(10_000)),
        );
        root.insert("homeKit".into(), Value::Object(hk_dict));
    }

    if !config.skipped.is_empty() {
        let mut grouped: BTreeMap<(String, String), usize> = BTreeMap::new();
        for entry in &config.skipped {
            let model = sanitize_model(&entry.model);
            let reason = if is_safe_enum_token(&entry.reason, false) {
                entry.reason.clone()
            } else {
                "other".into()
            };
            *grouped.entry((model, reason)).or_default() += 1;
        }
        let rows: Vec<Value> = grouped
            .into_iter()
            .take(100)
            .map(|((model, reason), count)| {
                json!({
                    "model": model,
                    "reason": reason,
                    "count": count.clamp(1, 5000),
                })
            })
            .collect();
        if !rows.is_empty() {
            root.insert("skippedDevices".into(), Value::Array(rows));
        }
    }

    if !global_findings.is_empty() {
        root.insert("findings".into(), json!(global_findings));
    }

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

    if let Some(ctx) = follow_up
        && let Some(parent_code) = normalize_report_code(&ctx.parent_code)
    {
        let mut fu = Map::new();
        fu.insert("parentCode".into(), json!(parent_code));
        fu.insert("outcome".into(), json!(ctx.outcome.as_str()));
        if let Some(prev_ver) = ctx
            .previous_app_version
            .as_deref()
            .map(str::trim)
            .filter(|v| is_safe_version_tag(v))
        {
            fu.insert("previousAppVersion".into(), json!(prev_ver));
        }
        let prev_findings: Vec<String> = ctx
            .previous_findings
            .iter()
            .filter(|f| !is_session_transient_finding(f) && is_safe_enum_token(f, true))
            .take(32)
            .cloned()
            .collect();
        if !prev_findings.is_empty() {
            fu.insert("previousFindings".into(), json!(prev_findings));
        }
        let resolved: Vec<String> = if !ctx.resolved_findings.is_empty() {
            ctx.resolved_findings
                .iter()
                .filter(|f| !is_session_transient_finding(f) && is_safe_enum_token(f, true))
                .take(32)
                .cloned()
                .collect()
        } else if !prev_findings.is_empty() {
            let current_set: BTreeSet<&str> = global_findings
                .iter()
                .filter(|f| !is_session_transient_finding(f))
                .map(String::as_str)
                .collect();
            prev_findings
                .iter()
                .filter(|f| !current_set.contains(f.as_str()))
                .take(32)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        if !resolved.is_empty() {
            fu.insert("resolvedFindings".into(), json!(resolved));
        }
        root.insert("followUp".into(), Value::Object(fu));
    }

    let baseline = BaselineSnapshot {
        paired: bridge.paired,
        device_count: annotated.len(),
        offline_count,
        offline_models: offline_models.into_iter().take(32).collect(),
        token_rejected_models: token_rejected_models.into_iter().take(32).collect(),
        protocol_error_models: protocol_error_models.into_iter().take(32).collect(),
        different_subnet_count: network_summary
            .as_ref()
            .map_or(0, NetworkEnvironmentSummary::different_subnet_count),
        missing_spec_count: missing_spec_models.len(),
        missing_spec_models: missing_spec_models.into_iter().take(32).collect(),
        home_failure_count: bridge.read_failures.len(),
        finding_codes: global_findings,
    };

    (Value::Object(root), baseline)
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
    upload_report_with_context(engine, home, application, platform, feedback, None, None)
}

pub fn upload_report_with_context(
    engine: &Engine,
    home: &crate::HomeKit,
    application: &ApplicationInfo,
    platform: UploadPlatform,
    feedback: Option<&DiagnosticFeedback>,
    follow_up: Option<&FollowUpContext>,
    interfaces_override: Option<&[LocalIpv4Interface]>,
) -> Value {
    build_upload_and_baseline(
        engine,
        home,
        application,
        platform,
        feedback,
        follow_up,
        interfaces_override,
    )
    .0
}

pub fn capture_baseline(
    engine: &Engine,
    home: &crate::HomeKit,
    application: &ApplicationInfo,
    platform: UploadPlatform,
    interfaces_override: Option<&[LocalIpv4Interface]>,
) -> BaselineSnapshot {
    build_upload_and_baseline(
        engine,
        home,
        application,
        platform,
        None,
        None,
        interfaces_override,
    )
    .1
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
                parent_code: value["parentCode"].as_str().and_then(normalize_report_code),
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
    upload_with_follow_up(
        engine,
        home,
        application,
        platform,
        feedback,
        None,
        endpoint,
    )
    .map(|(receipt, _)| receipt)
}

pub fn upload_with_follow_up(
    engine: &Engine,
    home: &crate::HomeKit,
    application: &ApplicationInfo,
    platform: UploadPlatform,
    feedback: Option<&DiagnosticFeedback>,
    follow_up: Option<&FollowUpContext>,
    endpoint: Option<&Url>,
) -> Result<(UploadReceipt, BaselineSnapshot), UploadError> {
    if engine.is_demo() {
        return Err(UploadError::DemoMode);
    }
    let clean_feedback = match feedback {
        Some(fb) => {
            let clean = fb.sanitized();
            if clean.is_empty() && follow_up.is_none() {
                return Err(UploadError::InvalidPayload);
            }
            (!clean.is_empty()).then_some(clean)
        }
        None => None,
    };
    if let Some(ctx) = follow_up
        && normalize_report_code(&ctx.parent_code).is_none()
    {
        return Err(UploadError::InvalidParentCode);
    }
    let target = match endpoint {
        Some(url) => {
            validate_upload_endpoint(url)?;
            url.clone()
        }
        None => resolved_upload_endpoint()?,
    };
    engine.refresh_all();
    let (report, baseline) = build_upload_and_baseline(
        engine,
        home,
        application,
        platform,
        clean_feedback.as_ref(),
        follow_up,
        None,
    );
    let payload = serde_json::to_vec(&report).map_err(|_| UploadError::InvalidPayload)?;
    let receipt = send_upload_payload(&payload, &target)?;
    Ok((receipt, baseline))
}
