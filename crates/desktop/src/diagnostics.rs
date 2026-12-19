//! Application-owned diagnostic tasks survive panel dismissal and never send data automatically.
use gpui::{App, ClipboardItem, Global};
use mijialan_core::{Engine, localization::text as t};
use mijialan_homekit::{
    HomeKit,
    diagnostics::{
        ApplicationInfo, BaselineSnapshot, Checks, DiagnosticFeedback, FollowUpContext,
        LocalEnvironmentHint, LocalVerification, SavedDiagnosticRecord, UPLOAD_COOLDOWN,
        UploadError, UploadPlatform, UploadReceipt, capture_baseline, compare_versions,
        evaluate_local_fix, load_saved_record, local_environment_hints, normalize_report_code,
        report_with_checks, save_record, suggested_name, upload_with_follow_up, write_report,
    },
};
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FollowUpActivity {
    #[default]
    Idle,
    VerifyingLocalFix,
    Verified(Box<LocalVerification>),
    ConfirmedResolved(String),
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
    saved_record: Option<SavedDiagnosticRecord>,
    follow_up_activity: FollowUpActivity,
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
        let saved_record = if engine.is_demo() {
            None
        } else {
            load_saved_record(engine.store.root(), SystemTime::now())
        };
        Self {
            inner: Arc::new(Mutex::new(Inner {
                saved_record,
                ..Default::default()
            })),
            engine,
            bridge,
        }
    }
    pub fn saved_record(&self) -> Option<SavedDiagnosticRecord> {
        self.inner.lock().unwrap().saved_record.clone()
    }
    pub fn follow_up_activity(&self) -> FollowUpActivity {
        self.inner.lock().unwrap().follow_up_activity.clone()
    }
    pub fn has_updated_since_saved(&self) -> bool {
        let Some(record) = self.saved_record() else {
            return false;
        };
        let info = application_info();
        compare_versions(
            (&info.version, &info.build),
            (&record.app_version, &record.app_build),
        ) == Ordering::Greater
    }
    pub fn local_environment_hints(&self) -> Vec<LocalEnvironmentHint> {
        if self.engine.is_demo() {
            return Vec::new();
        }
        local_environment_hints(&self.engine, &self.bridge, None)
    }
    pub fn clear_feedback_upload_receipt(&self) {
        let mut inner = self.inner.lock().unwrap();
        if matches!(
            inner.feedback_upload,
            UploadState::Sent(_) | UploadState::Failed(_)
        ) {
            inner.feedback_upload = UploadState::Idle;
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
            || matches!(
                inner.follow_up_activity,
                FollowUpActivity::VerifyingLocalFix
            )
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
    pub fn feedback_button_label(&self, linked_parent: Option<&str>) -> String {
        if self.feedback_sending() {
            return t("正在读取并发送…");
        }
        let base = if let Some(parent) = linked_parent {
            if mijialan_core::localization::english() {
                format!("Send Follow-up ({parent})")
            } else {
                format!("发送复检与诊断（关联 {parent}）")
            }
        } else {
            t("发送反馈与诊断")
        };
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
            || matches!(
                inner.follow_up_activity,
                FollowUpActivity::VerifyingLocalFix
            )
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
            || matches!(
                inner.follow_up_activity,
                FollowUpActivity::VerifyingLocalFix
            )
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
            || matches!(
                inner.follow_up_activity,
                FollowUpActivity::VerifyingLocalFix
            )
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
    fn persist_saved_record(
        &self,
        receipt: &UploadReceipt,
        baseline: BaselineSnapshot,
        metadata: &ApplicationInfo,
        category: Option<mijialan_homekit::diagnostics::FeedbackCategory>,
    ) {
        let submitted_at_epoch_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let record = SavedDiagnosticRecord {
            code: receipt.code.clone(),
            submitted_at_epoch_secs,
            expires_at: receipt.expires_at.clone(),
            app_version: metadata.version.clone(),
            app_build: metadata.build.clone(),
            category,
            baseline,
        };
        if !self.engine.is_demo() {
            save_record(self.engine.store.root(), Some(&record));
        }
        let mut inner = self.inner.lock().unwrap();
        inner.saved_record = Some(record);
        inner.follow_up_activity = FollowUpActivity::Idle;
    }
    fn build_follow_up_context(
        &self,
        raw_parent: Option<&str>,
    ) -> Result<Option<FollowUpContext>, UploadError> {
        let Some(raw) = raw_parent.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let Some(normalized) = normalize_report_code(raw) else {
            return Err(UploadError::InvalidParentCode);
        };
        let mut ctx = FollowUpContext::still_reproducing(normalized.clone());
        if let Some(saved) = self.saved_record()
            && normalize_report_code(&saved.code).as_deref() == Some(normalized.as_str())
        {
            if !saved.app_version.is_empty() {
                ctx.previous_app_version = Some(saved.app_version);
            }
            ctx.previous_findings = saved.baseline.finding_codes;
        }
        Ok(Some(ctx))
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
        if let Some(version) = windows_os_version() {
            info.os_version = version;
        }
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

#[cfg(target_os = "windows")]
fn windows_os_version() -> Option<String> {
    use windows::{
        Win32::{
            Foundation::ERROR_SUCCESS,
            System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
        },
        core::{PCWSTR, w},
    };
    let subkey = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let read_dword = |name: PCWSTR| -> Option<u32> {
        let mut value = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey,
                name,
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&mut size),
            )
        };
        (status == ERROR_SUCCESS).then_some(value)
    };
    let read_sz = |name: PCWSTR| -> Option<String> {
        let mut buffer = [0u16; 128];
        let mut size = (buffer.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey,
                name,
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        let text = String::from_utf16_lossy(&buffer[..end]).trim().to_owned();
        (!text.is_empty()).then_some(text)
    };
    let build = read_sz(w!("CurrentBuildNumber")).unwrap_or_default();
    if let Some(major) = read_dword(w!("CurrentMajorVersionNumber")) {
        let minor = read_dword(w!("CurrentMinorVersionNumber")).unwrap_or(0);
        return Some(if build.is_empty() {
            format!("{major}.{minor}")
        } else {
            format!("{major}.{minor}.{build}")
        });
    }
    let base = read_sz(w!("CurrentVersion"))?;
    Some(if build.is_empty() {
        base
    } else {
        format!("{base}.{build}")
    })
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
    follow_up_parent_code: Option<String>,
    on_sent: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) {
    let clean = feedback.sanitized();
    let diagnostics = cx.global::<Diagnostics>().clone();
    let follow_up = match diagnostics.build_follow_up_context(follow_up_parent_code.as_deref()) {
        Ok(ctx) => ctx,
        Err(error) => {
            diagnostics.inner.lock().unwrap().feedback_upload =
                UploadState::Failed(error.to_string());
            cx.refresh_windows();
            return;
        }
    };
    if clean.is_empty() && follow_up.is_none() {
        return;
    }
    if !diagnostics.begin_feedback_upload_at(Instant::now()) {
        return;
    }
    cx.refresh_windows();
    let engine = diagnostics.engine.clone();
    let bridge = diagnostics.bridge.clone();
    let metadata = application_info();
    let metadata_save = metadata.clone();
    let category = clean.category;
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                upload_with_follow_up(
                    &engine,
                    &bridge,
                    &metadata,
                    UploadPlatform::current_desktop(),
                    (!clean.is_empty()).then_some(&clean),
                    follow_up.as_ref(),
                    None,
                )
            })
            .await;
        let (receipt_result, saved_pair) = match result {
            Ok((receipt, baseline)) => (Ok(receipt.clone()), Some((receipt, baseline))),
            Err(error) => (Err(error), None),
        };
        let (armed, succeeded) =
            diagnostics.finish_feedback_upload_at(receipt_result, Instant::now());
        if let Some((receipt, baseline)) = saved_pair {
            diagnostics.persist_saved_record(&receipt, baseline, &metadata_save, category);
        }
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
    send_with_follow_up(None, cx);
}

