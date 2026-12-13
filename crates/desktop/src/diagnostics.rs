//! Application-owned diagnostic tasks survive panel dismissal and never send data automatically.
use gpui::{App, ClipboardItem, Global};
use mijialan_core::{Engine, localization::text as t};
use mijialan_homekit::{
    HomeKit,
    diagnostics::{
        ApplicationInfo, Checks, DiagnosticFeedback, UPLOAD_COOLDOWN, UploadError, UploadPlatform,
        UploadReceipt, report_with_checks, suggested_name, upload, upload_with_feedback,
        write_report,
    },
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

pub const SUPPORT_ADDRESS: &str = "contact@ipocket.xyz";

#[derive(Clone, Debug, Default)]
pub enum ExportState {
    #[default]
    Idle,
    Collecting,
    Exported(PathBuf),
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UploadState {
    #[default]
    Idle,
    Sending,
    Sent(UploadReceipt),
    Failed(String),
}

#[derive(Default)]
struct Inner {
    export: ExportState,
    upload: UploadState,
    feedback_upload: UploadState,
    cooldown_until: Option<Instant>,
    copied_code: Option<String>,
    feedback_copied_code: Option<String>,
    clear_feedback_draft: bool,
}

#[derive(Clone)]
pub struct Diagnostics {
    inner: Arc<Mutex<Inner>>,
    engine: Arc<Engine>,
    bridge: Arc<HomeKit>,
}
impl Global for Diagnostics {}
impl Diagnostics {
    pub fn new(engine: Arc<Engine>, bridge: Arc<HomeKit>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner::default())),
            engine,
            bridge,
        }
    }
    pub fn state(&self) -> ExportState {
        self.inner.lock().unwrap().export.clone()
    }
    pub fn upload_state(&self) -> UploadState {
        self.inner.lock().unwrap().upload.clone()
    }
    pub fn copied_code(&self) -> Option<String> {
        self.inner.lock().unwrap().copied_code.clone()
    }
    pub fn feedback_upload_state(&self) -> UploadState {
        self.inner.lock().unwrap().feedback_upload.clone()
    }
    pub fn feedback_copied_code(&self) -> Option<String> {
        self.inner.lock().unwrap().feedback_copied_code.clone()
    }
    pub fn feedback_sending(&self) -> bool {
        matches!(self.feedback_upload_state(), UploadState::Sending)
    }
    pub fn take_feedback_draft_clear(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let should_clear = inner.clear_feedback_draft;
        inner.clear_feedback_draft = false;
        should_clear
    }
    pub fn collecting(&self) -> bool {
        matches!(self.state(), ExportState::Collecting)
    }
    pub fn sending(&self) -> bool {
        matches!(self.upload_state(), UploadState::Sending)
    }
    pub fn busy(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        matches!(inner.export, ExportState::Collecting)
            || matches!(inner.upload, UploadState::Sending)
            || matches!(inner.feedback_upload, UploadState::Sending)
    }
    pub fn cooldown_remaining(&self) -> u64 {
        self.cooldown_remaining_at(Instant::now())
    }
    pub fn cooldown_remaining_at(&self, now: Instant) -> u64 {
        let inner = self.inner.lock().unwrap();
        let Some(until) = inner.cooldown_until else {
            return 0;
        };
        if now >= until {
            return 0;
        }
        let delta = until - now;
        let secs = delta.as_secs();
        if delta.subsec_nanos() > 0 {
            secs + 1
        } else {
            secs.max(1)
        }
    }
    pub fn can_send(&self) -> bool {
        !self.busy() && self.cooldown_remaining() == 0
    }
    pub fn send_button_label(&self) -> String {
        let base = if matches!(self.upload_state(), UploadState::Sent(_)) {
            t("重新发送")
        } else {
            t("发送诊断")
        };
        let remaining = self.cooldown_remaining();
        if remaining > 0 {
            format!("{base} ({remaining}s)")
        } else {
            base
        }
    }
    pub fn feedback_button_label(&self) -> String {
        if self.feedback_sending() {
            return t("正在读取并发送…");
        }
        let base = t("发送反馈与诊断");
        let remaining = self.cooldown_remaining();
        if remaining > 0 {
            format!("{base} ({remaining}s)")
        } else {
            base
        }
    }
    pub fn subtitle(&self) -> String {
        match self.state() {
            ExportState::Idle => t(
                "在线发送仅上传型号、属性状态与家庭错误码，不含自定义名称、实时读数值、凭据或网络地址。",
            ),
            ExportState::Collecting => t("正在收集诊断信息…"),
            ExportState::Exported(path) => format!(
                "{} {}",
                t("已保存"),
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
            ExportState::Failed(error) => format!("{} {error}", t("导出失败：")),
        }
    }
    fn begin_export(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if matches!(inner.export, ExportState::Collecting)
            || matches!(inner.upload, UploadState::Sending)
            || matches!(inner.feedback_upload, UploadState::Sending)
        {
            return false;
        }
        inner.export = ExportState::Collecting;
        true
    }
    fn begin_upload_at(&self, now: Instant) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if matches!(inner.export, ExportState::Collecting)
            || matches!(inner.upload, UploadState::Sending)
            || matches!(inner.feedback_upload, UploadState::Sending)
        {
            return false;
        }
        if inner.cooldown_until.is_some_and(|until| now < until) {
            return false;
        }
        inner.upload = UploadState::Sending;
        inner.copied_code = None;
        true
    }
    fn begin_feedback_upload_at(&self, now: Instant) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if matches!(inner.export, ExportState::Collecting)
            || matches!(inner.upload, UploadState::Sending)
            || matches!(inner.feedback_upload, UploadState::Sending)
        {
            return false;
        }
        if inner.cooldown_until.is_some_and(|until| now < until) {
            return false;
        }
        inner.feedback_upload = UploadState::Sending;
        inner.feedback_copied_code = None;
        true
    }
    fn finish_upload_at(&self, result: Result<UploadReceipt, UploadError>, now: Instant) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let mut armed_cooldown = false;
        match result {
            Ok(receipt) => {
                inner.cooldown_until = Some(now + UPLOAD_COOLDOWN);
                inner.upload = UploadState::Sent(receipt);
                armed_cooldown = true;
            }
            Err(error) => {
                if let UploadError::RateLimited(retry_after) = &error {
                    let secs = retry_after
                        .unwrap_or(UPLOAD_COOLDOWN.as_secs())
                        .clamp(1, 3600);
                    inner.cooldown_until = Some(now + Duration::from_secs(secs));
                    armed_cooldown = true;
                }
                inner.upload = UploadState::Failed(error.to_string());
            }
        }
        armed_cooldown
    }
    fn finish_feedback_upload_at(
        &self,
        result: Result<UploadReceipt, UploadError>,
        now: Instant,
    ) -> (bool, bool) {
        let mut inner = self.inner.lock().unwrap();
        let mut armed_cooldown = false;
        let mut succeeded = false;
        match result {
            Ok(receipt) => {
                inner.cooldown_until = Some(now + UPLOAD_COOLDOWN);
                inner.feedback_upload = UploadState::Sent(receipt);
                inner.clear_feedback_draft = true;
                armed_cooldown = true;
                succeeded = true;
            }
            Err(error) => {
                if let UploadError::RateLimited(retry_after) = &error {
                    let secs = retry_after
                        .unwrap_or(UPLOAD_COOLDOWN.as_secs())
                        .clamp(1, 3600);
                    inner.cooldown_until = Some(now + Duration::from_secs(secs));
                    armed_cooldown = true;
                }
                inner.feedback_upload = UploadState::Failed(error.to_string());
            }
        }
        (armed_cooldown, succeeded)
    }
}

