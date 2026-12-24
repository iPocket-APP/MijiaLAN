use super::{HomeKit, Request};
use crate::{crypto, diagnostics::timestamp};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HomeResult {
    Added,
    AlreadyInAnotherHome,
    OtherError,
}

impl HomeResult {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::AlreadyInAnotherHome => "alreadyInAnotherHome",
            Self::OtherError => "otherError",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupAttempt {
    pub started_at: String,
    pub was_running: bool,
    pub was_paired: bool,
    pub home_result: Option<HomeResult>,
    pub home_result_at: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Handshake {
    at: String,
    phase: &'static str,
    request_step: Option<u8>,
    response_step: Option<u8>,
    outcome: &'static str,
    protocol_error: Option<u8>,
}

/// Retention buckets ensure routine reconnects, secondary-controller (home hub) traffic, and rejected
/// `/pair-setup` retries (such as `alreadyPaired`) cannot evict completed Pair-Setup or its linked
/// `Pair-Verify` / `GET /accessories` evidence before diagnostics export.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RetentionBucket {
    CompletedPairSetup,
    PairSetup,
    LinkedVerifyWithAccessories,
    LinkedVerify,
    Other,
}

impl RetentionBucket {
    pub const ALL: [Self; 5] = [
        Self::CompletedPairSetup,
        Self::PairSetup,
        Self::LinkedVerifyWithAccessories,
        Self::LinkedVerify,
        Self::Other,
    ];