pub fn send_with_follow_up(follow_up_parent_code: Option<String>, cx: &mut App) {
    let diagnostics = cx.global::<Diagnostics>().clone();
    let follow_up = match diagnostics.build_follow_up_context(follow_up_parent_code.as_deref()) {
        Ok(ctx) => ctx,
        Err(error) => {
            diagnostics.inner.lock().unwrap().upload = UploadState::Failed(error.to_string());
            cx.refresh_windows();
            return;
        }
    };
    if !diagnostics.begin_upload_at(Instant::now()) {
        return;
    }
    cx.refresh_windows();
    let engine = diagnostics.engine.clone();
    let bridge = diagnostics.bridge.clone();
    let metadata = application_info();
    let metadata_save = metadata.clone();
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                upload_with_follow_up(
                    &engine,
                    &bridge,
                    &metadata,
                    UploadPlatform::current_desktop(),
                    None,
                    follow_up.as_ref(),
                    None,
                )
            })
            .await;
        let (receipt_result, saved_pair) = match result {
            Ok((receipt, baseline)) => (Ok(receipt.clone()), Some((receipt, baseline))),
            Err(error) => (Err(error), None),
        };
        let armed = diagnostics.finish_upload_at(receipt_result, Instant::now());
        if let Some((receipt, baseline)) = saved_pair {
            diagnostics.persist_saved_record(&receipt, baseline, &metadata_save, None);
        }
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