pub fn logs_directory() -> anyhow::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    return directories::BaseDirs::new()
        .map(|base| base.home_dir().join("Library/Logs/MijiaLAN Rust"))
        .ok_or_else(|| anyhow::anyhow!("Cannot locate the user log directory"));
    #[cfg(not(target_os = "macos"))]
    directories::ProjectDirs::from("xyz", "iPocket", "MijiaLAN Rust")
        .map(|project| project.data_local_dir().join("Logs"))
        .ok_or_else(|| anyhow::anyhow!("Cannot locate the user log directory"))
}

pub fn application_info() -> ApplicationInfo {
    #[allow(unused_mut)]
    let mut info = ApplicationInfo::default();
    #[cfg(target_os = "macos")]
    {
        use objc2::{msg_send, rc::Retained};
        use objc2_foundation::{NSBundle, NSProcessInfo, NSString};
        let bundle = NSBundle::mainBundle();
        for (key, field) in [
            ("CFBundleShortVersionString", &mut info.version),
            ("CFBundleVersion", &mut info.build),
        ] {
            let value: Option<Retained<NSString>> = unsafe {
                msg_send![&*bundle, objectForInfoDictionaryKey: &*NSString::from_str(key)]
            };
            if let Some(value) = value {
                *field = value.to_string();
            }
        }
        info.os_version = NSProcessInfo::processInfo()
            .operatingSystemVersionString()
            .to_string();
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(file) = std::env::current_exe()
            .ok()
            .and_then(|exe| {
                exe.parent()
                    .map(|parent| parent.join("mijialan-update.json"))
            })
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok())
        {
            info.build = file["build"]
                .as_u64()
                .map(|value| value.to_string())
                .unwrap_or_default();
        }
    }
    info
}

