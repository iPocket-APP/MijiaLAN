//! Login lifetime is independent of a popup view; hiding the menu-bar panel never cancels an import.
use crate::{Engine, cloud};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone)]
pub enum Progress {
    Idle,
    Fetching,
    Waiting(cloud::Ticket),
    Importing,
    ChooseHome {
        homes: Vec<cloud::CloudHome>,
        total_devices: usize,
    },
    Done(String),
    Failed(String),
}
struct PendingImport {
    snapshot: cloud::CloudImportSnapshot,
    session_to_remember: Option<cloud::Session>,
    bridged: bool,
}
struct State {
    generation: u64,
    cancel: Arc<AtomicBool>,
    progress: Progress,
    session_to_remember: Option<cloud::Session>,
    pending_import: Option<PendingImport>,
    saved_region: Option<String>,
    saved_revision: u64,
}

enum Login {
    Scan {
        region: String,
        offer_remember: bool,
    },
    Saved,
}
pub struct ImportJob(Mutex<State>);
impl Default for ImportJob {
    fn default() -> Self {
        Self(Mutex::new(State {
            generation: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Progress::Idle,
            session_to_remember: None,
            pending_import: None,
            saved_region: None,
            saved_revision: 0,
        }))
    }
}
impl ImportJob {
    pub fn snapshot(&self) -> Progress {
        self.0.lock().unwrap().progress.clone()
    }
    pub fn busy(&self) -> bool {
        matches!(
            self.snapshot(),
            Progress::Fetching | Progress::Waiting(_) | Progress::Importing
        )
    }
    pub fn cancel(&self) {
        let mut state = self.0.lock().unwrap();
        state.cancel.store(true, Ordering::Relaxed);
        state.generation += 1;
        state.progress = Progress::Idle;
        state.session_to_remember = None;
        state.pending_import = None;
    }
    fn set(&self, generation: u64, progress: Progress) {
        let mut state = self.0.lock().unwrap();
        if generation == state.generation {
            state.progress = progress;
        }
    }
    pub fn take_finished(&self) -> Option<std::result::Result<String, String>> {
        let mut state = self.0.lock().unwrap();
        let result = match &state.progress {
            Progress::Done(text) => Some(Ok(text.clone())),
            Progress::Failed(error) => Some(Err(error.clone())),
            _ => None,
        };
        if result.is_some() {
            state.progress = Progress::Idle;
        }
        result
    }
    pub fn start(self: &Arc<Self>, engine: Arc<Engine>, region: String) {
        self.start_with_default(
            engine,
            Login::Scan {
                region,
                offer_remember: true,
            },
            true,
            true,
        );
    }

    #[cfg(target_os = "linux")]
    pub fn start_unbridged(self: &Arc<Self>, engine: Arc<Engine>, region: String) {
        self.start_with_default(
            engine,
            Login::Scan {
                region,
                offer_remember: false,
            },
            false,
            false,
        );
    }

    pub fn reimport(self: &Arc<Self>, engine: Arc<Engine>) {
        self.start_with_default(engine, Login::Saved, true, true);
    }

    pub fn select_home(&self, engine: &Engine, home_id: Option<String>) {
        let pending = {
            let mut state = self.0.lock().unwrap();
            let Some(pending) = state.pending_import.take() else {
                return;
            };
            state.progress = Progress::Importing;
            pending
        };
        let result = pending
            .snapshot
            .apply(engine, home_id.as_deref(), pending.bridged);
        let mut state = self.0.lock().unwrap();
        state.progress = match result {
            Ok(report) => {
                state.session_to_remember = pending.session_to_remember;
                Progress::Done(summarize_import_report(&report))
            }
            Err(error) => Progress::Failed(error.to_string()),
        };
    }

    pub fn can_remember(&self) -> bool {
        self.0.lock().unwrap().session_to_remember.is_some()
    }

    pub fn saved_region(&self) -> Option<String> {
        self.0.lock().unwrap().saved_region.clone()
    }

    pub fn load_remembered(&self, engine: &Engine) -> crate::Result<()> {
        if engine.is_demo() {
            return Ok(());
        }
        let saved_revision = self.0.lock().unwrap().saved_revision;
        let session = cloud::Session::load(&engine.store.vault)?;
        let mut state = self.0.lock().unwrap();
        if state.saved_revision == saved_revision {
            state.saved_region = session.map(|login| login.region().to_owned());
        }
        Ok(())
    }