/// Purely local, zero-network verification comparing current live device & Home bridge status
/// against the saved zero-privacy baseline from the previous report.
pub fn verify_saved_fix(cx: &mut App) {
    let diagnostics = cx.global::<Diagnostics>().clone();
    let Some(record) = diagnostics.saved_record() else {
        return;
    };
    {
        let mut inner = diagnostics.inner.lock().unwrap();
        if matches!(inner.export, ExportState::Collecting)
            || matches!(inner.upload, UploadState::Sending)
            || matches!(inner.feedback_upload, UploadState::Sending)
            || matches!(
                inner.follow_up_activity,
                FollowUpActivity::VerifyingLocalFix
            )
        {
            return;
        }
        inner.follow_up_activity = FollowUpActivity::VerifyingLocalFix;
    }
    cx.refresh_windows();
    let engine = diagnostics.engine.clone();
    let bridge = diagnostics.bridge.clone();
    let metadata = application_info();
    cx.spawn(async move |cx| {
        let verification = cx
            .background_executor()
            .spawn(async move {
                if !engine.is_demo() {
                    engine.refresh_all();
                }
                let current = capture_baseline(
                    &engine,
                    &bridge,
                    &metadata,
                    UploadPlatform::current_desktop(),
                    None,
                );
                evaluate_local_fix(
                    &record.baseline,
                    record.category,
                    &current,
                    SystemTime::now(),
                )
            })
            .await;
        diagnostics.inner.lock().unwrap().follow_up_activity =
            FollowUpActivity::Verified(Box::new(verification));
        let _ = cx.update(|cx| cx.refresh_windows());
    })
    .detach();
}

/// Purely local action: marks the previous diagnostic code resolved and removes the saved baseline file.
pub fn confirm_saved_resolved(cx: &mut App) {
    let diagnostics = cx.global::<Diagnostics>().clone();
    let Some(record) = diagnostics.saved_record() else {
        return;
    };
    if !diagnostics.engine.is_demo() {
        save_record(diagnostics.engine.store.root(), None);
    }
    {
        let mut inner = diagnostics.inner.lock().unwrap();
        inner.saved_record = None;
        inner.follow_up_activity = FollowUpActivity::ConfirmedResolved(record.code);
    }
    cx.refresh_windows();
}

/// Purely local action: dismisses the saved diagnostic baseline without sending any network request.
pub fn dismiss_saved_record(cx: &mut App) {
    let diagnostics = cx.global::<Diagnostics>().clone();
    if !diagnostics.engine.is_demo() {
        save_record(diagnostics.engine.store.root(), None);
    }
    {
        let mut inner = diagnostics.inner.lock().unwrap();
        inner.saved_record = None;
        inner.follow_up_activity = FollowUpActivity::Idle;
    }
    cx.refresh_windows();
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
                parent_code: None,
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
                parent_code: None,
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
                parent_code: None,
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