pub fn mailto_url(subject: &str, body: &str) -> url::Url {
    let mut url =
        url::Url::parse(&format!("mailto:{SUPPORT_ADDRESS}")).expect("fixed support address");
    url.query_pairs_mut()
        .append_pair("subject", subject)
        .append_pair("body", body);
    // mailto uses URI encoding (RFC 6068), not form encoding: spaces must be %20.
    // Literal plus signs have already become %2B and remain intact.
    let query = url.query().map(|query| query.replace('+', "%20"));
    url.set_query(query.as_deref());
    url
}

#[cfg(target_os = "macos")]
fn compose_with_attachment(path: &Path, subject: &str, body: &str) -> bool {
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{NSSharingService, NSSharingServiceNameComposeEmail};
    use objc2_foundation::{NSArray, NSString, NSURL};
    if objc2::MainThreadMarker::new().is_none() {
        return false;
    }
    let Some(service) =
        NSSharingService::sharingServiceNamed(unsafe { NSSharingServiceNameComposeEmail })
    else {
        return false;
    };
    let body = NSString::from_str(body);
    let file = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let items = NSArray::<AnyObject>::from_slice(&[&body, &file]);
    // Both items implement NSPasteboardWriting, as required by NSSharingService.
    if !unsafe { service.canPerformWithItems(Some(&items)) } {
        return false;
    }
    let recipient = NSString::from_str(SUPPORT_ADDRESS);
    service.setRecipients(Some(&NSArray::from_slice(&[&*recipient])));
    service.setSubject(Some(&NSString::from_str(subject)));
    unsafe {
        service.performWithItems(&items);
    }
    true
}

fn deliver(path: &Path, email: bool, info: &ApplicationInfo, cx: &mut App) {
    if email {
        let subject = format!(
            "MijiaLAN Rust {} ({}) · {}",
            info.version,
            info.build,
            t("诊断信息")
        );
        let body = t("请描述遇到的问题，例如哪台设备在家庭中显示警告：");
        #[cfg(target_os = "macos")]
        if compose_with_attachment(
            path,
            &subject,
            &format!("{body}\n\n{}", t("诊断文件已作为附件添加。")),
        ) {
            return;
        }
        let body = format!(
            "{body}\n\n{}\n{}",
            t("请手动添加刚导出的诊断文件："),
            path.display()
        );
        cx.open_url(mailto_url(&subject, &body).as_str());
    }
    cx.reveal_path(path);
}

pub fn reveal(cx: &mut App) {
    if let ExportState::Exported(path) = cx.global::<Diagnostics>().state() {
        cx.reveal_path(&path);
    }
}

