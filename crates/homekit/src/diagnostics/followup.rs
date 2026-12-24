//! Zero-network local environment self-check and post-update three-state verification baseline.
//! Never stores custom device names, room names, raw DIDs, tokens, network addresses, or auth tokens.
use super::{FeedbackCategory, sanitize_model};
use chrono::DateTime;
use mijialan_core::{
    Device, Engine,
    engine::{LocalIpv4Interface, active_ipv4_interfaces},
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const REPORT_CODE_ALPHABET: &str = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
pub const DEFAULT_SAVED_RECORD_RETENTION_DAYS: u64 = 30;
const SAVED_RECORD_FILE: &str = "diagnostic_followup.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FollowUpOutcome {
    #[serde(rename = "still_reproducing")]
    StillReproducing,
    #[serde(rename = "verified_fixed")]
    VerifiedFixed,
}

impl FollowUpOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StillReproducing => "still_reproducing",
            Self::VerifiedFixed => "verified_fixed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowUpContext {
    pub parent_code: String,
    pub outcome: FollowUpOutcome,
    pub previous_app_version: Option<String>,
    pub previous_findings: Vec<String>,
    pub resolved_findings: Vec<String>,
}

impl FollowUpContext {
    pub fn still_reproducing(parent_code: String) -> Self {
        Self {
            parent_code,
            outcome: FollowUpOutcome::StillReproducing,
            previous_app_version: None,
            previous_findings: Vec::new(),
            resolved_findings: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubnetRelation {
    SameSubnet,
    DifferentSubnet,
    #[serde(rename = "noIPv4Interface")]
    NoIpv4Interface,
}

impl SubnetRelation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SameSubnet => "sameSubnet",
            Self::DifferentSubnet => "differentSubnet",
            Self::NoIpv4Interface => "noIPv4Interface",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkEnvironmentSummary {
    pub ipv4_interfaces: usize,
    pub utun_active: bool,
    pub multiple_device_subnets: bool,
    pub duplicate_host_count: usize,
    pub subnet_by_did: BTreeMap<String, SubnetRelation>,
}

impl NetworkEnvironmentSummary {
    pub fn different_subnet_count(&self) -> usize {
        self.subnet_by_did
            .values()
            .filter(|rel| **rel == SubnetRelation::DifferentSubnet)
            .count()
    }
}

pub fn evaluate_network_environment(
    devices: &[Device],
    interfaces: &[LocalIpv4Interface],
) -> NetworkEnvironmentSummary {
    let physical_lan: Vec<&LocalIpv4Interface> = interfaces
        .iter()
        .filter(|i| !i.is_tunnel && !i.is_virtual)
        .collect();
    let lan_interfaces: Vec<&LocalIpv4Interface> = if !physical_lan.is_empty() {
        physical_lan
    } else {
        interfaces.iter().filter(|i| !i.is_tunnel).collect()
    };
    let utun_active = interfaces.iter().any(|i| i.is_tunnel);

    let mut valid_hosts = Vec::new();
    let mut subnet_by_did = BTreeMap::new();
    for device in devices {
        let ip = u32::from(device.host);
        if ip == 0 {
            continue;
        }
        valid_hosts.push(ip);
        let relation = if lan_interfaces.is_empty() {
            SubnetRelation::NoIpv4Interface
        } else if lan_interfaces
            .iter()
            .any(|iface| (ip & iface.netmask) == (iface.address & iface.netmask))
        {
            SubnetRelation::SameSubnet
        } else {
            SubnetRelation::DifferentSubnet
        };
        subnet_by_did.insert(device.did.clone(), relation);
    }

    let slash24_prefixes: BTreeSet<u32> = valid_hosts.iter().map(|ip| ip & 0xFFFF_FF00).collect();
    let unique_hosts: BTreeSet<u32> = valid_hosts.iter().copied().collect();
    let duplicate_host_count = valid_hosts.len().saturating_sub(unique_hosts.len());
    let lan_iface_names: BTreeSet<&str> = lan_interfaces.iter().map(|i| i.name.as_str()).collect();

    NetworkEnvironmentSummary {
        ipv4_interfaces: lan_iface_names.len(),
        utun_active,
        multiple_device_subnets: slash24_prefixes.len() > 1,
        duplicate_host_count,
        subnet_by_did,
    }
}

/// Zero-privacy technical baseline captured locally at submission time.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaselineSnapshot {
    pub paired: bool,
    pub device_count: usize,
    pub offline_count: usize,
    #[serde(default)]
    pub offline_models: Vec<String>,
    #[serde(default)]
    pub token_rejected_models: Vec<String>,
    #[serde(default)]
    pub protocol_error_models: Vec<String>,
    #[serde(default)]
    pub different_subnet_count: usize,
    pub missing_spec_count: usize,
    #[serde(default)]
    pub missing_spec_models: Vec<String>,
    pub home_failure_count: usize,
    #[serde(default)]
    pub finding_codes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedDiagnosticRecord {
    pub code: String,
    pub submitted_at_epoch_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub app_version: String,
    pub app_build: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<FeedbackCategory>,
    pub baseline: BaselineSnapshot,
}

impl SavedDiagnosticRecord {
    pub fn is_expired(&self, now: SystemTime) -> bool {
        if let Some(expires_at) = self.expires_at.as_deref().filter(|s| !s.is_empty())
            && let Ok(parsed) = DateTime::parse_from_rfc3339(expires_at)
        {
            let target = UNIX_EPOCH + Duration::from_secs(parsed.timestamp().max(0) as u64);
            return target <= now;
        }
        let fallback_expiry = UNIX_EPOCH
            + Duration::from_secs(
                self.submitted_at_epoch_secs
                    .saturating_add(DEFAULT_SAVED_RECORD_RETENTION_DAYS * 86_400),
            );
        fallback_expiry <= now
    }
}

pub fn load_saved_record(root: Option<&Path>, now: SystemTime) -> Option<SavedDiagnosticRecord> {
    let path = root?.join(SAVED_RECORD_FILE);
    let data = fs::read(&path).ok()?;
    let Ok(record) = serde_json::from_slice::<SavedDiagnosticRecord>(&data) else {
        let _ = fs::remove_file(&path);
        return None;
    };
    if record.is_expired(now) {
        let _ = fs::remove_file(&path);
        return None;
    }
    Some(record)
}

pub fn save_record(root: Option<&Path>, record: Option<&SavedDiagnosticRecord>) {
    let Some(root) = root else {
        return;
    };
    let path = root.join(SAVED_RECORD_FILE);
    let Some(record) = record else {
        let _ = fs::remove_file(&path);
        return;
    };
    let Ok(data) = serde_json::to_vec_pretty(record) else {
        return;
    };
    let _ = fs::create_dir_all(root);
    if let Ok(mut tmp) = tempfile::NamedTempFile::new_in(root)
        && tmp.write_all(&data).is_ok()
        && tmp.as_file().sync_all().is_ok()
    {
        let _ = tmp.persist(&path);
    }
}

pub fn normalize_report_code(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    let body = cleaned.strip_prefix("MJ").unwrap_or(&cleaned);
    if body.len() != 8 || !body.chars().all(|c| REPORT_CODE_ALPHABET.contains(c)) {
        return None;
    }
    Some(format!("MJ-{}-{}", &body[..4], &body[4..]))
}

pub fn is_safe_version_tag(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 32
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
}

pub fn compare_versions(current: (&str, &str), recorded: (&str, &str)) -> Ordering {
    let parse_parts = |ver: &str| -> Vec<u64> {
        ver.split('.')
            .map(|p| {
                let digits: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
                digits.parse::<u64>().unwrap_or(0)
            })
            .collect()
    };
    let lhs = parse_parts(current.0);
    let rhs = parse_parts(recorded.0);
    let count = lhs.len().max(rhs.len());
    for idx in 0..count {
        let l = lhs.get(idx).copied().unwrap_or(0);
        let r = rhs.get(idx).copied().unwrap_or(0);
        if l != r {
            return l.cmp(&r);
        }
    }
    if current.0 != recorded.0 && !current.0.is_empty() && !recorded.0.is_empty() {
        return current.0.cmp(recorded.0);
    }
    if let (Ok(lb), Ok(rb)) = (current.1.parse::<u64>(), recorded.1.parse::<u64>())
        && lb != rb
    {
        return lb.cmp(&rb);
    }
    if current.1 != recorded.1 && !current.1.is_empty() && !recorded.1.is_empty() {
        return current.1.cmp(recorded.1);
    }
    Ordering::Equal
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerificationVerdict {
    LooksResolved,
    Improved,
    IssuesPersist,
    NoTechnicalAnomalyRecorded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalVerification {
    pub verdict: VerificationVerdict,
    pub previous: BaselineSnapshot,
    pub current: BaselineSnapshot,
    pub resolved_findings: Vec<String>,
    pub persisting_findings: Vec<String>,
    pub new_findings: Vec<String>,
    pub resolved_protocol_models: Vec<String>,
    pub persisting_protocol_models: Vec<String>,
    pub checked_at: SystemTime,
}

impl LocalVerification {
    pub fn summary_text(&self) -> String {
        let en = mijialan_core::localization::english();
        match self.verdict {
            VerificationVerdict::LooksResolved => {
                let mut details = Vec::new();
                if !self.resolved_protocol_models.is_empty() {
                    let list = self.resolved_protocol_models
                        [..self.resolved_protocol_models.len().min(3)]
                        .join(", ");
                    details.push(if en {
                        format!("{list} protocol & readings recovered")
                    } else {
                        format!("{list} 协议与读数已恢复")
                    });
                }
                if self.previous.offline_count > 0 && self.current.offline_count == 0 {
                    details.push(if en {
                        "offline devices are back online".into()
                    } else {
                        "离线设备已恢复在线".into()
                    });
                }
                if self.previous.missing_spec_count > 0 && self.current.missing_spec_count == 0 {
                    details.push(if en {
                        "missing specs loaded".into()
                    } else {
                        "设备规格已就绪".into()
                    });
                }
                if self.previous.home_failure_count > 0 && self.current.home_failure_count == 0 {
                    details.push(if en {
                        "Home read failures cleared".into()
                    } else {
                        "家庭读取错误已消除".into()
                    });
                }
                if !self.previous.paired && self.current.paired {
                    details.push(if en {
                        "Home bridge is paired".into()
                    } else {
                        "家庭桥已完成配对".into()
                    });
                }
                if details.is_empty() && !self.resolved_findings.is_empty() {
                    let count = self.resolved_findings.len();
                    details.push(if en {
                        format!("{count} diagnostic finding(s) cleared")
                    } else {
                        format!("已消除 {count} 项异常线索")
                    });
                }
                if details.is_empty() {
                    return if en {
                        "All technical issues recorded in the previous report have cleared.".into()
                    } else {
                        "上次报告记录的异常指标均已恢复正常。".into()
                    };
                }
                let joined = details.join(if en { ", " } else { "、" });
                if en {
                    format!("Local check passed: {joined}.")
                } else {
                    format!("本地复检通过：{joined}。")
                }
            }
            VerificationVerdict::Improved => {
                let mut fixed_parts = Vec::new();
                if !self.resolved_protocol_models.is_empty() {
                    let list = self.resolved_protocol_models
                        [..self.resolved_protocol_models.len().min(3)]
                        .join(", ");
                    fixed_parts.push(if en {
                        format!("{list} protocol errors fixed")
                    } else {
                        format!("{list} 协议异常已修复")
                    });
                } else if self.previous.home_failure_count > self.current.home_failure_count
                    && self.current.home_failure_count == 0
                {
                    fixed_parts.push(if en {
                        "Home read failures cleared".into()
                    } else {
                        "家庭读取错误已消除".into()
                    });
                } else if !self.resolved_findings.is_empty() {
                    let count = self.resolved_findings.len();
                    fixed_parts.push(if en {
                        format!("{count} protocol finding(s) cleared")
                    } else {
                        format!("已消除 {count} 项协议异常")
                    });
                }

                let mut env_parts = Vec::new();
                if !self.current.token_rejected_models.is_empty() {
                    let n = self.current.token_rejected_models.len();
                    env_parts.push(if en {
                        format!("{n} need token re-import")
                    } else {
                        format!("{n} 台需重新导入 Token")
                    });
                }
                let pure_offline = self
                    .current
                    .offline_count
                    .saturating_sub(self.current.token_rejected_models.len());
                if pure_offline > 0 {
                    env_parts.push(if en {
                        format!("{pure_offline} device(s) powered off or offline")
                    } else {
                        format!("{pure_offline} 台设备断电或离线")
                    });
                } else if self.current.different_subnet_count > 0 {
                    let n = self.current.different_subnet_count;
                    env_parts.push(if en {
                        format!("{n} on different subnet")
                    } else {
                        format!("{n} 台跨网段")
                    });
                }

                let fixed_summary = if fixed_parts.is_empty() {
                    if en {
                        "Core protocol issues improved".into()
                    } else {
                        "核心协议异常已改善".into()
                    }
                } else {
                    fixed_parts.join(if en { ", " } else { "、" })
                };
                let env_summary = if env_parts.is_empty() {
                    if en {
                        "only local offline items remain".into()
                    } else {
                        "仅剩本地离线环境项".into()
                    }
                } else {
                    env_parts.join(if en { ", " } else { "、" })
                };
                if en {
                    format!("Improved: {fixed_summary}; remaining: {env_summary}.")
                } else {
                    format!("部分改善：{fixed_summary}；当前剩余 {env_summary}。")
                }
            }
            VerificationVerdict::IssuesPersist => {
                let mut remaining = Vec::new();
                if !self.persisting_protocol_models.is_empty() {
                    let list = self.persisting_protocol_models
                        [..self.persisting_protocol_models.len().min(2)]
                        .join(", ");
                    remaining.push(if en {
                        format!("{list} protocol error")
                    } else {
                        format!("{list} 协议读数异常")
                    });
                }
                if !self.current.token_rejected_models.is_empty() {
                    let n = self.current.token_rejected_models.len();
                    remaining.push(if en {
                        format!("{n} token rejected")
                    } else {
                        format!("{n} 台 Token 失效")
                    });
                }
                let pure_offline = self
                    .current
                    .offline_count
                    .saturating_sub(self.current.token_rejected_models.len());
                if pure_offline > 0 {
                    remaining.push(if en {
                        format!("{pure_offline} offline")
                    } else {
                        format!("{pure_offline} 台离线")
                    });
                }
                if self.current.missing_spec_count > 0 {
                    let n = self.current.missing_spec_count;
                    remaining.push(if en {
                        format!("{n} missing spec")
                    } else {
                        format!("{n} 台缺规格")
                    });
                }
                if self.current.home_failure_count > 0 {
                    let n = self.current.home_failure_count;
                    remaining.push(if en {
                        format!("{n} Home read failure(s)")
                    } else {
                        format!("{n} 项家庭读取失败")
                    });
                }
                if remaining.is_empty() && !self.persisting_findings.is_empty() {
                    let n = self.persisting_findings.len();
                    remaining.push(if en {
                        format!("{n} finding(s) still active")
                    } else {
                        format!("{n} 项原线索仍存在")
                    });
                }
                if remaining.is_empty() && !self.current.paired {
                    remaining.push(if en {
                        "Home bridge not yet paired".into()
                    } else {
                        "家庭桥尚未完成配对".into()
                    });
                }
                let detail = if remaining.is_empty() {
                    if en {
                        "some issues remain".into()
                    } else {
                        "部分异常仍未消除".into()
                    }
                } else {
                    remaining.join(" · ")
                };
                if en {
                    format!(
                        "Local check: issues persist ({detail}). Send a linked follow-up report so versions can be compared."
                    )
                } else {
                    format!("本地复检：异常仍存在（{detail}），可关联原诊断码继续发送复检报告。")
                }
            }
            VerificationVerdict::NoTechnicalAnomalyRecorded => {
                if en {
                    "No underlying offline or protocol errors detected. Click Resolved · Clear if fixed, or send a linked follow-up if the symptom persists.".into()
                } else {
                    "当前未检出底层离线或协议错误码；若问题已消失可点「已解决 · 清除」，若现象仍在可关联此诊断码继续发送。".into()
                }
            }
        }
    }
}

const ENVIRONMENT_ONLY_FINDINGS: &[&str] = &[
    "tokenRejected",
    "deviceOffline",
    "deviceOnDifferentSubnet",
    "vpnOrTunnelInterfaceActive",
    "vpnTunnelActive",
    "lanBroadcastZeroResponses",
    "lanDiscoveryBlocked",
    "importedOfflineInCloud",
    "noConfiguredDevices",
];

/// Pairing-attempt and reset findings come from in-memory user-triggered recordings that clear on app restart,
/// so their absence in a later session must never be treated as a verified fix.
pub fn is_session_transient_finding(code: &str) -> bool {
    code == "homeKitPairingAttempt"
        || code.starts_with("homeKitPairingAttempt:")
        || code.starts_with("homeKitPairingHomeResult:")
        || code == "homeKitResetOutcome"
        || code.starts_with("homeKitResetOutcome:")
        || code == "homeKitResetFailed"
}

pub fn evaluate_local_fix(
    previous: &BaselineSnapshot,
    category: Option<FeedbackCategory>,
    current: &BaselineSnapshot,
    now: SystemTime,
) -> LocalVerification {
    let prev_comparable: Vec<&String> = previous
        .finding_codes
        .iter()
        .filter(|c| !is_session_transient_finding(c))
        .collect();
    let curr_comparable: Vec<&String> = current
        .finding_codes
        .iter()
        .filter(|c| !is_session_transient_finding(c))
        .collect();
    let prev_set: BTreeSet<&str> = prev_comparable.iter().map(|s| s.as_str()).collect();
    let curr_set: BTreeSet<&str> = curr_comparable.iter().map(|s| s.as_str()).collect();
    let resolved: Vec<String> = prev_comparable
        .iter()
        .filter(|code| !curr_set.contains(code.as_str()))
        .map(|&s| s.clone())
        .collect();
    let persisting: Vec<String> = prev_comparable
        .iter()
        .filter(|code| curr_set.contains(code.as_str()))
        .map(|&s| s.clone())
        .collect();
    let added: Vec<String> = curr_comparable
        .iter()
        .filter(|code| !prev_set.contains(code.as_str()))
        .map(|&s| s.clone())
        .collect();

    let prev_proto: BTreeSet<&str> = previous
        .protocol_error_models
        .iter()
        .map(String::as_str)
        .collect();
    let curr_proto: BTreeSet<&str> = current
        .protocol_error_models
        .iter()
        .map(String::as_str)
        .collect();
    let resolved_models: Vec<String> = previous
        .protocol_error_models
        .iter()
        .filter(|m| !curr_proto.contains(m.as_str()))
        .cloned()
        .collect();
    let persisting_models: Vec<String> = previous
        .protocol_error_models
        .iter()
        .filter(|m| curr_proto.contains(m.as_str()))
        .cloned()
        .collect();
    let added_models: Vec<String> = current
        .protocol_error_models
        .iter()
        .filter(|m| !prev_proto.contains(m.as_str()))
        .cloned()
        .collect();

    let pairing_was_issue = (!previous.paired
        && (category == Some(FeedbackCategory::Pairing)
            || previous
                .finding_codes
                .iter()
                .any(|c| c.starts_with("homeKit") || c.contains("Bonjour"))))
        || prev_comparable
            .iter()
            .any(|c| c.starts_with("homeKit") || c.contains("Bonjour"));
    let had_detectable_issue = !prev_comparable.is_empty()
        || previous.offline_count > 0
        || !previous.token_rejected_models.is_empty()
        || !previous.protocol_error_models.is_empty()
        || previous.missing_spec_count > 0
        || previous.home_failure_count > 0
        || pairing_was_issue;

    let pairing_still_broken = pairing_was_issue && !current.paired;
    let current_has_any_failures = !persisting.is_empty()
        || !added.is_empty()
        || current.offline_count > 0
        || !current.token_rejected_models.is_empty()
        || !current.protocol_error_models.is_empty()
        || current.missing_spec_count > 0
        || current.home_failure_count > 0
        || pairing_still_broken;

    let is_env_only = |code: &String| ENVIRONMENT_ONLY_FINDINGS.contains(&code.as_str());
    let resolved_proto_findings = resolved.iter().any(|c| !is_env_only(c));
    let persisting_proto_findings = persisting.iter().any(|c| !is_env_only(c));
    let added_proto_findings = added.iter().any(|c| !is_env_only(c));

    let protocol_completely_cleared = (!resolved_models.is_empty()
        || resolved_proto_findings
        || (previous.home_failure_count > 0 && current.home_failure_count == 0))
        && persisting_models.is_empty()
        && added_models.is_empty()
        && !persisting_proto_findings
        && !added_proto_findings
        && current.missing_spec_count == 0
        && !pairing_still_broken;

    let verdict = if !current_has_any_failures {
        if had_detectable_issue {
            VerificationVerdict::LooksResolved
        } else {
            VerificationVerdict::NoTechnicalAnomalyRecorded
        }
    } else if protocol_completely_cleared {
        VerificationVerdict::Improved
    } else {
        VerificationVerdict::IssuesPersist
    };

    LocalVerification {
        verdict,
        previous: previous.clone(),
        current: current.clone(),
        resolved_findings: resolved,
        persisting_findings: persisting,
        new_findings: added,
        resolved_protocol_models: resolved_models,
        persisting_protocol_models: persisting_models,
        checked_at: now,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalEnvironmentHintKind {
    TokenRejected {
        count: usize,
        models: Vec<String>,
    },
    NetworkIsolation {
        different_subnet_count: usize,
        utun_active: bool,
    },
    LanDiscoveryBlocked {
        discovery_failed: bool,
        has_online_devices: bool,
        is_windows: bool,
    },
    ProtocolAdaptationNeeded {
        models: Vec<String>,
    },
    NoBridgeableHomeKitDevices {
        passive_gateway_count: usize,
        skipped_bluetooth_count: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalEnvironmentHint {
    pub kind: LocalEnvironmentHintKind,
}

impl LocalEnvironmentHint {
    pub fn is_self_service_actionable(&self) -> bool {
        matches!(
            self.kind,
            LocalEnvironmentHintKind::TokenRejected { .. }
                | LocalEnvironmentHintKind::NetworkIsolation { .. }
                | LocalEnvironmentHintKind::LanDiscoveryBlocked { .. }
        )
    }

    pub fn title(&self) -> String {
        let en = mijialan_core::localization::english();
        match &self.kind {
            LocalEnvironmentHintKind::TokenRejected { count, .. } => {
                if en {
                    format!("{count} device token(s) rejected (fixable locally)")
                } else {
                    format!("{count} 台设备 Token 已失效（可自行恢复）")
                }
            }
            LocalEnvironmentHintKind::NetworkIsolation { utun_active, .. } => {
                if *utun_active {
                    if en {
                        "Subnet mismatch or active VPN tunnel".into()
                    } else {
                        "检测到跨网段或 VPN 代理隧道".into()
                    }
                } else if en {
                    "Offline devices on a different subnet".into()
                } else {
                    "部分离线设备与本机不在同一网段".into()
                }
            }
            LocalEnvironmentHintKind::LanDiscoveryBlocked {
                discovery_failed,
                is_windows,
                ..
            } => {
                if *is_windows {
                    if *discovery_failed {
                        if en {
                            "Windows firewall or network blocked LAN discovery".into()
                        } else {
                            "局域网广播发现失败（请检查 Windows 防火墙）".into()
                        }
                    } else if en {
                        "LAN discovery received no replies (check Private network)".into()
                    } else {
                        "局域网广播发现无响应（请检查专用网络与防火墙）".into()
                    }
                } else if *discovery_failed {
                    if en {
                        "LAN broadcast discovery failed".into()
                    } else {
                        "局域网广播发现失败".into()
                    }
                } else if en {
                    "LAN broadcast discovery received no replies".into()
                } else {
                    "局域网广播发现无响应".into()
                }
            }
            LocalEnvironmentHintKind::ProtocolAdaptationNeeded { models } => {
                let count = models.len();
                if en {
                    format!("{count} online model(s) reported protocol errors")
                } else {
                    format!("检测到 {count} 款型号存在协议读数异常")
                }
            }
            LocalEnvironmentHintKind::NoBridgeableHomeKitDevices {
                passive_gateway_count,
                ..
            } => {
                if *passive_gateway_count > 0 {
                    if en {
                        "Only passive gateway(s) imported; none can join Home".into()
                    } else {
                        "当前仅有无控制项的纯网关，无法加入「家庭」".into()
                    }
                } else if en {
                    "No imported devices map to Apple Home".into()
                } else {
                    "当前已导入设备均不支持加入「家庭」".into()
                }
            }
        }
    }

    pub fn detail(&self) -> String {
        let en = mijialan_core::localization::english();
        match &self.kind {
            LocalEnvironmentHintKind::TokenRejected { models, .. } => {
                let suffix = if models.is_empty() {
                    String::new()
                } else {
                    let list = models[..models.len().min(2)].join(", ");
                    if en {
                        format!(" ({list})")
                    } else {
                        format!("（{list}）")
                    }
                };
                if en {
                    format!(
                        "Re-configuring Wi-Fi rotates a device's LAN token{suffix}. Re-import from Xiaomi Home to restore control."
                    )
                } else {
                    format!("设备重新配网后局域网 Token 会变更{suffix}，重新扫码导入一次即可恢复。")
                }
            }
            LocalEnvironmentHintKind::NetworkIsolation {
                different_subnet_count,
                utun_active,
            } => {
                if *different_subnet_count > 0 && *utun_active {
                    if en {
                        format!(
                            "{different_subnet_count} offline device(s) are on another /24 subnet while a VPN tunnel is active. Disable global VPN and check router isolation."
                        )
                    } else {
                        format!(
                            "有 {different_subnet_count} 台离线设备处于不同 /24 子网且本机开启了 VPN/代理网卡，建议关闭全局代理并确认连在同一路由器。"
                        )
                    }
                } else if *different_subnet_count > 0 {
                    if en {
                        format!(
                            "{different_subnet_count} offline device(s) have IPs outside this computer's /24 subnet. Check guest Wi-Fi / AP isolation or rescan the LAN."
                        )
                    } else {
                        format!(
                            "有 {different_subnet_count} 台离线设备的历史 IP 与本机不在同一 /24 子网，请检查访客网络/AP 隔离或重新扫描局域网。"
                        )
                    }
                } else if en {
                    "A VPN/proxy tunnel interface is active and may intercept local UDP 54321 traffic to offline devices.".into()
                } else {
                    "本机开启了 VPN/代理隧道网卡，部分代理规则会拦截局域网 UDP 54321 通信。".into()
                }
            }
            LocalEnvironmentHintKind::LanDiscoveryBlocked {
                discovery_failed,
                has_online_devices,
                is_windows,
            } => {
                if *is_windows {
                    if *has_online_devices {
                        if en {
                            "Some devices respond directly, yet UDP 54321 discovery failed or got no replies. Switch the network profile to Private, allow MijiaLAN through Windows Defender Firewall (Private networks), and check router AP isolation.".into()
                        } else {
                            "有设备可单播直连，但局域网广播发现失败或无响应。请将当前网络改为「专用网络」，在 Windows Defender 防火墙中允许 MijiaLAN 通过专用网络，并检查路由器 AP 隔离。".into()
                        }
                    } else if *discovery_failed {
                        if en {
                            "Windows blocked or failed to send UDP 54321 discovery broadcasts. Allow MijiaLAN through Windows Defender Firewall (Private networks) and rescan.".into()
                        } else {
                            "Windows 拦截或未能发送局域网发现广播（UDP 54321），请在 Windows Defender 防火墙中允许 MijiaLAN 通过专用网络后重新扫描。".into()
                        }
                    } else if en {
                        "No devices replied to UDP 54321 broadcast discovery. Ensure the network profile is Private, allow MijiaLAN in Windows Defender Firewall, and check router AP isolation.".into()
                    } else {
                        "局域网广播（UDP 54321）未收到任何响应。请确认网络为「专用网络」、Windows Defender 防火墙已放行 MijiaLAN，且路由器未开启 AP/访客隔离。".into()
                    }
                } else if *discovery_failed {
                    if en {
                        "Failed to broadcast on the LAN. Check Local Network / firewall permission and Wi-Fi connection, then rescan.".into()
                    } else {
                        "无法发送局域网广播，请检查系统「本地网络」权限/防火墙和 Wi-Fi 连接后重新扫描。".into()
                    }
                } else if en {
                    "No devices replied to LAN broadcast discovery. Check Local Network permission, firewall rules, and router AP isolation.".into()
                } else {
                    "局域网广播未收到任何响应，请检查「本地网络」权限、防火墙设置及路由器 AP/访客隔离。".into()
                }
            }
            LocalEnvironmentHintKind::ProtocolAdaptationNeeded { models } => {
                let list = models[..models.len().min(3)].join(", ");
                if en {
                    format!(
                        "Model(s) {list} returned firmware property errors. Send an anonymous report below for model adaptation."
                    )
                } else {
                    format!("型号 {list} 返回了固件属性错误，建议发送下方匿名诊断供后续版本适配。")
                }
            }
            LocalEnvironmentHintKind::NoBridgeableHomeKitDevices {
                passive_gateway_count,
                skipped_bluetooth_count,
            } => {
                if *passive_gateway_count > 0 && *skipped_bluetooth_count > 0 {
                    if en {
                        format!(
                            "Imported passive gateways expose no LAN controls and cannot proxy the {skipped_bluetooth_count} skipped Bluetooth, Mesh, or gateway subdevice(s), so the Home bridge exposes 0 accessories."
                        )
                    } else {
                        format!(
                            "已导入的纯网关没有局域网控制项，且无法代理已跳过的 {skipped_bluetooth_count} 台蓝牙 / Mesh / 网关子设备，因此家庭桥接配件数为 0。"
                        )
                    }
                } else if *passive_gateway_count > 0 {
                    if en {
                        "Imported passive gateways expose no LAN controls and cannot proxy Bluetooth or subdevices, so the Home bridge exposes 0 accessories.".into()
                    } else {
                        "已导入的纯网关没有局域网控制项，也无法代理蓝牙或子设备，因此家庭桥接配件数为 0。".into()
                    }
                } else if *skipped_bluetooth_count > 0 {
                    if en {
                        format!(
                            "Imported devices have no matching Apple Home accessory types, and the {skipped_bluetooth_count} skipped Bluetooth, Mesh, or gateway subdevice(s) do not support direct LAN control, leaving 0 accessories in the Home bridge."
                        )
                    } else {
                        format!(
                            "已导入设备没有对应的「家庭」配件类型，且已跳过的 {skipped_bluetooth_count} 台蓝牙 / Mesh / 网关子设备不支持局域网直连，因此家庭桥接配件数为 0。"
                        )
                    }
                } else if en {
                    "None of the currently imported devices map to Apple Home accessory types, so the Home bridge exposes 0 accessories.".into()
                } else {
                    "当前已导入的设备都没有对应的 Apple「家庭」配件类型，因此家庭桥接配件数为 0。"
                        .into()
                }
            }
        }
    }
}

/// Instant, zero-network local self-check hints surfaced inside the `?` feedback view.
pub fn local_environment_hints(
    engine: &Engine,
    home: &crate::HomeKit,
    interfaces_override: Option<&[LocalIpv4Interface]>,
) -> Vec<LocalEnvironmentHint> {
    local_environment_hints_with_discovery(
        engine,
        home,
        interfaces_override,
        None,
        cfg!(target_os = "windows"),
    )
}

pub fn local_environment_hints_with_discovery(
    engine: &Engine,
    home: &crate::HomeKit,
    interfaces_override: Option<&[LocalIpv4Interface]>,
    discovery_override: Option<&mijialan_core::engine::DiscoveryDiagnostics>,
    is_windows: bool,
) -> Vec<LocalEnvironmentHint> {
    let states = engine.states();
    if states.is_empty() {
        return Vec::new();
    }
    let probes = engine.probe_diagnostics();
    let bridge = home.diagnostic_snapshot(&states);
    let mut hints = Vec::new();

    // 1. Token rejected devices: directly fixable by re-importing from Xiaomi Home.
    let rejected: Vec<_> = states
        .iter()
        .filter(|s| engine.is_token_rejected(&s.device.did))
        .collect();
    if !rejected.is_empty() {
        let models: BTreeSet<String> = rejected
            .iter()
            .map(|s| sanitize_model(&s.device.model))
            .collect();
        hints.push(LocalEnvironmentHint {
            kind: LocalEnvironmentHintKind::TokenRejected {
                count: rejected.len(),
                models: models.into_iter().collect(),
            },
        });
    }

    // 2. Network / subnet / VPN isolation and LAN broadcast discovery block when non-tokenRejected devices are offline.
    let non_token_offline: Vec<Device> = states
        .iter()
        .filter(|s| !s.online && !engine.is_token_rejected(&s.device.did))
        .map(|s| s.device.clone())
        .collect();
    if !non_token_offline.is_empty() {
        let owned = if interfaces_override.is_none() && !engine.is_demo() {
            active_ipv4_interfaces()
        } else {
            Vec::new()
        };
        let resolved = interfaces_override.unwrap_or(&owned);
        if !resolved.is_empty() {
            let net = evaluate_network_environment(&non_token_offline, resolved);
            let diff = net.different_subnet_count();
            if diff > 0 || net.utun_active {
                hints.push(LocalEnvironmentHint {
                    kind: LocalEnvironmentHintKind::NetworkIsolation {
                        different_subnet_count: diff,
                        utun_active: net.utun_active,
                    },
                });
            }
        }
        let owned_discovery = if discovery_override.is_none() && !engine.is_demo() {
            engine.discovery_diagnostics()
        } else {
            None
        };
        if let Some(disc) = discovery_override.or(owned_discovery.as_ref()) {
            let discovery_failed = disc.outcome == "failed";
            let zero_replies = disc.outcome == "completed" && disc.responding_count == Some(0);
            if discovery_failed || zero_replies {
                hints.push(LocalEnvironmentHint {
                    kind: LocalEnvironmentHintKind::LanDiscoveryBlocked {
                        discovery_failed,
                        has_online_devices: states.iter().any(|s| s.online),
                        is_windows,
                    },
                });
            }
        }
    }

    // 3. Devices whose readable properties all failed with negative MIoT codes or have Home read failures while online.
    let online_ids: BTreeSet<&str> = states
        .iter()
        .filter(|s| s.online)
        .map(|s| s.device.did.as_str())
        .collect();
    let home_failure_ids: BTreeSet<&str> = bridge
        .read_failures
        .iter()
        .map(|f| f.device_id.as_str())
        .filter(|did| online_ids.contains(did))
        .collect();
    let mut proto_models = BTreeSet::new();
    for state in &states {
        if home_failure_ids.contains(state.device.did.as_str()) {
            proto_models.insert(sanitize_model(&state.device.model));
            continue;
        }
        let has_readable = state.spec.properties.iter().any(|p| p.readable);
        if !has_readable {
            continue;
        }
        let has_any_valid = state
            .spec
            .properties
            .iter()
            .filter(|p| p.readable)
            .any(|p| state.values.contains_key(&p.key()) && !state.errors.contains_key(&p.key()));
        let has_negative_code = probes
            .get(&state.device.did)
            .is_some_and(|probe| probe.reading_codes.values().any(|&code| code < 0))
            || state.errors.values().any(|e| {
                e.strip_prefix("设备返回 ")
                    .and_then(|s| s.parse::<i64>().ok())
                    .is_some_and(|c| c < 0)
            });
        if !has_any_valid && has_negative_code {
            proto_models.insert(sanitize_model(&state.device.model));
        }
    }
    if !proto_models.is_empty() {
        hints.push(LocalEnvironmentHint {
            kind: LocalEnvironmentHintKind::ProtocolAdaptationNeeded {
                models: proto_models.into_iter().collect(),
            },
        });
    }

    // 4. All imported devices have loaded specs, yet none map to Apple Home (e.g. only a passive Bluetooth gateway).
    let has_pending_specs = states.iter().any(|s| !s.spec.is_loaded());
    let has_supported_home_device = states.iter().any(crate::mapping::maps_to_home);
    if !has_pending_specs && !has_supported_home_device {
        let passive_gateway_count = states
            .iter()
            .filter(|s| s.spec.is_passive_gateway())
            .count();
        let skipped_bluetooth_count = engine
            .store
            .config()
            .skipped
            .iter()
            .filter(|s| {
                matches!(
                    s.reason.as_str(),
                    "bluetooth" | "bluetoothMesh" | "gatewaySubdevice"
                )
            })
            .count();
        hints.push(LocalEnvironmentHint {
            kind: LocalEnvironmentHintKind::NoBridgeableHomeKitDevices {
                passive_gateway_count,
                skipped_bluetooth_count,
            },
        });
    }

    hints
}