    pub fn remember(&self, engine: &Engine) -> crate::Result<()> {
        let mut state = self.0.lock().unwrap();
        if let Some(session) = &state.session_to_remember {
            session.remember(&engine.store.vault)?;
            state.saved_region = Some(session.region().to_owned());
            state.session_to_remember = None;
            state.saved_revision += 1;
            state.progress = Progress::Done(if crate::localization::english() {
                "Xiaomi Home login saved".into()
            } else {
                "米家登录已保存".into()
            });
        }
        Ok(())
    }

    pub fn forget(&self, engine: &Engine) -> crate::Result<()> {
        let mut state = self.0.lock().unwrap();
        cloud::Session::forget(&engine.store.vault)?;
        state.cancel.store(true, Ordering::Relaxed);
        state.generation += 1;
        state.saved_region = None;
        state.saved_revision += 1;
        state.session_to_remember = None;
        state.progress = Progress::Idle;
        Ok(())
    }

    fn forget_expired_login(&self, generation: u64, engine: &Engine) -> crate::Result<()> {
        cloud::Session::forget(&engine.store.vault)?;
        let mut state = self.0.lock().unwrap();
        if state.generation == generation {
            state.saved_region = None;
            state.saved_revision += 1;
        }
        Ok(())
    }

    fn start_with_default(
        self: &Arc<Self>,
        engine: Arc<Engine>,
        login: Login,
        bridged: bool,
        allow_home_selection: bool,
    ) {
        self.start_with_backend(engine, login, bridged, allow_home_selection, RealCloud);
    }

    fn start_with_backend<B: CloudBackend>(
        self: &Arc<Self>,
        engine: Arc<Engine>,
        login: Login,
        bridged: bool,
        allow_home_selection: bool,
        backend: B,
    ) {
        if engine.is_demo() {
            self.0.lock().unwrap().progress =
                Progress::Failed("请启动正式模式后扫码导入设备".into());
            return;
        }
        let (generation, cancel) = {
            let mut state = self.0.lock().unwrap();
            state.cancel.store(true, Ordering::Relaxed);
            state.generation += 1;
            state.cancel = Arc::new(AtomicBool::new(false));
            state.session_to_remember = None;
            state.pending_import = None;
            state.progress = if matches!(login, Login::Saved) {
                Progress::Importing
            } else {
                Progress::Fetching
            };
            (state.generation, state.cancel.clone())
        };
        let job = self.clone();
        std::thread::spawn(move || {
            enum Finish {
                Done(String, Option<cloud::Session>),
                ChooseHome(PendingImport),
            }
            let result = (|| -> crate::Result<Finish> {
                #[cfg(target_os = "linux")]
                engine.store.vault.prepare_credentials().map_err(|error| {
                    let hint = if crate::localization::english() {
                        "Start and unlock Secret Service in your desktop session, then retry the import."
                    } else {
                        "请在桌面会话中启动并解锁 Secret Service（如 GNOME Keyring 或 KeePassXC），再重试导入。"
                    };
                    crate::Error::Storage(format!("{hint}\n{error}"))
                })?;
                if cancel.load(Ordering::Relaxed) {
                    return Err(crate::Error::Validation("导入已取消".into()));
                }
                let finalize = |snapshot: cloud::CloudImportSnapshot,
                                session_to_remember: Option<cloud::Session>|
                 -> crate::Result<Finish> {
                    if allow_home_selection && snapshot.homes.len() > 1 {
                        return Ok(Finish::ChooseHome(PendingImport {
                            snapshot,
                            session_to_remember,
                            bridged,
                        }));
                    }
                    let report = snapshot.apply(&engine, None, bridged)?;
                    Ok(Finish::Done(
                        summarize_import_report(&report),
                        session_to_remember,
                    ))
                };
                let (region, offer_remember, renewing_login, try_other_regions) = match login {
                    Login::Saved => {
                        if let Some(saved) = cloud::Session::load(&engine.store.vault)? {
                            let region = saved.region().to_owned();
                            match backend.fetch_snapshot(&saved, &cancel, false) {
                                Ok(snapshot) => return finalize(snapshot, None),
                                Err(crate::Error::CloudSessionExpired) => {
                                    if cancel.load(Ordering::Relaxed) {
                                        return Err(crate::Error::Validation("导入已取消".into()));
                                    }
                                    job.forget_expired_login(generation, &engine)?;
                                    job.set(generation, Progress::Fetching);
                                    (region, true, true, false)
                                }
                                Err(error) => return Err(error),
                            }
                        } else {
                            job.forget_expired_login(generation, &engine)?;
                            job.set(generation, Progress::Fetching);
                            ("cn".to_owned(), true, true, true)
                        }
                    }
                    Login::Scan {
                        region,
                        offer_remember,
                    } => (region, offer_remember, false, true),
                };

                let mut ticket = backend.start()?;
                ticket.renewing_login = renewing_login;
                if cancel.load(Ordering::Relaxed) {
                    return Err(crate::Error::Validation("导入已取消".into()));
                }
                job.set(generation, Progress::Waiting(ticket.clone()));
                let mut session = backend.wait(&ticket, &region, &cancel)?;
                if cancel.load(Ordering::Relaxed) {
                    return Err(crate::Error::Validation("导入已取消".into()));
                }
                job.set(generation, Progress::Importing);
                let snapshot = backend.fetch_snapshot(&session, &cancel, try_other_regions)?;
                session.set_region(snapshot.region.clone());
                finalize(snapshot, offer_remember.then_some(session))
            })();
            let mut state = job.0.lock().unwrap();
            if state.generation != generation {
                return;
            }
            state.progress = match result {
                Ok(Finish::Done(text, session)) => {
                    state.session_to_remember = session;
                    Progress::Done(text)
                }
                Ok(Finish::ChooseHome(pending)) => {
                    let homes = pending.snapshot.homes.clone();
                    let total_devices = pending.snapshot.devices.len();
                    state.pending_import = Some(pending);
                    Progress::ChooseHome {
                        homes,
                        total_devices,
                    }
                }
                Err(error) => Progress::Failed(error.to_string()),
            };
        });
    }
}