pub fn export(cx: &mut App, email: bool) {
    export_with_checks(cx, email, Checks::default());
}

pub fn export_with_checks(cx: &mut App, email: bool, checks: Checks) {
    let diagnostics = cx.global::<Diagnostics>().clone();
    let info = application_info();
    if email
        && let ExportState::Exported(path) = diagnostics.state()
        && path.is_file()
    {
        deliver(&path, true, &info, cx);
        return;
    }
    if !diagnostics.begin_export() {
        return;
    }
    cx.refresh_windows();
    let engine = diagnostics.engine.clone();
    let bridge = diagnostics.bridge.clone();
    let metadata = info.clone();
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                let now = SystemTime::now();
                let value = report_with_checks(&engine, &bridge, &metadata, now, checks);
                let path = logs_directory()?.join(suggested_name(now));
                write_report(&path, &value)
            })
            .await;
        let _ = cx.update(|cx| {
            match result {
                Ok(path) => {
                    diagnostics.inner.lock().unwrap().export = ExportState::Exported(path.clone());
                    deliver(&path, email, &info, cx);
                }
                Err(error) => {
                    diagnostics.inner.lock().unwrap().export = ExportState::Failed(
                        mijialan_homekit::diagnostics::redact(&error.to_string()),
                    )
                }
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

pub fn copy_code(code: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
    if cx.has_global::<Diagnostics>() {
        cx.global::<Diagnostics>().inner.lock().unwrap().copied_code = Some(code);
        cx.refresh_windows();
    }
}

pub fn copy_feedback_code(code: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
    if cx.has_global::<Diagnostics>() {
        cx.global::<Diagnostics>()
            .inner
            .lock()
            .unwrap()
            .feedback_copied_code = Some(code);
        cx.refresh_windows();
    }
}

pub fn send_feedback(
    feedback: DiagnosticFeedback,
    on_sent: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) {
    let clean = feedback.sanitized();
    if clean.is_empty() {
        return;
    }
    let diagnostics = cx.global::<Diagnostics>().clone();
    if !diagnostics.begin_feedback_upload_at(Instant::now()) {
        return;
    }
    cx.refresh_windows();
    let engine = diagnostics.engine.clone();
    let bridge = diagnostics.bridge.clone();
    let metadata = application_info();
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                upload_with_feedback(
                    &engine,
                    &bridge,
                    &metadata,
                    UploadPlatform::current_desktop(),
                    Some(&clean),
                    None,
                )
            })
            .await;
        let (armed, succeeded) = diagnostics.finish_feedback_upload_at(result, Instant::now());
        let _ = cx.update(|cx| {
            if succeeded {
                on_sent(cx);
            }
            cx.refresh_windows();
        });
        if armed {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let remaining = diagnostics.cooldown_remaining();
                if cx.update(|cx| cx.refresh_windows()).is_err() || remaining == 0 {
                    break;
                }
            }
        }
    })
    .detach();
}