    pub const fn limit(self) -> usize {
        match self {
            Self::CompletedPairSetup => 8,
            Self::PairSetup => 16,
            Self::LinkedVerifyWithAccessories => 12,
            Self::LinkedVerify => 12,
            Self::Other => 24,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairSetupExchange {
    pub at: String,
    pub request_step: Option<u8>,
    pub response_step: Option<u8>,
    pub outcome: &'static str,
    pub protocol_error: Option<u8>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDiagnostic {
    pub connection: u64,
    pub accepted_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    pub close_error: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pair_setup: Option<PairSetupExchange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_pair_setup: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verifies_pair_setup_on_connection: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypted_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accessory_database_status: Option<u16>,
    pub retention_bucket: RetentionBucket,
}

impl ConnectionDiagnostic {
    fn new(connection: u64, accepted_at: String) -> Self {
        Self {
            connection,
            accepted_at,
            closed_at: None,
            close_error: false,
            pair_setup: None,
            completed_pair_setup: None,
            verifies_pair_setup_on_connection: None,
            encrypted_at: None,
            accessory_database_status: None,
            retention_bucket: RetentionBucket::Other,
        }
    }

    fn recompute_bucket(&mut self) {
        self.retention_bucket = if self.completed_pair_setup.is_some() {
            RetentionBucket::CompletedPairSetup
        } else if self.pair_setup.is_some() {
            RetentionBucket::PairSetup
        } else if self.verifies_pair_setup_on_connection.is_some() {
            if self.accessory_database_status.is_some() {
                RetentionBucket::LinkedVerifyWithAccessories
            } else {
                RetentionBucket::LinkedVerify
            }
        } else {
            RetentionBucket::Other
        };
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingDiagnostics {
    pub setup_attempt: Option<SetupAttempt>,
    recent_handshakes: VecDeque<Handshake>,
    pub recent_connections: Vec<ConnectionDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_stage: Option<&'static str>,
    accepted_connections: u64,
    active_connections: usize,
    connection_errors: u64,
    bonjour_announcements: u64,
    bonjour_errors: u64,
    bonjour_observation: Discovery,
    findings: Vec<&'static str>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Discovery {
    outcome: &'static str,
    address_count: usize,
    port_matches: Option<bool>,
    flags_match: Option<bool>,
    configuration_number: Option<u16>,
    state_number: Option<u16>,
}

impl Discovery {
    fn new(outcome: &'static str) -> Self {
        Self {
            outcome,
            address_count: 0,
            port_matches: None,
            flags_match: None,
            configuration_number: None,
            state_number: None,
        }
    }
}

#[derive(Default)]
pub(super) struct Trace {
    attempt: Option<SetupAttempt>,
    recent: VecDeque<Handshake>,
    next_connection_seq: u64,
    active: BTreeMap<u64, ConnectionDiagnostic>,
    closed: Vec<ConnectionDiagnostic>,
    paired_controllers: VecDeque<(String, u64)>,
    accepted_connections: u64,
    connection_errors: u64,
    bonjour_announcements: u64,
    bonjour_errors: u64,
}

pub(super) fn exchange(request: &Request) -> Option<(&'static str, Option<u8>)> {
    let phase = match (request.method.as_str(), request.target.as_str()) {
        ("POST", "/pair-setup") => "setup",
        ("POST", "/pair-verify") => "verify",
        _ => return None,
    };
    let step = crypto::parse(&request.body)
        .ok()
        .and_then(|fields| crypto::field(&fields, 6).ok()?.first().copied());
    Some((phase, step))
}

impl Trace {
    pub(super) fn handshake(
        &mut self,
        conn_id: u64,
        phase: &'static str,
        step: Option<u8>,
        response: Option<&[u8]>,
    ) {
        let fields = response.and_then(|response| {
            let end = response.windows(4).position(|bytes| bytes == b"\r\n\r\n")?;
            crypto::parse(&response[end + 4..]).ok()
        });
        let byte = |tag| {
            fields
                .as_ref()
                .and_then(|fields| crypto::field(fields, tag).ok()?.first().copied())
        };
        let error = byte(7);
        let response_step = byte(6);
        let outcome = if error.is_some() || response_step.is_none() {
            "rejected"
        } else if (phase == "setup" && response_step == Some(6))
            || (phase == "verify" && response_step == Some(4))
        {
            "completed"
        } else {
            "accepted"
        };
        let now = timestamp(SystemTime::now());
        if self.recent.len() == 48 {
            // Never evict a completed setup handshake in favor of routine verify/rejected traffic.
            if let Some(pos) = self
                .recent
                .iter()
                .position(|h| !(h.phase == "setup" && h.outcome == "completed"))
            {
                self.recent.remove(pos);
            } else {
                self.recent.pop_front();
            }
        }
        self.recent.push_back(Handshake {
            at: now.clone(),
            phase,
            request_step: step,
            response_step,
            outcome,
            protocol_error: error,
        });
        if phase == "setup"
            && let Some(conn) = self.active.get_mut(&conn_id)
        {
            conn.pair_setup = Some(PairSetupExchange {
                at: now.clone(),
                request_step: step,
                response_step,
                outcome,
                protocol_error: error,
            });
            if outcome == "completed" {
                conn.completed_pair_setup = Some(now);
            }
            conn.recompute_bucket();
        }
    }

    pub(super) fn record_pair_setup_completed(&mut self, conn_id: u64, controller_id: &str) {
        let Some(seq) = self.active.get(&conn_id).map(|c| c.connection) else {
            return;
        };
        self.paired_controllers
            .retain(|(existing, _)| existing != controller_id);
        if self.paired_controllers.len() >= RetentionBucket::CompletedPairSetup.limit() {
            self.paired_controllers.pop_front();
        }
        self.paired_controllers
            .push_back((controller_id.to_owned(), seq));
    }

    pub(super) fn record_pair_verify_completed(&mut self, conn_id: u64, controller_id: &str) {
        let linked_seq = self
            .paired_controllers
            .iter()
            .rev()
            .find(|(id, _)| id == controller_id)
            .map(|(_, seq)| *seq);
        if let Some(conn) = self.active.get_mut(&conn_id) {
            conn.encrypted_at = Some(timestamp(SystemTime::now()));
            if linked_seq.is_some() {
                conn.verifies_pair_setup_on_connection = linked_seq;
            }
            conn.recompute_bucket();
        }
    }

    pub(super) fn record_accessory_database(&mut self, conn_id: u64, status: u16) {
        if let Some(conn) = self.active.get_mut(&conn_id) {
            conn.accessory_database_status = Some(status);
            conn.recompute_bucket();
        }
    }

    pub(super) fn connection_accepted(&mut self, conn_id: u64) {
        self.accepted_connections += 1;
        self.next_connection_seq += 1;
        let seq = self.next_connection_seq;
        self.active.insert(
            conn_id,
            ConnectionDiagnostic::new(seq, timestamp(SystemTime::now())),
        );
    }

    pub(super) fn connection_closed(&mut self, conn_id: u64, had_error: bool) {
        if had_error {
            self.connection_errors += 1;
        }
        let Some(mut conn) = self.active.remove(&conn_id) else {
            return;
        };
        conn.closed_at = Some(timestamp(SystemTime::now()));
        conn.close_error = had_error;
        conn.recompute_bucket();
        let bucket = conn.retention_bucket;
        let same_bucket_count = self
            .closed
            .iter()
            .filter(|c| c.retention_bucket == bucket)
            .count();
        if same_bucket_count >= bucket.limit()
            && let Some(oldest) = self
                .closed
                .iter()
                .position(|c| c.retention_bucket == bucket)
        {
            self.closed.remove(oldest);
        }
        self.closed.push(conn);
    }

    fn snapshot_connections(&self) -> Vec<ConnectionDiagnostic> {
        let mut active_sorted: Vec<_> = self.active.values().cloned().collect();
        active_sorted.sort_by_key(|c| c.connection);
        let mut bounded_active = Vec::new();
        for bucket in RetentionBucket::ALL {
            let matching: Vec<_> = active_sorted
                .iter()
                .filter(|c| c.retention_bucket == bucket)
                .cloned()
                .collect();
            let skip = matching.len().saturating_sub(bucket.limit());
            bounded_active.extend(matching.into_iter().skip(skip));
        }
        let mut all = self.closed.clone();
        all.extend(bounded_active);
        all.sort_by_key(|c| c.connection);
        all
    }

    pub(super) fn advertised(&mut self) {
        self.bonjour_announcements += 1;
    }
    pub(super) fn advertisement_error(&mut self) {
        self.bonjour_errors += 1;
    }
    pub(super) fn clear_advertisement(&mut self) {
        self.bonjour_announcements = 0;
        self.bonjour_errors = 0;
    }
}

fn evaluate_attempt_stage(
    attempt: &SetupAttempt,
    connections: &[ConnectionDiagnostic],
) -> &'static str {
    let completed_setups: Vec<_> = connections
        .iter()
        .filter(|c| {
            c.completed_pair_setup
                .as_ref()
                .is_some_and(|at| at >= &attempt.started_at)
        })
        .collect();
    if let Some(setup) = completed_setups.last() {
        let linked: Vec<_> = connections
            .iter()
            .filter(|c| {
                c.verifies_pair_setup_on_connection == Some(setup.connection)
                    && c.encrypted_at
                        .as_ref()
                        .is_some_and(|at| at >= &attempt.started_at)
            })
            .collect();
        if linked
            .iter()
            .any(|c| c.accessory_database_status == Some(200))
        {
            return "accessoryDatabaseSubmittedToSocket";
        }
        if !linked.is_empty() {
            return "pairVerifyCompletedWithoutAccessoryList";
        }
        return "setupCompletedWithoutVerifiedSession";
    }
    let setups: Vec<_> = connections
        .iter()
        .filter_map(|c| c.pair_setup.as_ref())
        .filter(|s| s.at >= attempt.started_at)
        .collect();
    if let Some(last) = setups.last() {
        return if last.outcome == "rejected" {
            "pairSetupRejected"
        } else {
            "pairSetupDidNotComplete"
        };
    }
    if connections
        .iter()
        .any(|c| c.accepted_at >= attempt.started_at)
    {
        "tcpAcceptedWithoutPairSetup"
    } else {
        "noSetupOrNewTCPObserved"
    }
}

impl HomeKit {
    pub fn begin_setup_diagnostics(&self) {
        let info = self.info();
        self.trace.lock().unwrap().attempt = Some(SetupAttempt {
            started_at: timestamp(SystemTime::now()),
            was_running: info.running,
            was_paired: info.paired,
            home_result: None,
            home_result_at: None,
        });
    }

    pub fn setup_attempt(&self) -> Option<SetupAttempt> {
        self.trace.lock().unwrap().attempt.clone()
    }

    pub fn record_home_result(&self, result: HomeResult) {
        if let Some(attempt) = &mut self.trace.lock().unwrap().attempt {
            attempt.home_result = Some(result);
            attempt.home_result_at = Some(timestamp(SystemTime::now()));
        }
    }

    pub fn pairing_diagnostics(&self, browse: bool) -> PairingDiagnostics {
        let running = self.running.lock().unwrap().clone();
        let observation = match &running {
            Some(shared) if browse && shared.announced => {
                let (device_id, port, paired) = {
                    let identity = shared.identity.lock().unwrap();
                    (
                        identity.device_id.clone(),
                        identity.port,
                        !identity.pairings.is_empty(),
                    )
                };
                let observed = observe(&device_id, port, paired);
                if self
                    .running
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(shared, current))
                {
                    observed
                } else {
                    Discovery::new("listenerChanged")
                }
            }
            Some(shared) if shared.announced => Discovery::new("notChecked"),
            Some(_) => Discovery::new("disabled"),
            None => Discovery::new("stopped"),
        };
        let active = running
            .as_ref()
            .map_or(0, |shared| shared.connections.lock().unwrap().len());
        let trace = self.trace.lock().unwrap();
        let recent_connections = trace.snapshot_connections();
        let mut findings = Vec::new();
        match observation.outcome {
            "notFound" => findings.push("bonjourNotObserved"),
            "browseFailed" => findings.push("bonjourBrowseFailed"),
            _ if observation.port_matches == Some(false)
                || observation.flags_match == Some(false) =>
            {
                findings.push("bonjourRecordDoesNotMatchListener");
            }
            _ => {}
        }
        let attempt_stage = trace
            .attempt
            .as_ref()
            .map(|attempt| evaluate_attempt_stage(attempt, &recent_connections));
        if let Some(stage) = attempt_stage {
            match stage {
                "accessoryDatabaseSubmittedToSocket"
                | "pairVerifyCompletedWithoutAccessoryList"
                | "setupCompletedWithoutVerifiedSession" => findings.push("pairSetupCompleted"),
                "pairSetupRejected" => findings.push("pairSetupRejected"),
                "pairSetupDidNotComplete" => findings.push("pairSetupIncomplete"),
                _ => findings.push("noPairSetupObserved"),
            }
        }
        PairingDiagnostics {
            setup_attempt: trace.attempt.clone(),
            recent_handshakes: trace.recent.clone(),
            recent_connections,
            attempt_stage,
            accepted_connections: trace.accepted_connections,
            active_connections: active,
            connection_errors: trace.connection_errors,
            bonjour_announcements: trace.bonjour_announcements,
            bonjour_errors: trace.bonjour_errors,
            bonjour_observation: observation,
            findings,
        }
    }
}

fn observe(device_id: &str, port: u16, paired: bool) -> Discovery {
    const KIND: &str = "_hap._tcp.local.";
    let Ok(daemon) = ServiceDaemon::new() else {
        return Discovery::new("browseFailed");
    };
    let result = (|| {
        let Ok(events) = daemon.browse(KIND) else {
            return Discovery::new("browseFailed");
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut last_match = None;
        while let Ok(event) = events.recv_deadline(deadline) {
            if let ServiceEvent::ServiceResolved(service) = event
                && service.get_property_val_str("id") == Some(device_id)
            {
                let port_matches = service.get_port() == port;
                let flags_match =
                    service.get_property_val_str("sf") == Some(if paired { "0" } else { "1" });
                let result = Discovery {
                    outcome: "observed",
                    address_count: service.get_addresses().len(),
                    port_matches: Some(port_matches),
                    flags_match: Some(flags_match),
                    configuration_number: service
                        .get_property_val_str("c#")
                        .and_then(|value| value.parse().ok()),
                    state_number: service
                        .get_property_val_str("s#")
                        .and_then(|value| value.parse().ok()),
                };
                if port_matches && flags_match {
                    return result;
                }
                last_match = Some(result);
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        last_match.unwrap_or_else(|| Discovery::new("notFound"))
    })();
    let _ = daemon.shutdown();
    result
}