fn summarize_import_report(report: &cloud::ImportReport) -> String {
    if crate::localization::english() {
        format!(
            "Imported {} devices from {}; skipped {} without LAN credentials or excluded",
            report.imported,
            report.region,
            report.skipped.len()
        )
    } else {
        format!(
            "已从 {} 导入 {} 台设备，跳过 {} 台不可直连或未选中的设备",
            report.region,
            report.imported,
            report.skipped.len()
        )
    }
}

trait CloudBackend: Send + 'static {
    fn start(&self) -> crate::Result<cloud::Ticket>;
    fn wait(
        &self,
        ticket: &cloud::Ticket,
        region: &str,
        cancelled: &AtomicBool,
    ) -> crate::Result<cloud::Session>;
    fn fetch_snapshot(
        &self,
        session: &cloud::Session,
        cancelled: &AtomicBool,
        try_other_regions: bool,
    ) -> crate::Result<cloud::CloudImportSnapshot>;
}

struct RealCloud;

impl CloudBackend for RealCloud {
    fn start(&self) -> crate::Result<cloud::Ticket> {
        cloud::start()
    }
    fn wait(
        &self,
        ticket: &cloud::Ticket,
        region: &str,
        cancelled: &AtomicBool,
    ) -> crate::Result<cloud::Session> {
        cloud::wait(ticket, region, cancelled)
    }
    fn fetch_snapshot(
        &self,
        session: &cloud::Session,
        cancelled: &AtomicBool,
        try_other_regions: bool,
    ) -> crate::Result<cloud::CloudImportSnapshot> {
        session.fetch_import_snapshot(cancelled, try_other_regions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, time::Duration};

    #[derive(Clone)]
    struct StubCloud {
        snapshots: Arc<Mutex<VecDeque<crate::Result<cloud::CloudImportSnapshot>>>>,
        used_tokens: Arc<Mutex<Vec<(String, String, bool)>>>,
        qr_requests: Arc<Mutex<usize>>,
        on_wait: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    fn empty_snapshot(region: &str) -> cloud::CloudImportSnapshot {
        cloud::CloudImportSnapshot {
            region: region.into(),
            homes: vec![],
            devices: vec![],
            skipped: vec![],
        }
    }

    impl CloudBackend for StubCloud {
        fn start(&self) -> crate::Result<cloud::Ticket> {
            *self.qr_requests.lock().unwrap() += 1;
            Ok(cloud::Ticket {
                login_url: "https://account.xiaomi.com/qr".into(),
                poll_url: "https://account.xiaomi.com/lp".into(),
                timeout: Duration::from_secs(60),
                renewing_login: false,
            })
        }
        fn wait(
            &self,
            ticket: &cloud::Ticket,
            region: &str,
            cancelled: &AtomicBool,
        ) -> crate::Result<cloud::Session> {
            assert!(ticket.renewing_login);
            if let Some(hook) = &self.on_wait {
                hook();
            }
            if cancelled.load(Ordering::Relaxed) {
                return Err(crate::Error::Validation("扫码导入已取消".into()));
            }
            Ok(cloud::Session::fixture(region, "scanned-token"))
        }
        fn fetch_snapshot(
            &self,
            session: &cloud::Session,
            _cancelled: &AtomicBool,
            try_other_regions: bool,
        ) -> crate::Result<cloud::CloudImportSnapshot> {
            self.used_tokens.lock().unwrap().push((
                session.service_token().to_owned(),
                session.region().to_owned(),
                try_other_regions,
            ));
            self.snapshots
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(empty_snapshot(session.region())))
        }
    }

    fn wait_until_finished(job: &ImportJob) -> Option<std::result::Result<String, String>> {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if let Some(done) = job.take_finished() {
                return Some(done);
            }
            if matches!(job.snapshot(), Progress::Idle) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("import job timed out");
    }

    #[test]
    fn expired_saved_login_automatically_resumes_via_qr_without_losing_region() {
        let store = Arc::new(crate::Store::memory());
        cloud::Session::fixture("de", "remembered-token")
            .remember(&store.vault)
            .unwrap();
        let engine = Arc::new(Engine::new(store, false));
        let job = Arc::new(ImportJob::default());
        job.load_remembered(&engine).unwrap();
        assert_eq!(job.saved_region().as_deref(), Some("de"));

        let backend = StubCloud {
            snapshots: Arc::new(Mutex::new(VecDeque::from([
                Err(crate::Error::Timeout),
                Err(crate::Error::CloudSessionExpired),
                Ok(empty_snapshot("de")),
            ]))),
            used_tokens: Arc::new(Mutex::new(Vec::new())),
            qr_requests: Arc::new(Mutex::new(0)),
            on_wait: None,
        };

        // A transient failure preserves the remembered login.
        job.start_with_backend(engine.clone(), Login::Saved, true, true, backend.clone());
        assert!(wait_until_finished(&job).unwrap().is_err());
        assert_eq!(job.saved_region().as_deref(), Some("de"));
        assert!(cloud::Session::load(&engine.store.vault).unwrap().is_some());
        assert_eq!(*backend.qr_requests.lock().unwrap(), 0);

        // An expired login clears the stale session, fetches one QR code, and finishes importing.
        job.start_with_backend(engine.clone(), Login::Saved, true, true, backend.clone());
        let outcome = wait_until_finished(&job).unwrap();
        assert!(outcome.is_ok());
        assert_eq!(*backend.qr_requests.lock().unwrap(), 1);
        assert!(job.saved_region().is_none());
        assert!(cloud::Session::load(&engine.store.vault).unwrap().is_none());
        assert!(job.can_remember());
        assert_eq!(
            *backend.used_tokens.lock().unwrap(),
            vec![
                ("remembered-token".into(), "de".into(), false),
                ("remembered-token".into(), "de".into(), false),
                ("scanned-token".into(), "de".into(), false),
            ]
        );
    }

    #[test]
    fn rejected_scanned_renewal_does_not_loop_into_another_qr() {
        let store = Arc::new(crate::Store::memory());
        cloud::Session::fixture("cn", "remembered-token")
            .remember(&store.vault)
            .unwrap();
        let engine = Arc::new(Engine::new(store, false));
        let job = Arc::new(ImportJob::default());
        let backend = StubCloud {
            snapshots: Arc::new(Mutex::new(VecDeque::from([
                Err(crate::Error::CloudSessionExpired),
                Err(crate::Error::CloudSessionExpired),
            ]))),
            used_tokens: Arc::new(Mutex::new(Vec::new())),
            qr_requests: Arc::new(Mutex::new(0)),
            on_wait: None,
        };
        job.start_with_backend(engine, Login::Saved, true, true, backend.clone());
        assert!(wait_until_finished(&job).unwrap().is_err());
        assert_eq!(*backend.qr_requests.lock().unwrap(), 1);
        assert!(!job.can_remember());
    }

    #[test]
    fn multi_home_snapshot_prompts_home_selection_and_filters_devices() {
        let store = Arc::new(crate::Store::memory());
        cloud::Session::fixture("cn", "remembered-token")
            .remember(&store.vault)
            .unwrap();
        let engine = Arc::new(Engine::new(store, false));
        let job = Arc::new(ImportJob::default());
        let valid_token = "00112233445566778899aabbccddeeff";
        let parsed_token = crate::packet::Token::parse(valid_token).unwrap();
        engine
            .import(
                crate::Device {
                    did: "2".into(),
                    name: "老家旧云端灯".into(),
                    model: "yeelink.light.lamp4".into(),
                    host: "192.168.2.10".parse().unwrap(),
                    room: String::new(),
                    port: crate::packet::PORT,
                    bridged: false,
                },
                &parsed_token,
            )
            .unwrap();
        engine
            .store
            .set_device_meta(
                "2",
                crate::store::DeviceMeta {
                    cloud_pid: Some(0),
                    added_via: Some("cloud".into()),
                    spec_type: None,
                    cloud_online: Some(false),
                },
            )
            .unwrap();
        engine
            .import(
                crate::Device {
                    did: "4".into(),
                    name: "老家手动灯".into(),
                    model: "yeelink.light.lamp4".into(),
                    host: "192.168.2.11".parse().unwrap(),
                    room: String::new(),
                    port: crate::packet::PORT,
                    bridged: false,
                },
                &parsed_token,
            )
            .unwrap();
        engine
            .store
            .set_device_meta(
                "4",
                crate::store::DeviceMeta {
                    cloud_pid: None,
                    added_via: Some("manual".into()),
                    spec_type: None,
                    cloud_online: None,
                },
            )
            .unwrap();
        let snapshot = cloud::build_import_snapshot(
            "cn",
            &[
                serde_json::json!({"did":"1","name":"主家灯","model":"yeelink.light.lamp4","token":valid_token,"localip":"192.168.1.10","isOnline":true}),
                serde_json::json!({"did":"2","name":"老家灯","model":"yeelink.light.lamp4","token":valid_token,"localip":"192.168.2.10","isOnline":false}),
                serde_json::json!({"did":"3","name":"蓝牙灯","model":"yeelink.light.ble1","pid":6,"token":valid_token,"localip":"192.168.3.10"}),
                serde_json::json!({"did":"4","name":"老家手动灯","model":"yeelink.light.lamp4","token":valid_token,"localip":"192.168.2.11","isOnline":true}),
            ],
            &serde_json::json!({
                "homelist": [
                    {"id":"home-a","name":"主家","roomlist":[{"name":"客厅","dids":["1"]}]},
                    {"id":"home-b","name":"老家","dids":["2","4"]},
                    {"id":"home-c","name":"只有蓝牙","dids":["3"]}
                ]
            }),
        );
        assert_eq!(snapshot.homes.len(), 2);
        let backend = StubCloud {
            snapshots: Arc::new(Mutex::new(VecDeque::from([Ok(snapshot)]))),
            used_tokens: Arc::new(Mutex::new(Vec::new())),
            qr_requests: Arc::new(Mutex::new(0)),
            on_wait: None,
        };
        job.start_with_backend(engine.clone(), Login::Saved, true, true, backend);
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut prompted = false;
        while std::time::Instant::now() < deadline {
            if let Progress::ChooseHome {
                homes,
                total_devices,
            } = job.snapshot()
            {
                assert_eq!(homes.len(), 2);
                assert_eq!(total_devices, 3);
                prompted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(prompted);
        job.select_home(&engine, Some("home-a".into()));
        assert!(wait_until_finished(&job).unwrap().is_ok());
        let mut dids: Vec<_> = engine
            .store
            .config()
            .devices
            .into_iter()
            .map(|d| d.did)
            .collect();
        dids.sort();
        assert_eq!(dids, vec!["1", "4"]);
        assert_eq!(
            engine.store.device_meta("1").unwrap().cloud_online,
            Some(true)
        );
        let skipped = engine.store.config().skipped;
        assert!(skipped.iter().any(|s| s.reason == "otherHome"));
    }
}