pub fn send(cx: &mut App) {
    let diagnostics = cx.global::<Diagnostics>().clone();
    if !diagnostics.begin_upload_at(Instant::now()) {
        return;
    }
    cx.refresh_windows();
    let engine = diagnostics.engine.clone();
    let bridge = diagnostics.bridge.clone();
    let metadata = application_info();
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                upload(
                    &engine,
                    &bridge,
                    &metadata,
                    UploadPlatform::current_desktop(),
                    None,
                )
            })
            .await;
        let armed = diagnostics.finish_upload_at(result, Instant::now());
        let _ = cx.update(|cx| cx.refresh_windows());
        if armed {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let remaining = diagnostics.cooldown_remaining();
                if cx.update(|cx| cx.refresh_windows()).is_err() || remaining == 0 {
                    break;
                }
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_ownership_is_independent_of_a_panel_and_prevents_duplicate_exports() {
        let engine = Arc::new(Engine::demo());
        let service = Diagnostics::new(engine.clone(), Arc::new(HomeKit::new(engine)));
        let retained = service.clone();
        assert!(service.begin_export());
        assert!(!retained.begin_export());
        assert!(!retained.begin_upload_at(Instant::now()));
        drop(service);
        assert!(retained.collecting());
        retained.inner.lock().unwrap().export = ExportState::Exported("report.json".into());
        assert!(matches!(retained.state(), ExportState::Exported(_)));
    }
    #[test]
    fn one_minute_upload_cooldown_blocks_repeat_sends_until_elapsed() {
        let engine = Arc::new(Engine::demo());
        let service = Diagnostics::new(engine.clone(), Arc::new(HomeKit::new(engine)));
        let start = Instant::now();
        assert!(service.begin_upload_at(start));
        assert!(!service.begin_upload_at(start + Duration::from_secs(1)));

        let armed = service.finish_upload_at(
            Ok(UploadReceipt {
                code: "MJ-TEST-2345".into(),
                expires_at: None,
                retention_days: Some(30),
            }),
            start,
        );
        assert!(armed);
        assert_eq!(
            service.cooldown_remaining_at(start + Duration::from_millis(100)),
            60
        );
        assert_eq!(
            service.cooldown_remaining_at(start + Duration::from_secs(35)),
            25
        );
        assert!(!service.begin_upload_at(start + Duration::from_secs(59)));
        assert_eq!(
            service.cooldown_remaining_at(start + Duration::from_secs(60)),
            0
        );
        assert!(service.begin_upload_at(start + Duration::from_secs(60)));

        // Server 429 Retry-After also arms the client cooldown.
        let rate_start = start + Duration::from_secs(61);
        assert!(service.finish_upload_at(Err(UploadError::RateLimited(Some(45))), rate_start));
        assert_eq!(
            service.cooldown_remaining_at(rate_start + Duration::from_secs(10)),
            35
        );
    }
    #[test]
    fn shared_cooldown_applies_across_report_and_feedback_uploads() {
        let engine = Arc::new(Engine::demo());
        let service = Diagnostics::new(engine.clone(), Arc::new(HomeKit::new(engine)));
        let t0 = Instant::now();
        assert!(service.begin_upload_at(t0));
        assert!(!service.begin_feedback_upload_at(t0));
        assert!(service.finish_upload_at(
            Ok(UploadReceipt {
                code: "MJ-PURE-1111".into(),
                expires_at: None,
                retention_days: Some(30),
            }),
            t0,
        ));
        // Feedback receipt remains independent while sharing the 60s cooldown.
        assert_eq!(service.feedback_upload_state(), UploadState::Idle);
        assert!(!service.begin_feedback_upload_at(t0 + Duration::from_secs(30)));

        let t1 = t0 + Duration::from_secs(60);
        assert!(service.begin_feedback_upload_at(t1));
        assert!(!service.begin_upload_at(t1));
        let (armed, succeeded) = service.finish_feedback_upload_at(
            Ok(UploadReceipt {
                code: "MJ-FEED-2222".into(),
                expires_at: None,
                retention_days: Some(30),
            }),
            t1,
        );
        assert!(armed && succeeded);
        assert!(service.take_feedback_draft_clear());
        assert!(!service.take_feedback_draft_clear());
        assert!(!service.begin_upload_at(t1 + Duration::from_secs(15)));
    }
    #[test]
    fn mail_fallback_preserves_recipient_unicode_ampersands_and_newlines() {
        let subject = "诊断信息 · Rust 0.1.0+hotfix (12)";
        let body = "请描述问题：\n\n诊断文件 & 附件 + 补充";
        let url = mailto_url(subject, body);
        assert_eq!(url.scheme(), "mailto");
        assert_eq!(url.path(), SUPPORT_ADDRESS);
        let query: std::collections::BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["subject"], subject);
        assert_eq!(query["body"], body);
        assert!(!url.as_str().contains(' '));
        assert!(!url.as_str().contains('+'));
        assert!(url.as_str().contains("%20") && url.as_str().contains("%2B"));
    }
}
