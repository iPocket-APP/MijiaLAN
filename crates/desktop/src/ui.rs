use crate::{AddDevice, Assets, Dismiss, Refresh, Settings};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Theme, ThemeMode,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    slider::{Slider, SliderEvent, SliderState, SliderValue},
    switch::Switch,
};
use mijialan_core::localization::text as t;
use mijialan_core::{
    DeviceState, Engine, Property, Token, cloud, discovery, engine::numeric, store::Config,
};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use mijialan_homekit::mapping::maps_to_home;
use mijialan_homekit::{
    HomeKit,
    diagnostics::{
        DiagnosticFeedback, FeedbackCategory, LocalEnvironmentHintKind, MAX_FEEDBACK_MESSAGE_CHARS,
        VerificationVerdict, normalize_report_code,
    },
    mapping::{HomeService, home_services, select_device, select_service},
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    net::Ipv4Addr,
    rc::Rc,
    sync::Arc,
    time::Duration,
};
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod compact;
mod setup;

fn homekit_unavailable(state: Option<&DeviceState>) -> String {
    t(match state {
        None => "还没读到设备规格",
        Some(s) if !s.spec.is_loaded() => "还没读到设备规格",
        Some(s) if s.spec.is_passive_gateway() => "纯网关无可用控制项，也无法代理蓝牙子设备",
        Some(s) if s.spec.has_empty_capability_spec() => "此设备规格无可用控制项",
        Some(s) if s.spec.has_no_usable_capabilities() => "当前版本暂未适配此设备的局域网控制项",
        Some(_) => "「家庭」没有对应的配件类型",
    })
}

fn skipped_bluetooth_or_subdevice_count(config: &Config) -> usize {
    config
        .skipped
        .iter()
        .filter(|s| {
            matches!(
                s.reason.as_str(),
                "bluetooth" | "bluetoothMesh" | "gatewaySubdevice"
            )
        })
        .count()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EmptyPairingReason {
    NoDevices,
    WaitingForSpecs,
    AllDisabled,
    NoSupportedDevices,
}

impl EmptyPairingReason {
    pub(crate) fn hint(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::NoDevices, false) => {
                "请先返回设置导入米家设备，导入支持的设备后会在此显示配对码。"
            }
            (Self::NoDevices, true) => {
                "Return to Settings to import your Mijia devices first. The pairing code appears once supported devices are available."
            }
            (Self::WaitingForSpecs, false) => {
                "正在读取设备规格，完成后会为支持加入「家庭」的设备显示配对码。"
            }
            (Self::WaitingForSpecs, true) => {
                "Waiting for device specifications to load. The pairing code will appear once supported devices are ready."
            }
            (Self::AllDisabled, false) => {
                "下方列表中的设备目前都已关闭。开启至少一台支持加入「家庭」的设备后，这里会显示配对码。"
            }
            (Self::AllDisabled, true) => {
                "All supported devices below are currently turned off. Turn on at least one device to display the pairing code."
            }
            (Self::NoSupportedDevices, false) => {
                "当前已导入的设备暂时没有支持加入 Apple「家庭」的配件类型，因此暂不提供空桥配对码。"
            }
            (Self::NoSupportedDevices, true) => {
                "None of the currently imported devices map to Apple Home accessories, so no empty-bridge pairing code is shown."
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HomeKitPairingSectionState {
    Hidden,
    PairedEmpty,
    UnpairedNoAccessories(EmptyPairingReason),
    Pairing,
}

impl HomeKitPairingSectionState {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn evaluate(
        enabled: bool,
        running: bool,
        paired: bool,
        exposed_accessories: usize,
        has_configured_devices: bool,
        supported_device_count: usize,
        has_pending_specs: bool,
        has_code: bool,
    ) -> Self {
        if !enabled || !running {
            return Self::Hidden;
        }
        if paired {
            return if exposed_accessories == 0 {
                Self::PairedEmpty
            } else {
                Self::Hidden
            };
        }
        if exposed_accessories == 0 {
            let reason = if !has_configured_devices {
                EmptyPairingReason::NoDevices
            } else if supported_device_count > 0 {
                EmptyPairingReason::AllDisabled
            } else if has_pending_specs {
                EmptyPairingReason::WaitingForSpecs
            } else {
                EmptyPairingReason::NoSupportedDevices
            };
            return Self::UnpairedNoAccessories(reason);
        }
        if has_code {
            Self::Pairing
        } else {
            Self::Hidden
        }
    }

    pub(crate) fn shows_pairing_diagnostics(self, has_existing_attempt: bool) -> bool {
        match self {
            Self::UnpairedNoAccessories(_) => has_existing_attempt,
            Self::Hidden | Self::PairedEmpty | Self::Pairing => true,
        }
    }
}

fn passive_device_notice_texts(state: &DeviceState, english: bool) -> (&'static str, &'static str) {
    if state.spec.is_passive_gateway() {
        if english {
            (
                "Gateway Has No LAN Controls",
                "This gateway exposes no controls or sensors over the LAN protocol and cannot proxy Bluetooth, Bluetooth Mesh, or Zigbee subdevices to this app or Apple Home.",
            )
        } else {
            (
                "纯网关无局域网控制项",
                "这台网关在局域网协议下没有可控制的开关或传感器，也不支持通过它代理蓝牙、蓝牙 Mesh 或 Zigbee 子设备接入本应用和 Apple「家庭」。",
            )
        }
    } else if state.spec.has_empty_capability_spec() {
        if english {
            (
                "No LAN Controls Available",
                "This model’s public specification does not expose readable or controllable features over the LAN.",
            )
        } else {
            (
                "无可控制的局域网功能",
                "此型号的公开设备规格未包含可供局域网读取或控制的功能项。",
            )
        }
    } else if english {
        (
            "Device Controls Not Adapted Yet",
            "This model’s specification was loaded, but none of its features are adapted for LAN control in this version yet. Check Device Information → Compatibility below or send a diagnostic report.",
        )
    } else {
        (
            "当前版本暂未适配此设备功能",
            "已读取到此型号的功能规格，但当前版本暂未适配其局域网读写项。可在下方「设备信息 → 兼容性说明」查看详情，或发送诊断报告帮助适配。",
        )
    }
}

fn homekit_choices(state: Option<&DeviceState>, config: &Config) -> Vec<(HomeService, bool)> {
    let Some(state) = state else {
        return Vec::new();
    };
    let excluded = config.homekit_excluded_services.get(&state.device.did);
    home_services(state, &config.homekit_names)
        .into_iter()
        .map(|service| {
            let selected = excluded.is_none_or(|keys| !keys.contains(&service.key));
            (service, selected)
        })
        .collect()
}

fn homekit_count(shown: usize, total: usize) -> String {
    if mijialan_core::localization::english() {
        format!("{shown} of {total} shown")
    } else {
        format!("显示 {shown}/{total} 项")
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Page {
    Devices,
    Detail(String),
    Add,
    Discover,
    Login,
    Guide,
    Bridge,
    PairingDiagnostics,
    Settings,
    Feedback,
    #[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
    DevicesManagement,
}
pub struct UiSession {
    page: Page,
    room: Option<String>,
    drafts: BTreeMap<String, Value>,
    scrolls: BTreeMap<String, ScrollHandle>,
    pending: Option<Page>,
    home_expanded: BTreeSet<String>,
    login: Arc<mijialan_core::import_job::ImportJob>,
    guide_child: Option<Page>,
    probe_offline: bool,
    feedback_category: Option<FeedbackCategory>,
    feedback_message: String,
    feedback_link_saved: bool,
    feedback_show_manual_code: bool,
    feedback_manual_code: String,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    compact: compact::PanelSession,
}
impl Default for UiSession {
    fn default() -> Self {
        Self {
            page: Page::Devices,
            room: None,
            drafts: BTreeMap::new(),
            scrolls: BTreeMap::new(),
            pending: None,
            home_expanded: BTreeSet::new(),
            login: Arc::new(mijialan_core::import_job::ImportJob::default()),
            guide_child: None,
            probe_offline: false,
            feedback_category: None,
            feedback_message: String::new(),
            feedback_link_saved: false,
            feedback_show_manual_code: false,
            feedback_manual_code: String::new(),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            compact: compact::PanelSession::default(),
        }
    }
}
impl UiSession {
    pub fn new(engine: Arc<Engine>, cx: &App) -> Self {
        let config = engine.store.config();
        let mut session = Self::default();
        if !engine.is_demo() && config.devices.is_empty() && !config.setup_guide_dismissed {
            session.page = Page::Guide;
        }
        if !engine.is_demo() {
            let login = session.login.clone();
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = login.load_remembered(&engine) {
                        eprintln!("Could not load remembered Xiaomi Home login: {error}");
                    }
                })
                .detach();
        }
        session
    }
    pub fn panel_height(&self) -> f32 {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            self.compact
                .height(self.pending.as_ref().unwrap_or(&self.page))
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            495.
        }
    }
    pub fn settings(&mut self) {
        self.pending = Some(Page::Settings);
    }
}
pub struct Dashboard {
    engine: Arc<Engine>,
    bridge: Arc<HomeKit>,
    assets: Assets,
    page: Page,
    room: Option<String>,
    name: Entity<InputState>,
    host: Entity<InputState>,
    token: Entity<InputState>,
    feedback_input: Entity<InputState>,
    feedback_parent_input: Entity<InputState>,
    status: String,
    error: bool,
    busy: usize,
    found: Vec<discovery::DiscoveredDevice>,
    region: String,
    qr: Option<String>,
    qr_counter: u64,
    sliders: BTreeMap<String, Entity<SliderState>>,
    drafts: BTreeMap<String, Value>,
    subscriptions: Vec<Subscription>,
    focus: FocusHandle,
    session: Rc<RefCell<UiSession>>,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    compact: compact::PanelState,
}
#[cfg_attr(
    any(target_os = "macos", target_os = "windows"),
    allow(
        dead_code,
        reason = "Also contains the Windows and Linux desktop presentation"
    )
)]
impl Dashboard {
    pub fn new(
        engine: Arc<Engine>,
        bridge: Arc<HomeKit>,
        assets: Assets,
        session: Rc<RefCell<UiSession>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        #[allow(
            unused_mut,
            reason = "Only macOS installs a native popup activation observer"
        )]
        let mut subscriptions = Vec::new();
        let appearance = if engine.is_demo() {
            std::env::var("MIJIALAN_UI_THEME").unwrap_or_else(|_| engine.store.config().appearance)
        } else {
            engine.store.config().appearance
        };
        Self::apply_appearance(&appearance, window, cx);
        subscriptions.push(cx.observe_window_appearance(window, |this, window, cx| {
            let follow_system = this.engine.store.config().appearance.is_empty()
                && !(this.engine.is_demo() && std::env::var_os("MIJIALAN_UI_THEME").is_some());
            if follow_system {
                Theme::sync_system_appearance(Some(window), cx);
            }
        }));
        #[cfg(target_os = "macos")]
        subscriptions.push(cx.observe_window_activation(window, |_, window, cx| {
            crate::trace_panel(if window.is_window_active() {
                "active"
            } else {
                "inactive"
            });
            if !window.is_window_active() && !crate::macos::is_tracking_menu() {
                let tray = cx
                    .has_global::<crate::TrayState>()
                    .then(|| &cx.global::<crate::TrayState>().0);
                if !crate::macos::pointer_over_tray(tray) {
                    window.remove_window();
                }
            }
        }));
        #[cfg(target_os = "windows")]
        subscriptions.push(cx.observe_window_activation(window, |_, window, cx| {
            if !window.is_window_active() && !crate::windows_panel::is_tracking_menu() {
                let tray = cx
                    .has_global::<crate::TrayState>()
                    .then(|| &cx.global::<crate::TrayState>().0);
                if !crate::windows_panel::pointer_over_tray(tray) {
                    crate::trace_panel("inactive_hide");
                    window.remove_window();
                }
            }
        }));
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let saved = session.borrow();
        let page = saved.page.clone();
        let room = saved.room.clone();
        let drafts = saved.drafts.clone();
        let saved_feedback_message = saved.feedback_message.clone();
        let saved_feedback_category = saved.feedback_category;
        let saved_manual_code = saved.feedback_manual_code.clone();
        drop(saved);
        let feedback_placeholder = FeedbackCategory::placeholder(
            saved_feedback_category,
            mijialan_core::localization::english(),
        );
        let feedback_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(4)
                .default_value(saved_feedback_message)
                .placeholder(feedback_placeholder)
        });
        subscriptions.push(cx.subscribe(
            &feedback_input,
            |this: &mut Self, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let val = input.read(cx).value().to_string();
                    if !val.is_empty() && cx.has_global::<crate::diagnostics::Diagnostics>() {
                        cx.global::<crate::diagnostics::Diagnostics>()
                            .clear_feedback_upload_receipt();
                    }
                    this.session.borrow_mut().feedback_message = val;
                    cx.notify();
                }
            },
        ));
        let feedback_parent_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(saved_manual_code)
                .placeholder("MJ-XXXX-XXXX")
        });
        subscriptions.push(cx.subscribe(
            &feedback_parent_input,
            |this: &mut Self, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.session.borrow_mut().feedback_manual_code =
                        input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        #[allow(
            unused_mut,
            reason = "macOS restores compact form state after construction"
        )]
        let mut view = Self {
            engine,
            bridge,
            assets,
            page,
            room,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("例如：书桌台灯")),
            host: cx.new(|cx| InputState::new(window, cx).placeholder("192.168.31.20")),
            token: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("32 位设备 Token")
                    .masked(true)
            }),
            feedback_input,
            feedback_parent_input,
            status: "设备控制通过局域网完成".into(),
            error: false,
            busy: 0,
            found: vec![],
            region: "cn".into(),
            qr: None,
            qr_counter: 0,
            sliders: BTreeMap::new(),
            drafts,
            subscriptions,
            focus,
            session,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            compact: compact::PanelState::default(),
        };
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        view.compact_restore_manual(window, cx);
        view
    }
    fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page == Page::Login && page != Page::Login {
            self.qr = None;
            self.session.borrow().login.cancel();
        }
        if page != self.page && page != Page::PairingDiagnostics && page != Page::Bridge {
            self.session.borrow_mut().guide_child = None;
        }
        self.page = page;
        self.error = false;
        cx.notify();
    }
    fn toggle_feedback_category(&mut self, category: FeedbackCategory, cx: &mut Context<Self>) {
        if cx.has_global::<crate::diagnostics::Diagnostics>() {
            cx.global::<crate::diagnostics::Diagnostics>()
                .clear_feedback_upload_receipt();
        }
        let mut session = self.session.borrow_mut();
        if session.feedback_category == Some(category) {
            session.feedback_category = None;
        } else {
            session.feedback_category = Some(category);
        }
        drop(session);
        cx.notify();
    }
    fn active_follow_up_code(&self, saved_code: Option<&str>, cx: &App) -> Option<String> {
        let session = self.session.borrow();
        if let Some(saved) = saved_code {
            return session.feedback_link_saved.then(|| saved.to_owned());
        }
        if !session.feedback_show_manual_code {
            return None;
        }
        let raw = self.feedback_parent_input.read(cx).value().to_string();
        let trimmed = raw.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }
    fn manual_code_valid(&self, saved_code: Option<&str>, cx: &App) -> bool {
        if saved_code.is_some() || !self.session.borrow().feedback_show_manual_code {
            return true;
        }
        let raw = self.feedback_parent_input.read(cx).value().to_string();
        let trimmed = raw.trim();
        trimmed.is_empty() || normalize_report_code(trimmed).is_some()
    }
    fn submit_feedback(&mut self, cx: &mut Context<Self>) {
        if self.engine.is_demo() {
            return;
        }
        let saved_code = cx
            .global::<crate::diagnostics::Diagnostics>()
            .saved_record()
            .map(|r| r.code);
        let follow_up_parent = self.active_follow_up_code(saved_code.as_deref(), cx);
        let normalized_parent = follow_up_parent.as_deref().and_then(normalize_report_code);
        if !self.manual_code_valid(saved_code.as_deref(), cx) {
            return;
        }
        let category = self.session.borrow().feedback_category;
        let message = self.feedback_input.read(cx).value().to_string();
        let feedback = DiagnosticFeedback { category, message };
        if feedback.is_empty() && normalized_parent.is_none() {
            return;
        }
        let session = self.session.clone();
        crate::diagnostics::send_feedback(
            feedback,
            follow_up_parent,
            move |_| {
                let mut s = session.borrow_mut();
                s.feedback_category = None;
                s.feedback_message.clear();
                s.feedback_link_saved = false;
                s.feedback_show_manual_code = false;
                s.feedback_manual_code.clear();
            },
            cx,
        );
    }
    fn run(
        &mut self,
        cx: &mut Context<Self>,
        job: impl FnOnce(Arc<Engine>) -> mijialan_core::Result<String> + Send + 'static,
    ) {
        self.busy += 1;
        self.error = false;
        self.status = "正在处理…".into();
        cx.notify();
        let engine = self.engine.clone();
        let task = cx.background_executor().spawn(async move { job(engine) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = this.busy.saturating_sub(1);
                match result {
                    Ok(message) => {
                        this.status = message;
                        this.error = false;
                    }
                    Err(error) => {
                        this.status = error.to_string();
                        this.error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_home_expansion(&mut self, key: &str, cx: &mut Context<Self>) {
        let mut session = self.session.borrow_mut();
        if !session.home_expanded.remove(key) {
            session.home_expanded.insert(key.into());
        }
        cx.notify();
    }

    fn change_home_selection(
        &mut self,
        did: String,
        service: Option<String>,
        selected: bool,
        cx: &mut Context<Self>,
    ) {
        if self.busy > 0 {
            return;
        }
        let bridge = self.bridge.clone();
        self.run(cx, move |engine| {
            match service {
                Some(key) => select_service(&engine, &did, &key, selected)?,
                None => select_device(&engine, &did, selected)?,
            }
            bridge.refresh_accessories().map_err(|error| {
                mijialan_core::Error::Storage(format!("家庭桥同步失败：{error}"))
            })?;
            Ok(t("桥接选择已保存"))
        });
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.run(cx, |engine| {
            engine.refresh_all();
            Ok("设备状态已刷新".into())
        });
    }
    fn write(&mut self, did: String, key: String, value: Value, cx: &mut Context<Self>) {
        self.drafts.remove(&format!("{did}:{key}"));
        self.run(cx, move |engine| {
            engine.write(&did, &key, value)?;
            let _ = engine.refresh(&did);
            Ok("设备已确认指令".into())
        });
    }
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().to_string();
        let host = self.host.read(cx).value().to_string();
        let token = self.token.read(cx).value().to_string();
        let parsed = (|| -> mijialan_core::Result<(Ipv4Addr, Token)> {
            let host = host
                .trim()
                .parse()
                .map_err(|_| mijialan_core::Error::Validation("请输入有效的 IPv4 地址".into()))?;
            Ok((host, Token::parse(&token)?))
        })();
        match parsed {
            Ok((host, token)) => {
                self.token
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.run(cx, move |engine| {
                    let device = engine.add(&name, host, token, 54321)?;
                    Ok(format!("已添加 {}", device.name))
                });
            }
            Err(error) => {
                self.status = error.to_string();
                self.error = true;
                cx.notify();
            }
        }
    }
    fn discover(&mut self, cx: &mut Context<Self>) {
        if self.engine.is_demo() {
            self.status = "演示模式不访问真实局域网".into();
            cx.notify();
            return;
        }
        self.busy += 1;
        self.status = "正在广播发现设备…".into();
        self.error = false;
        let engine = self.engine.clone();
        let task = cx.background_executor().spawn(async move {
            let devices = discovery::discover(Duration::from_secs(3))?;
            engine.update_discovered_hosts(&devices)?;
            Ok::<_, mijialan_core::Error>(devices)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = this.busy.saturating_sub(1);
                match result {
                    Ok(devices) => {
                        this.status = format!("发现 {} 台设备，已更新已知设备的 IP", devices.len());
                        this.found = devices;
                    }
                    Err(error) => {
                        this.status = error.to_string();
                        this.error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn login(&mut self, cx: &mut Context<Self>) {
        self.session
            .borrow()
            .login
            .start(self.engine.clone(), self.region.clone());
        self.status = "正在获取二维码…".into();
        self.error = false;
        cx.notify();
    }

    fn apply_appearance(preference: &str, window: &mut Window, cx: &mut App) {
        #[cfg(target_os = "macos")]
        crate::macos::set_appearance(window, preference);
        let mode = match preference {
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            #[cfg(target_os = "macos")]
            _ => cx.window_appearance().into(),
            #[cfg(not(target_os = "macos"))]
            _ => window.appearance().into(),
        };
        Theme::change(mode, Some(window), cx);
    }

    fn change_appearance(
        &mut self,
        preference: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        Self::apply_appearance(&preference, window, cx);
        self.run(cx, move |engine| {
            engine
                .store
                .update(|config| config.appearance = preference)?;
            Ok(t("外观设置已保存"))
        });
    }
    fn heading(&self, title: &str, subtitle: &str, cx: &App) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .mb_6()
            .when(cfg!(target_os = "macos"), |d| d.mb_3())
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t(title)),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(subtitle)),
            )
    }
    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let mut items = Vec::new();
        for (id, label, page) in [
            ("devices", "全部设备", Page::Devices),
            ("discover", "发现设备", Page::Discover),
            ("add", "添加设备", Page::Add),
            ("login", "扫码导入", Page::Login),
            ("bridge", "家庭桥接", Page::Bridge),
            ("feedback", "遇到问题？", Page::Feedback),
            ("settings", "设置", Page::Settings),
        ] {
            let selected = std::mem::discriminant(&self.page) == std::mem::discriminant(&page);
            items.push(
                div()
                    .id(id)
                    .w_full()
                    .px_4()
                    .py_3()
                    .rounded_lg()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(cx.theme().accent))
                    .hover(|d| d.bg(cx.theme().accent))
                    .child(t(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.room = None;
                        this.go(page.clone(), cx);
                    }))
                    .into_any_element(),
            );
        }
        let mut rooms: Vec<_> = self
            .engine
            .states()
            .iter()
            .map(|s| s.device.room.clone())
            .filter(|r| !r.is_empty())
            .collect();
        rooms.sort();
        rooms.dedup();
        for room in rooms {
            let label = room.clone();
            items.push(
                div()
                    .id(SharedString::from(format!("room:{room}")))
                    .px_4()
                    .py_2()
                    .rounded_lg()
                    .cursor_pointer()
                    .hover(|d| d.bg(cx.theme().accent))
                    .child(room)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.room = Some(label.clone());
                        this.go(Page::Devices, cx);
                    }))
                    .into_any_element(),
            );
        }
        div()
            .w(px(208.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .p_4()
            .gap_1()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .px_4()
                    .pt_4()
                    .pb_6()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child(t("MijiaLAN")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t("Rust · 局域网设备控制")),
                    ),
            )
            .children(items)
            .child(div().flex_1())
            .child(
                div()
                    .px_4()
                    .py_3()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if self.engine.is_demo() {
                        "演示设备 · 不发送网络指令"
                    } else {
                        "本机连接 · 凭据安全保存"
                    }),
            )
    }
    fn devices(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let states: Vec<_> = self
            .engine
            .states()
            .into_iter()
            .filter(|s| self.room.as_ref().is_none_or(|r| *r == s.device.room))
            .collect();
        let online = states.iter().filter(|s| s.online).count();
        let title = self.room.clone().unwrap_or("我的设备".into());
        let mut grid = div().flex().flex_wrap().gap_4();
        for state in &states {
            let did = state.device.did.clone();
            let power = state
                .spec
                .properties
                .iter()
                .find(|p| p.name == "on" && p.writable);
            let is_on = power
                .and_then(|p| state.values.get(&p.key()))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let accent: Hsla = if is_on && state.online {
                rgb(0x22a693).into()
            } else {
                cx.theme().muted_foreground
            };
            let icon = match state.spec.kind.as_str() {
                "light" => "◉",
                "fan" => "✣",
                "air-purifier" => "≋",
                _ => "⏻",
            };
            let mut top = div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_3xl().text_color(accent).child(icon));
            if let Some(p) = power {
                let key = p.key();
                let id = did.clone();
                top = top.child(
                    Switch::new(SharedString::from(format!("power:{did}")))
                        .checked(is_on)
                        .disabled(!state.online || self.busy > 0)
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            cx.stop_propagation();
                            this.write(id.clone(), key.clone(), json!(on), cx);
                        })),
                );
            }
            let reading_order: &[&str] = match state.spec.kind.as_str() {
                "light" => &["brightness", "color-temperature"],
                "fan" => &["speed-level", "fan-level"],
                "air-purifier" => &["pm2.5-density", "filter-life-level"],
                _ => &[
                    "temperature",
                    "relative-humidity",
                    "speed-level",
                    "brightness",
                ],
            };
            let reading = reading_order.iter().find_map(|name| {
                state
                    .spec
                    .properties
                    .iter()
                    .find(|p| p.name == *name && p.readable)
                    .and_then(|p| {
                        state
                            .values
                            .get(&p.key())
                            .map(|v| format!("{} {}", p.label(), p.display(v)))
                    })
            });
            let subtitle = if state.online {
                reading.unwrap_or("设备已连接".into())
            } else {
                state.error.clone().unwrap_or("等待连接".into())
            };
            grid = grid.child(
                div()
                    .id(SharedString::from(format!("card:{did}")))
                    .w(px(if cfg!(target_os = "macos") {
                        184.
                    } else {
                        240.
                    }))
                    .min_h(px(if cfg!(target_os = "macos") {
                        150.
                    } else {
                        178.
                    }))
                    .p_5()
                    .when(cfg!(target_os = "macos"), |d| d.p_4().gap_2())
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(0x22a693)))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(cfg!(target_os = "macos"), |d| d.gap_2())
                    .child(top)
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(state.device.name.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .truncate()
                            .when(cfg!(target_os = "macos"), |d| d.text_xs())
                            .text_color(cx.theme().muted_foreground)
                            .child(subtitle),
                    )
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "{} · {}",
                                if state.device.room.is_empty() {
                                    "全屋"
                                } else {
                                    &state.device.room
                                },
                                state.device.host
                            )),
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.go(Page::Detail(did.clone()), cx)),
                    ),
            );
        }
        let mut rooms = std::collections::BTreeSet::new();
        for state in self.engine.states() {
            if !state.device.room.is_empty() {
                rooms.insert(state.device.room);
            }
        }
        let mut room_buttons = div().flex().flex_wrap().gap_2().mb_3();
        if !rooms.is_empty() {
            room_buttons = room_buttons.child(
                Button::new("room-all")
                    .label(t("全屋"))
                    .when(self.room.is_none(), |b| b.primary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.room = None;
                        cx.notify();
                    })),
            );
            for room in rooms {
                let selected = self.room.as_ref() == Some(&room);
                let id = format!("room-chip:{room}");
                room_buttons = room_buttons.child(
                    Button::new(SharedString::from(id))
                        .label(room.clone())
                        .when(selected, |b| b.primary())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.room = Some(room.clone());
                            cx.notify();
                        })),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .child(self.heading(
                &title,
                &format!("{} 台设备 · {} 台在线", states.len(), online),
                cx,
            ))
            .when(cfg!(target_os = "macos"), |d| d.child(room_buttons))
            .when(states.is_empty(), |d| {
                d.child(
                    div()
                        .py_12()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(div().text_lg().child(t("把家里的设备连接起来")))
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(t("用米家 App 扫码导入，或填写已有的设备 IP 和 Token。")),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .child(
                                    Button::new("empty-login")
                                        .primary()
                                        .label(t("扫码导入设备"))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.go(Page::Login, cx)),
                                        ),
                                )
                                .child(Button::new("empty-add").label(t("手动添加")).on_click(
                                    cx.listener(|this, _, _, cx| this.go(Page::Add, cx)),
                                )),
                        ),
                )
            })
            .child(grid)
            .into_any_element()
    }
    fn property(
        &mut self,
        state: &DeviceState,
        p: &Property,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = p.key();
        let full = format!("{}:{key}", state.device.did);
        let value = self
            .drafts
            .get(&full)
            .or_else(|| state.values.get(&key))
            .cloned();
        let mut row = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().child(p.label().to_owned()))
                    .child(div().text_color(cx.theme().muted_foreground).child(
                        value.as_ref().map(|v| p.display(v)).unwrap_or_else(|| {
                            t(state
                                .errors
                                .get(&key)
                                .map(String::as_str)
                                .unwrap_or("暂无读数"))
                        }),
                    )),
            );
        let writable = p.writable && state.online && self.busy == 0;
        if p.writable && p.format == "bool" {
            let did = state.device.did.clone();
            let key = key.clone();
            row = row.child(
                Switch::new(SharedString::from(format!("switch:{full}")))
                    .checked(value.as_ref().and_then(Value::as_bool).unwrap_or(false))
                    .disabled(!writable)
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        this.write(did.clone(), key.clone(), json!(on), cx)
                    })),
            );
        } else if p.writable && !p.choices.is_empty() {
            let mut choices = div().flex().flex_wrap().gap_2();
            for (index, choice) in p.choices.iter().enumerate() {
                let draft = full.clone();
                let v = choice.value.clone();
                let selected = value.as_ref() == Some(&v);
                choices = choices.child(
                    Button::new(SharedString::from(format!("{full}:choice:{index}")))
                        .label(if mijialan_core::localization::english() {
                            choice.description_en.clone()
                        } else {
                            choice.description.clone()
                        })
                        .when(selected, |b| b.primary())
                        .disabled(!writable)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.drafts.insert(draft.clone(), v.clone());
                            cx.notify();
                        })),
                );
            }
            row = row.child(choices);
        } else if p.writable
            && let Some([min, max, step]) = p.range.filter(|r| r[0] < r[1])
        {
            if !self.sliders.contains_key(&full) {
                let initial = value.as_ref().and_then(Value::as_f64).unwrap_or(min);
                let slider =
                    cx.new(|_| slider_model(min as f32, max as f32, step as f32, initial as f32));
                let draft = full.clone();
                let format = p.format.clone();
                self.subscriptions.push(cx.subscribe(
                    &slider,
                    move |this, _, event: &SliderEvent, cx| {
                        let SliderEvent::Change(SliderValue::Single(value)) = event else {
                            return;
                        };
                        this.drafts
                            .insert(draft.clone(), numeric(*value as f64, &format));
                        cx.notify();
                    },
                ));
                self.sliders.insert(full.clone(), slider);
                window.request_animation_frame();
            }
            let slider = self.sliders.get(&full).unwrap().clone();
            if !self.drafts.contains_key(&full)
                && let Some(value) = value.as_ref().and_then(Value::as_f64)
                && slider.read(cx).value() != SliderValue::Single(value as f32)
            {
                slider.update(cx, |slider, cx| slider.set_value(value as f32, window, cx));
            }
            row = row.child(Slider::new(&slider).disabled(!writable));
        }
        if p.format != "bool" && self.drafts.contains_key(&full) {
            let did = state.device.did.clone();
            let key = key.clone();
            let v = value.clone().unwrap_or(Value::Null);
            row = row.child(
                Button::new(SharedString::from(format!("apply:{full}")))
                    .primary()
                    .label(t("应用参数"))
                    .disabled(!writable)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.write(did.clone(), key.clone(), v.clone(), cx)
                    })),
            );
        }
        row.into_any_element()
    }
    fn detail(&mut self, did: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.engine.state(did) else {
            return div().child(t("设备已移除")).into_any_element();
        };
        let mut content = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                Button::new("back")
                    .label(t("‹ 返回设备"))
                    .on_click(cx.listener(|this, _, _, cx| this.go(Page::Devices, cx))),
            )
            .child(self.heading(
                &state.device.name,
                &format!("{} · {}", state.device.model, state.device.host),
                cx,
            ));
        if let Some(error) = &state.error {
            let cloud_offline = !state.online
                && !error.contains("Token")
                && !error.contains("凭据")
                && !error.contains("校验")
                && !error.contains("权限")
                && !error.contains("54321")
                && self
                    .engine
                    .probe_diagnostics()
                    .get(&state.device.did)
                    .and_then(|p| p.last_seen)
                    .is_none()
                && self
                    .engine
                    .store
                    .device_meta(&state.device.did)
                    .and_then(|m| m.cloud_online)
                    == Some(false);
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_lg()
                    .text_sm()
                    .bg(cx.theme().accent)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t("设备离线")))
                    .child(if cloud_offline {
                        t("导入时在米家云端即显示离线（可能已断电或未联网）")
                    } else {
                        t(error)
                    }),
            );
        } else if !state.spec.is_loaded() {
            content = content.child(div().child(t("正在获取设备规格…")));
        } else if state.spec.has_no_usable_capabilities() {
            let (notice_title, notice_detail) =
                passive_device_notice_texts(&state, mijialan_core::localization::english());
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_lg()
                    .text_sm()
                    .bg(cx.theme().accent)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(notice_title))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(notice_detail),
                    ),
            );
        }
        if let Some(readings) = mijialan_core::PurifierReadings::from_state(&state) {
            content = content.child(self.purifier_readings_card(&readings, cx));
        }
        for p in &state.spec.properties {
            if p.readable || p.writable {
                content = content.child(self.property(&state, p, window, cx));
            }
        }
        for action in &state.spec.actions {
            let did = did.to_string();
            let siid = action.siid;
            let aiid = action.aiid;
            let inputs: Option<Vec<_>> = action
                .inputs
                .iter()
                .map(|p| {
                    self.drafts
                        .get(&format!("{did}:{}", p.key()))
                        .or_else(|| state.values.get(&p.key()))
                        .cloned()
                })
                .collect();
            let available = inputs.is_some() && state.online && self.busy == 0;
            content = content.child(
                Button::new(SharedString::from(format!("action:{siid}.{aiid}")))
                    .label(action.label().to_owned())
                    .disabled(!available)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let did = did.clone();
                        let inputs = inputs.clone().unwrap_or_default();
                        this.run(cx, move |engine| {
                            engine.action(&did, siid, aiid, inputs)?;
                            Ok("设备已确认动作".into())
                        });
                    })),
            );
        }
        let id = did.to_string();
        content = content.child(
            div()
                .mt_6()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "移除设备也会从 HomeKit 桥中移除，家庭中的相关场景可能受影响。",
                        )),
                )
                .child(
                    Button::new("remove-device")
                        .label(t("移除设备"))
                        .disabled(self.busy > 0)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let id = id.clone();
                            this.run(cx, move |engine| {
                                engine.remove(&id)?;
                                Ok("设备已移除".into())
                            });
                            this.go(Page::Devices, cx);
                        })),
                ),
        );
        content.into_any_element()
    }
    fn purifier_readings_card(&self, readings: &mijialan_core::PurifierReadings, cx: &App) -> Div {
        let mut card = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().accent);
        if readings.has_environment() {
            let mut env = div().flex().items_center().gap_6();
            if let Some(pm) = &readings.particulate {
                env = env.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("PM2.5"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_1()
                                .child(
                                    div()
                                        .text_3xl()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(pm.number().unwrap_or_else(|| "—".into())),
                                )
                                .when(pm.value.is_some(), |row| {
                                    row.child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(pm.unit.trim().to_owned()),
                                    )
                                }),
                        ),
                );
            }
            if readings.temperature.is_some() || readings.humidity.is_some() {
                let mut side = div().flex_1().flex().flex_col().gap_2();
                if let Some(temperature) = &readings.temperature {
                    side = side.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t("温度")),
                            )
                            .child(temperature.formatted().unwrap_or_else(|| "—".into())),
                    );
                }
                if let Some(humidity) = &readings.humidity {
                    side = side.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t("湿度")),
                            )
                            .child(humidity.formatted().unwrap_or_else(|| "—".into())),
                    );
                }
                env = env.child(side);
            }
            card = card.child(env);
        }
        if readings.has_filter() {
            let mut row = div().flex().items_center().justify_between().gap_3().child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("滤芯剩余")),
            );
            let mut right = div().flex().items_center().gap_2();
            if let Some(percent) = readings
                .filter_life
                .as_ref()
                .filter(|m| m.unit == "%")
                .and_then(|m| m.value)
            {
                let ratio = (percent / 100.).clamp(0., 1.) as f32;
                right = right.child(
                    div()
                        .w(px(56.))
                        .h(px(5.))
                        .rounded_full()
                        .bg(cx.theme().border)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(ratio))
                                .rounded_full()
                                .bg(rgb(0x22a693)),
                        ),
                );
            }
            right = right.child(readings.filter_text().unwrap_or_else(|| "—".into()));
            row = row.child(right);
            card = card.child(row);
        }
        card
    }
    fn add_page(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .max_w(px(560.))
            .flex()
            .flex_col()
            .gap_5()
            .child(self.heading("添加设备", "连接后验证设备身份，再将凭据保存到本机。", cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(t("设备名称"))
                    .child(Input::new(&self.name)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(t("设备 IP 地址"))
                    .child(Input::new(&self.host)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(t("设备 Token"))
                    .child(Input::new(&self.token)),
            )
            .child(
                Button::new("connect-add")
                    .primary()
                    .label(t("验证并添加设备"))
                    .disabled(self.busy > 0 || self.engine.is_demo())
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "Token 可通过扫码导入获取。现代固件的局域网广播通常不会返回 Token。",
                    )),
            )
            .into_any_element()
    }
    fn discover_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut content = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.heading(
                "发现设备",
                "广播查找 miIO 设备，并按设备 ID 更新已知 IP。",
                cx,
            ))
            .child(
                Button::new("discover-start")
                    .primary()
                    .label(t("搜索局域网"))
                    .disabled(self.busy > 0)
                    .on_click(cx.listener(|this, _, _, cx| this.discover(cx))),
            );
        for device in &self.found {
            let host = device.host;
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_4()
                    .rounded_lg()
                    .bg(cx.theme().accent)
                    .child(format!("{}    设备 ID {}", device.host, device.device_id))
                    .child(
                        Button::new(SharedString::from(format!("found:{}", device.device_id)))
                            .label(t("添加"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.host.update(cx, |input, cx| {
                                    input.set_value(host.to_string(), window, cx)
                                });
                                this.go(Page::Add, cx);
                            })),
                    ),
            );
        }
        content.into_any_element()
    }
    fn login_page(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.session.borrow().login.can_remember() {
            return self.import_complete(cx).into_any_element();
        }
        if let mijialan_core::import_job::Progress::ChooseHome {
            homes,
            total_devices,
        } = self.session.borrow().login.snapshot()
        {
            let mut choices = div().flex().flex_col().gap_2();
            for (idx, home) in homes.into_iter().enumerate() {
                let home_id = home.id.clone();
                let label_text = if mijialan_core::localization::english() {
                    format!("{} ({} devices)", home.name, home.device_count)
                } else {
                    format!("{}（{} 台）", home.name, home.device_count)
                };
                choices = choices.child(
                    Button::new(SharedString::from(format!("choose-home:{idx}")))
                        .primary()
                        .label(label_text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.session
                                .borrow()
                                .login
                                .select_home(&this.engine, Some(home_id.clone()));
                            cx.notify();
                        })),
                );
            }
            let all_label = if mijialan_core::localization::english() {
                format!("Import all homes ({total_devices} devices)")
            } else {
                format!("导入全部家庭（共 {total_devices} 台）")
            };
            return div()
                .flex()
                .flex_col()
                .gap_5()
                .child(self.heading(
                    "选择米家家庭",
                    "检测到多个米家家庭，请选择当前局域网所在的家庭。",
                    cx,
                ))
                .child(choices)
                .child(
                    Button::new("choose-home-all")
                        .label(all_label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.borrow().login.select_home(&this.engine, None);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("cancel-login-choose-home")
                        .label(t("取消导入"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.borrow().login.cancel();
                            this.qr = None;
                            this.status = "导入已取消".into();
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        let mut regions = div().flex().flex_wrap().gap_2();
        for region in cloud::regions() {
            let selected = self.region == *region;
            let r = region.to_string();
            regions = regions.child(
                Button::new(SharedString::from(format!("region:{r}")))
                    .label(if r == "cn" {
                        t("中国大陆")
                    } else {
                        r.to_uppercase()
                    })
                    .when(selected, |b| b.primary())
                    .disabled(self.session.borrow().login.busy())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.region = r.clone();
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.heading(
                "扫码导入设备",
                "使用米家 App 确认登录，导入设备凭据后即丢弃云端登录会话。",
                cx,
            ))
            .child(regions)
            .when_some(self.qr.clone(), |d, path| {
                d.child(
                    div()
                        .w(px(264.))
                        .h(px(264.))
                        .p_3()
                        .rounded_xl()
                        .bg(rgb(0xffffff))
                        .child(svg().path(path).size_full().text_color(rgb(0x000000))),
                )
            })
            .child(
                Button::new("login-start")
                    .primary()
                    .label(t(if self.qr.is_some() {
                        "等待手机确认…"
                    } else {
                        "获取登录二维码"
                    }))
                    .disabled(self.session.borrow().login.busy())
                    .on_click(cx.listener(|this, _, _, cx| this.login(cx))),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("扫码和导入需要访问小米服务；日常设备控制只使用局域网。")),
            )
            .when(self.session.borrow().login.busy(), |d| {
                d.child(
                    Button::new("cancel-login")
                        .label(t("取消导入"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.borrow().login.cancel();
                            this.qr = None;
                            this.status = "导入已取消".into();
                            cx.notify();
                        })),
                )
            })
            .child(self.saved_login_controls(cx))
            .into_any_element()
    }
    fn bridge_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let info = self.bridge.info();
        let enabled = self.engine.store.config().bridge_enabled;
        let mut content = div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.heading(
                "Apple 家庭桥接",
                "让家庭 App、Siri 和家居中枢通过这台电脑控制设备。",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_4()
                    .rounded_lg()
                    .bg(cx.theme().accent)
                    .child(t("启用 HomeKit 桥"))
                    .child(
                        Switch::new("bridge-enable")
                            .checked(enabled)
                            .disabled(self.busy > 0 || self.engine.is_demo())
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.set_bridge_enabled(*on, cx);
                            })),
                    ),
            );
        content = content.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .p_4()
                .child(t("桥接时阻止闲置休眠"))
                .child(
                    Switch::new("keep-awake")
                        .checked(self.engine.store.config().keep_awake)
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            let on = *on;
                            this.run(cx, move |engine| {
                                engine.store.update(|c| c.keep_awake = on)?;
                                Ok("闲置休眠设置已保存".into())
                            });
                        })),
                ),
        );
        if let Some(error) = &info.error {
            content = content.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        if enabled && !info.running && info.error.is_some() {
            content = content.child(self.retry_bridge_button(cx));
        }
        let config = self.engine.store.config();
        let all_states = self.engine.states();
        let supported_count = all_states
            .iter()
            .filter(|state| !homekit_choices(Some(state), &config).is_empty())
            .count();
        let pending_specs = config.devices.iter().any(|d| {
            all_states
                .iter()
                .find(|s| s.device.did == d.did)
                .is_none_or(|s| !s.spec.is_loaded())
        });
        let skipped_bt = skipped_bluetooth_or_subdevice_count(&config);
        let section_state = HomeKitPairingSectionState::evaluate(
            enabled,
            info.running,
            info.paired,
            info.accessories,
            !config.devices.is_empty(),
            supported_count,
            pending_specs,
            !info.code.is_empty(),
        );
        let en = mijialan_core::localization::english();
        if info.running {
            content = content.child(div().child(if en {
                format!(
                    "{} · {} bridged · port {}",
                    if info.paired { "Paired" } else { "Unpaired" },
                    info.accessories,
                    info.port
                )
            } else {
                format!(
                    "{} · 已桥接 {} 台设备 · 端口 {}",
                    if info.paired {
                        "已配对"
                    } else {
                        "等待配对"
                    },
                    info.accessories,
                    info.port
                )
            }));
            match section_state {
                HomeKitPairingSectionState::Hidden => {}
                HomeKitPairingSectionState::PairedEmpty => {
                    content = content.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_4()
                            .rounded_lg()
                            .bg(cx.theme().accent)
                            .child(
                                div().font_weight(FontWeight::SEMIBOLD).child(if en {
                                    "Bridge Paired · 0 Accessories"
                                } else {
                                    "桥接已完成配对，当前为 0 个配件"
                                }),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if en {
                                        "The bridge is already paired (find it under Home Settings → Home Hubs & Bridges), but nothing appears in Home rooms while 0 accessories are exposed. Enable or import supported devices below and they will appear automatically."
                                    } else {
                                        "桥接已在 iPhone「家庭」中（可在「家庭设置 → 中枢与桥接」找到），因为目前没有暴露给「家庭」的设备，房间视图中不会显示配件。在下方开启或导入支持的设备后会自动出现。"
                                    }),
                            )
                            .when(skipped_bt > 0 && supported_count == 0, |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(if en {
                                            "Skipped Bluetooth, Bluetooth Mesh, and gateway subdevices cannot be bridged over the LAN or proxied through a gateway."
                                        } else {
                                            "未导入的蓝牙、蓝牙 Mesh 或网关子设备无法经由局域网或网关代理接入「家庭」。"
                                        }),
                                )
                            }),
                    );
                }
                HomeKitPairingSectionState::UnpairedNoAccessories(reason) => {
                    content = content.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_4()
                            .rounded_lg()
                            .bg(cx.theme().accent)
                            .child(
                                div().font_weight(FontWeight::SEMIBOLD).child(if en {
                                    "No Devices Available to Add to Home"
                                } else {
                                    "暂时没有可加入「家庭」的设备"
                                }),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(reason.hint(en)),
                            )
                            .when(
                                reason == EmptyPairingReason::NoSupportedDevices && skipped_bt > 0,
                                |d| {
                                    d.child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(if en {
                                                "Bluetooth, Bluetooth Mesh, and gateway subdevices do not support direct LAN control and cannot be proxied through a gateway."
                                            } else {
                                                "蓝牙、蓝牙 Mesh 和网关子设备不支持局域网直连，也无法通过网关代理接入「家庭」。"
                                            }),
                                    )
                                },
                            ),
                    );
                }
                HomeKitPairingSectionState::Pairing => {
                    self.qr_counter += 1;
                    let path = self.assets.qr(&info.uri, self.qr_counter);
                    content = content
                        .when_some(path, |d, path| {
                            d.child(
                                div()
                                    .w(px(240.))
                                    .h(px(240.))
                                    .p_2()
                                    .bg(rgb(0xffffff))
                                    .rounded_xl()
                                    .child(svg().path(path).size_full().text_color(rgb(0x000000))),
                            )
                        })
                        .child(
                            div()
                                .text_2xl()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(info.code),
                        )
                        .child(div().text_sm().child(t(
                            "在 iPhone「家庭」中添加配件并扫描二维码，确认添加未认证配件。",
                        )))
                        .child(self.refresh_pairing_button(cx));
                }
            }
        }
        if section_state.shows_pairing_diagnostics(self.bridge.setup_attempt().is_some()) {
            content = content.child(self.pairing_diagnostics_button(cx));
        }
        for state in all_states {
            let did = state.device.did.clone();
            let choices = homekit_choices(Some(&state), &config);
            let supported = !choices.is_empty();
            let shown = choices.iter().filter(|(_, selected)| *selected).count();
            let included = state.device.bridged && shown > 0;
            let key = format!("home:{did}");
            let expanded = self.session.borrow().home_expanded.contains(&key);
            let detail = if supported {
                homekit_count(if included { shown } else { 0 }, choices.len())
            } else {
                homekit_unavailable(Some(&state))
            };
            let summary = div()
                .id(SharedString::from(key.clone()))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(state.device.name)
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail),
                )
                .when(supported, |row| {
                    row.cursor_pointer()
                        .child(div().text_xs().child(t(if expanded {
                            "收起家庭控件"
                        } else {
                            "展开家庭控件"
                        })))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.toggle_home_expansion(&key, cx)),
                        )
                });
            let device_id = did.clone();
            content = content.child(
                div()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .p_3()
                            .child(summary)
                            .child(
                                Switch::new(SharedString::from(format!("bridge-device:{did}")))
                                    .checked(included)
                                    .disabled(self.busy > 0 || !supported)
                                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                        this.change_home_selection(
                                            device_id.clone(),
                                            None,
                                            *on,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .when(expanded, |row| {
                        row.child(self.wide_home_services(
                            &did,
                            &state.device.model,
                            choices,
                            included,
                            cx,
                        ))
                    }),
            );
        }
        content
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "关闭控件会将它从「家庭」的场景和自动化中移除。全部关闭会隐藏设备。",
                    )),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(if cfg!(target_os = "linux") {
                        "最小化窗口可保持家庭桥运行。托盘可见时也可以关闭窗口收起。"
                    } else {
                        "桥运行时需要电脑保持开机和网络连接。关闭窗口后继续在托盘后台运行。"
                    })),
            )
            .into_any_element()
    }

    fn wide_home_services(
        &self,
        did: &str,
        model: &str,
        choices: Vec<(HomeService, bool)>,
        included: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (advanced, main): (Vec<_>, Vec<_>) = choices
            .into_iter()
            .partition(|(service, _)| service.advanced_for(model));
        let mut list = div().pl_6().pr_3().pb_2();
        for (service, selected) in main {
            list = list.child(self.wide_home_service(did, service, selected, included, cx));
        }
        if !advanced.is_empty() {
            let key = format!("home-advanced:{did}");
            let open = self.session.borrow().home_expanded.contains(&key);
            list = list.child(
                div()
                    .id(SharedString::from(key.clone()))
                    .py_2()
                    .cursor_pointer()
                    .child(format!(
                        "{} {} ({})",
                        if open { "▾" } else { "▸" },
                        t("高级项目"),
                        advanced.len()
                    ))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_home_expansion(&key, cx)),
                    ),
            );
            if open {
                for (service, selected) in advanced {
                    list = list.child(self.wide_home_service(did, service, selected, included, cx));
                }
            }
        }
        list
    }

    fn wide_home_service(
        &self,
        did: &str,
        service: HomeService,
        selected: bool,
        included: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let did = did.to_owned();
        div()
            .flex()
            .items_center()
            .gap_2()
            .py_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(service.title().to_owned())
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(service.detail()),
                    ),
            )
            .child(
                Switch::new(SharedString::from(format!(
                    "home-service:{did}:{}",
                    service.key
                )))
                .checked(included && selected)
                .disabled(!included || self.busy > 0)
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    this.change_home_selection(did.clone(), Some(service.key.clone()), *on, cx);
                })),
            )
    }
    fn settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let config = self.engine.store.config();
        let mut languages = div().flex().gap_2();
        for (code, label) in [("", "跟随系统"), ("zh-CN", "简体中文"), ("en", "English")] {
            let selected = config.language == code;
            languages = languages.child(
                Button::new(SharedString::from(format!("lang:{code}")))
                    .label(t(label))
                    .when(selected, |b| b.primary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let code = code.to_string();
                        mijialan_core::localization::configure(&code);
                        gpui_component::set_locale(if mijialan_core::localization::english() {
                            "en"
                        } else {
                            "zh-CN"
                        });
                        this.run(cx, move |engine| {
                            engine.store.update(|c| c.language = code)?;
                            Ok("语言设置已保存".into())
                        });
                    })),
            );
        }
        let mut appearance = div().flex().gap_2();
        for (preference, title) in [("", "自动"), ("light", "浅色"), ("dark", "深色")] {
            appearance = appearance.child(
                Button::new(SharedString::from(format!("appearance:{preference}")))
                    .label(t(title))
                    .when(config.appearance == preference, |button| button.primary())
                    .disabled(self.busy > 0)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change_appearance(preference.into(), window, cx);
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.heading(
                "设置",
                concat!("MijiaLAN Rust ", env!("CARGO_PKG_VERSION")),
                cx,
            ))
            .child(languages)
            .child(appearance)
            .child(self.setup_guide_button(cx))
            .child(self.saved_login_controls(cx))
            .when(!cfg!(target_os = "linux"), |view| {
                view.child(
                    Button::new("desktop-check-updates")
                        .label(cx.global::<crate::updater::Updater>().check_label())
                        .disabled(!cx.global::<crate::updater::Updater>().can_check())
                        .on_click(|_, _, cx| crate::updater::check(cx)),
                )
            })
            .when(cfg!(target_os = "linux"), |view| {
                view.child(
                    div()
                        .text_sm()
                        .child(cx.global::<crate::updater::Updater>().reason().to_owned()),
                )
            })
            .when(cx.global::<crate::updater::Updater>().enabled(), |view| {
                view.child(
                    Switch::new("desktop-automatic-checks")
                        .label(t("自动检查更新"))
                        .checked(
                            cx.global::<crate::updater::Updater>()
                                .automatically_checks(),
                        )
                        .on_click(|on, _, cx| {
                            cx.global::<crate::updater::Updater>()
                                .set_automatically_checks(*on);
                            cx.refresh_windows();
                        }),
                )
            })
            .when_some(
                cx.global::<crate::updater::Updater>()
                    .automatically_downloads(),
                |view, enabled| {
                    view.child(
                        Switch::new("desktop-automatic-downloads")
                            .label(t("退出时自动安装"))
                            .checked(enabled)
                            .disabled(
                                !cx.global::<crate::updater::Updater>()
                                    .automatically_checks(),
                            )
                            .on_click(|on, _, cx| {
                                cx.global::<crate::updater::Updater>()
                                    .set_automatically_downloads(*on);
                                cx.refresh_windows();
                            }),
                    )
                },
            )
            .when_some(
                cx.global::<crate::updater::Updater>().available(),
                |view, notice| view.child(div().text_sm().child(notice.label())),
            )
            .child(
                div()
                    .text_sm()
                    .child(cx.global::<crate::diagnostics::Diagnostics>().subtitle()),
            )
            .when_some(
                match cx
                    .global::<crate::diagnostics::Diagnostics>()
                    .upload_state()
                {
                    crate::diagnostics::UploadState::Sent(receipt) => Some(Ok(receipt)),
                    crate::diagnostics::UploadState::Failed(err) => Some(Err(err)),
                    _ => None,
                },
                |view, status| match status {
                    Ok(receipt) => view.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_sm()
                            .child(format!(
                                "{}{}",
                                if mijialan_core::localization::english() {
                                    "Sent · Code "
                                } else {
                                    "已发送 · 诊断码 "
                                },
                                receipt.code
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if let Some(parent) = receipt.parent_code {
                                        if mijialan_core::localization::english() {
                                            format!(
                                                "Linked to previous code {parent} for before/after comparison."
                                            )
                                        } else {
                                            format!("已关联上次诊断码 {parent} 供更新前后对比。")
                                        }
                                    } else {
                                        t("反馈问题时请附上该诊断码。")
                                    }),
                            ),
                    ),
                    Err(message) => view.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(format!("{} {message}", t("发送失败："))),
                    ),
                },
            )
            .when_some(
                {
                    let diag = cx.global::<crate::diagnostics::Diagnostics>();
                    let hide = matches!(
                        diag.upload_state(),
                        crate::diagnostics::UploadState::Sent(_)
                    );
                    (!hide).then(|| diag.saved_record()).flatten()
                },
                |view, record| {
                    let diag = cx.global::<crate::diagnostics::Diagnostics>();
                    let updated = diag.has_updated_since_saved();
                    let activity = diag.follow_up_activity();
                    let busy = diag.busy();
                    let can_send = diag.can_send() && !self.engine.is_demo();
                    let code_for_copy = record.code.clone();
                    let code_for_resend = record.code.clone();
                    let copied = diag.copied_code().as_deref() == Some(record.code.as_str());
                    let is_resolved = matches!(
                        &activity,
                        crate::diagnostics::FollowUpActivity::Verified(check)
                            if check.verdict == VerificationVerdict::LooksResolved
                    );
                    view.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .text_sm()
                                    .child(format!(
                                        "{} · {}",
                                        t(if updated {
                                            "上次诊断（已更新，可复检）"
                                        } else {
                                            "上次诊断"
                                        }),
                                        record.code
                                    )),
                            )
                            .when_some(
                                match activity {
                                    crate::diagnostics::FollowUpActivity::VerifyingLocalFix => {
                                        Some(t("正在本机实时探测设备与家庭桥状态…"))
                                    }
                                    crate::diagnostics::FollowUpActivity::Verified(check) => {
                                        Some(check.summary_text())
                                    }
                                    _ => None,
                                },
                                |card, text| {
                                    card.child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(text),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        Button::new("desktop-copy-prev-code")
                                            .label(t(if copied {
                                                "已复制"
                                            } else {
                                                "复制上次诊断码"
                                            }))
                                            .on_click(move |_, _, cx| {
                                                crate::diagnostics::copy_code(
                                                    code_for_copy.clone(),
                                                    cx,
                                                )
                                            }),
                                    )
                                    .child(
                                        Button::new("desktop-local-check")
                                            .label(t("本地复检"))
                                            .disabled(busy)
                                            .on_click(|_, _, cx| {
                                                crate::diagnostics::verify_saved_fix(cx)
                                            }),
                                    )
                                    .when(is_resolved, |row| {
                                        row.child(
                                            Button::new("desktop-resolved-clear")
                                                .primary()
                                                .label(t("已解决 · 清除"))
                                                .disabled(busy)
                                                .on_click(|_, _, cx| {
                                                    crate::diagnostics::confirm_saved_resolved(cx)
                                                }),
                                        )
                                    })
                                    .when(!is_resolved, |row| {
                                        row.child(
                                            Button::new("desktop-resend-followup")
                                                .label(t("关联此码重发"))
                                                .disabled(!can_send)
                                                .on_click(move |_, _, cx| {
                                                    crate::diagnostics::send_with_follow_up(
                                                        Some(code_for_resend.clone()),
                                                        cx,
                                                    )
                                                }),
                                        )
                                        .child(
                                            Button::new("desktop-dismiss-saved")
                                                .label(t("清除记录"))
                                                .disabled(busy)
                                                .on_click(|_, _, cx| {
                                                    crate::diagnostics::dismiss_saved_record(cx)
                                                }),
                                        )
                                    }),
                            ),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when_some(
                        match cx
                            .global::<crate::diagnostics::Diagnostics>()
                            .upload_state()
                        {
                            crate::diagnostics::UploadState::Sent(receipt) => Some(receipt.code),
                            _ => None,
                        },
                        |row, code| {
                            let copied = cx
                                .global::<crate::diagnostics::Diagnostics>()
                                .copied_code()
                                .as_deref()
                                == Some(code.as_str());
                            row.child(
                                Button::new("desktop-copy-diagnostic-code")
                                    .primary()
                                    .label(t(if copied {
                                        "已复制"
                                    } else {
                                        "复制诊断码"
                                    }))
                                    .on_click(move |_, _, cx| {
                                        crate::diagnostics::copy_code(code.clone(), cx)
                                    }),
                            )
                        },
                    )
                    .child({
                        let diag = cx.global::<crate::diagnostics::Diagnostics>();
                        let sending = diag.sending();
                        let sent_before = matches!(
                            diag.upload_state(),
                            crate::diagnostics::UploadState::Sent(_)
                        );
                        let label = if sending {
                            t("正在读取并发送…")
                        } else {
                            diag.send_button_label()
                        };
                        Button::new("desktop-send-diagnostics")
                            .when(!sent_before, |b| b.primary())
                            .label(label)
                            .disabled(!diag.can_send() || self.engine.is_demo())
                            .on_click(|_, _, cx| crate::diagnostics::send(cx))
                    })
                    .child(
                        Button::new("desktop-export-diagnostics")
                            .label(t("导出诊断信息"))
                            .disabled(cx.global::<crate::diagnostics::Diagnostics>().busy())
                            .on_click(|_, _, cx| crate::diagnostics::export(cx, false)),
                    )
                    .child(
                        Button::new("desktop-email-diagnostics")
                            .label(t("用邮件发送"))
                            .disabled(cx.global::<crate::diagnostics::Diagnostics>().busy())
                            .on_click(|_, _, cx| crate::diagnostics::export(cx, true)),
                    )
                    .when(
                        matches!(
                            cx.global::<crate::diagnostics::Diagnostics>().state(),
                            crate::diagnostics::ExportState::Exported(_)
                        ),
                        |row| {
                            row.child(
                                Button::new("desktop-reveal-diagnostics")
                                    .label(t("在文件夹中显示"))
                                    .on_click(|_, _, cx| crate::diagnostics::reveal(cx)),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        self.engine
                            .store
                            .root()
                            .map(|p| format!("应用数据：{}", p.display()))
                            .unwrap_or("演示模式：只使用内存数据".into()),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .child(t("添加设备 ⌘N / Ctrl+N；刷新 ⌘R / F5；设置 ⌘, / Ctrl+,。")),
            )
            .into_any_element()
    }
    fn feedback_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.session.borrow().feedback_category;
        let link_saved = self.session.borrow().feedback_link_saved;
        let show_manual = self.session.borrow().feedback_show_manual_code;
        let text_value = self.feedback_input.read(cx).value().to_string();
        let char_count = text_value.chars().count().min(MAX_FEEDBACK_MESSAGE_CHARS);
        let has_content = selected.is_some() || !text_value.trim().is_empty();
        let diag = cx.global::<crate::diagnostics::Diagnostics>();
        let upload_state = diag.feedback_upload_state();
        let copied_code = diag.feedback_copied_code();
        let saved_record = diag.saved_record();
        let updated = diag.has_updated_since_saved();
        let activity = diag.follow_up_activity();
        let hints = diag.local_environment_hints();
        let busy = diag.busy();
        let active_parent =
            self.active_follow_up_code(saved_record.as_ref().map(|r| r.code.as_str()), cx);
        let normalized_parent = active_parent.as_deref().and_then(normalize_report_code);
        let manual_valid =
            self.manual_code_valid(saved_record.as_ref().map(|r| r.code.as_str()), cx);
        let can_submit = (has_content || normalized_parent.is_some())
            && manual_valid
            && diag.can_send()
            && !self.engine.is_demo();
        let button_label = diag.feedback_button_label(normalized_parent.as_deref());
        let en = mijialan_core::localization::english();
        let guide_hint = FeedbackCategory::placeholder(selected, en);

        let mut root = div()
            .flex()
            .flex_col()
            .gap_4()
            .max_w(px(640.))
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("遇到问题？")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "选择问题类型或填写现象描述，当前零隐私技术快照将一并发送。",
                    )),
            );

        if let Some(record) = &saved_record {
            let code = record.code.clone();
            let copy_target = code.clone();
            let copied = copied_code.as_deref() == Some(code.as_str());
            let current_ver = crate::diagnostics::application_info().version;
            let subtitle = if updated && !record.app_version.is_empty() && !current_ver.is_empty() {
                format!("v{} → v{current_ver}", record.app_version)
            } else if !record.app_version.is_empty() {
                format!("v{}", record.app_version)
            } else {
                String::new()
            };
            root = root.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(
                                        format!(
                                            "{} · {code}",
                                            t(if updated {
                                                "更新后复检"
                                            } else {
                                                "上次诊断"
                                            })
                                        ),
                                    ))
                                    .when(!subtitle.is_empty(), |col| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(subtitle),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(
                                        Button::new("wide-copy-saved-code")
                                            .label(t(if copied { "已复制" } else { "复制" }))
                                            .on_click(move |_, _, cx| {
                                                crate::diagnostics::copy_feedback_code(
                                                    copy_target.clone(),
                                                    cx,
                                                )
                                            }),
                                    )
                                    .child(
                                        Button::new("wide-dismiss-saved-code")
                                            .label(t("清除记录"))
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.session.borrow_mut().feedback_link_saved =
                                                    false;
                                                crate::diagnostics::dismiss_saved_record(cx);
                                            })),
                                    ),
                            ),
                    )
                    .when_some(
                        match &activity {
                            crate::diagnostics::FollowUpActivity::VerifyingLocalFix => {
                                Some(t("正在本机实时探测设备与家庭桥状态…"))
                            }
                            crate::diagnostics::FollowUpActivity::Verified(check) => {
                                Some(check.summary_text())
                            }
                            _ => None,
                        },
                        |card, msg| {
                            card.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(msg),
                            )
                        },
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("wide-local-check")
                                    .label(t("本地复检"))
                                    .disabled(busy)
                                    .on_click(|_, _, cx| crate::diagnostics::verify_saved_fix(cx)),
                            )
                            .child(
                                Button::new("wide-resolved-clear")
                                    .label(t("已解决 · 清除"))
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.session.borrow_mut().feedback_link_saved = false;
                                        crate::diagnostics::confirm_saved_resolved(cx);
                                    })),
                            ),
                    )
                    .child(
                        Switch::new("wide-link-saved-report")
                            .checked(link_saved)
                            .label(if en {
                                format!("Issue persists · Link {code} when sending")
                            } else {
                                format!("仍有问题 · 本次发送关联 {code}")
                            })
                            .on_click(cx.listener(|this, on, _, cx| {
                                this.session.borrow_mut().feedback_link_saved = *on;
                                cx.notify();
                            })),
                    ),
            );
        } else if let crate::diagnostics::FollowUpActivity::ConfirmedResolved(code) = &activity {
            root = root.child(
                div()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if en {
                        format!("Marked {code} resolved and cleared the local baseline.")
                    } else {
                        format!("已标记 {code} 解决，并已清除本机复检基线。")
                    }),
            );
        }

        for (idx, hint) in hints.iter().enumerate() {
            let mut card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border);
            let mut header = div().flex().items_center().justify_between().gap_2().child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(hint.title()),
            );
            match &hint.kind {
                LocalEnvironmentHintKind::TokenRejected { .. } => {
                    header = header.child(
                        Button::new(SharedString::from(format!("wide-hint-reimport-{idx}")))
                            .label(t("去重新导入"))
                            .on_click(cx.listener(|this, _, _, cx| this.go(Page::Login, cx))),
                    );
                }
                LocalEnvironmentHintKind::NetworkIsolation { .. } => {
                    header = header.child(
                        Button::new(SharedString::from(format!("wide-hint-rescan-{idx}")))
                            .label(t("重新扫描"))
                            .disabled(self.busy > 0)
                            .on_click(cx.listener(|this, _, _, cx| this.discover(cx))),
                    );
                }
                LocalEnvironmentHintKind::LanDiscoveryBlocked { .. } => {
                    header = header.child(
                        Button::new(SharedString::from(format!("wide-hint-rescan-{idx}")))
                            .label(t("重新扫描"))
                            .disabled(self.busy > 0)
                            .on_click(cx.listener(|this, _, _, cx| this.discover(cx))),
                    );
                }
                LocalEnvironmentHintKind::ProtocolAdaptationNeeded { .. }
                | LocalEnvironmentHintKind::NoBridgeableHomeKitDevices { .. } => {}
            }
            card = card.child(header).child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(hint.detail()),
            );
            root = root.child(card);
        }

        root = root
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("问题类型")),
                    )
                    .child(div().flex().flex_wrap().gap_2().children(
                        FeedbackCategory::ALL.into_iter().map(|cat| {
                            let is_on = selected == Some(cat);
                            let label_text = if en { cat.en_label() } else { cat.zh_label() };
                            Button::new(SharedString::from(format!(
                                "wide-feedback-cat:{}",
                                cat.as_str()
                            )))
                            .when(is_on, |b| b.primary())
                            .label(label_text)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.toggle_feedback_category(cat, cx);
                                },
                            ))
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t("问题描述")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{char_count}/{MAX_FEEDBACK_MESSAGE_CHARS}")),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(guide_hint),
                    )
                    .child(Input::new(&self.feedback_input).h(px(108.))),
            );

        if saved_record.is_none() {
            if show_manual {
                root = root.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(t("关联旧诊断码")),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.feedback_parent_input)),
                                )
                                .child(
                                    Button::new("wide-cancel-manual-code")
                                        .label(t("取消"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let mut s = this.session.borrow_mut();
                                            s.feedback_show_manual_code = false;
                                            s.feedback_manual_code.clear();
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(!manual_valid, |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().danger)
                                    .child(t("请输入形如 MJ-XXXX-XXXX 的 8 位诊断码。")),
                            )
                        }),
                );
            } else {
                root = root.child(
                    Button::new("wide-show-manual-code")
                        .label(t("更新后问题仍在？关联之前的诊断码…"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.borrow_mut().feedback_show_manual_code = true;
                            cx.notify();
                        })),
                );
            }
        }

        root
            .when_some(
                match upload_state {
                    crate::diagnostics::UploadState::Sent(receipt) => Some(Ok(receipt)),
                    crate::diagnostics::UploadState::Failed(message) => Some(Err(message)),
                    _ => None,
                },
                |view, outcome| match outcome {
                    Ok(receipt) => {
                        let code = receipt.code;
                        let copied = copied_code.as_deref() == Some(code.as_str());
                        let copy_target = code.clone();
                        view.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .p_3()
                                .rounded_lg()
                                .border_1()
                                .border_color(cx.theme().border)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(format!(
                                                    "{} · {code}",
                                                    t("已发送至诊断后台")
                                                )),
                                        )
                                        .child(
                                            Button::new("wide-copy-feedback-code")
                                                .primary()
                                                .label(t(if copied {
                                                    "已复制"
                                                } else {
                                                    "复制诊断码"
                                                }))
                                                .on_click(move |_, _, cx| {
                                                    crate::diagnostics::copy_feedback_code(
                                                        copy_target.clone(),
                                                        cx,
                                                    )
                                                }),
                                        ),
                                )
                                .when_some(receipt.parent_code, |card, parent| {
                                    card.child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(if en {
                                                format!(
                                                    "Linked to previous code {parent} for before/after comparison."
                                                )
                                            } else {
                                                format!(
                                                    "已关联原诊断码 {parent}，便于对比更新前后状态。"
                                                )
                                            }),
                                    )
                                })
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(t("本机已记录异常基线，更新后续版本后可回到此处点击「本地复检」验证；如需联系开发者，请在 GitHub Issue 中附上该诊断码。")),
                                ),
                        )
                    }
                    Err(message) => view.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(format!("{} {message}", t("发送失败："))),
                    ),
                },
            )
            .child(
                div().flex().items_center().gap_2().child(
                    Button::new("wide-submit-feedback")
                        .primary()
                        .label(button_label)
                        .disabled(!can_submit)
                        .on_click(cx.listener(|this, _, _, cx| this.submit_feedback(cx))),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "不收集设备名称、房间名、实时读数、账号凭据或网络地址；填写内容中的敏感信息会自动脱敏。",
                    )),
            )
            .into_any_element()
    }
    fn panel(
        &mut self,
        content: AnyElement,
        scroll: ScrollHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("menubar-panel")
            .key_context("MijiaLAN")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(cx.listener(|this, _: &AddDevice, _, cx| this.go(Page::Add, cx)))
            .on_action(cx.listener(|this, _: &Settings, _, cx| this.go(Page::Settings, cx)))
            .on_action(cx.listener(|_, _: &Dismiss, window, _| {
                crate::trace_panel("dismiss");
                window.remove_window();
            }))
            .size_full()
            .flex()
            .flex_col()
            .rounded_2xl()
            .overflow_hidden()
            .bg(cx.theme().background.opacity(0.94))
            .text_color(cx.theme().foreground)
            .font_family(".AppleSystemUIFont")
            .text_sm()
            .child(
                div()
                    .h(px(58.))
                    .flex_shrink_0()
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("panel-home")
                            .label("MijiaLAN")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.room = None;
                                this.go(Page::Devices, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("panel-refresh")
                                    .label(t("刷新"))
                                    .disabled(self.busy > 0)
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                            )
                            .child(Button::new("panel-feedback").label("?").on_click(
                                cx.listener(|this, _, _, cx| this.go(Page::Feedback, cx)),
                            ))
                            .child(Button::new("panel-settings").label(t("设置")).on_click(
                                cx.listener(|this, _, _, cx| this.go(Page::Settings, cx)),
                            )),
                    ),
            )
            .child(
                div()
                    .id("panel-scroll")
                    .track_scroll(&scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .child(content),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .children(
                        [
                            ("discover", "发现", Page::Discover),
                            ("add", "添加", Page::Add),
                            ("login", "扫码", Page::Login),
                            ("bridge", "家庭", Page::Bridge),
                        ]
                        .into_iter()
                        .map(|(id, label, page)| {
                            Button::new(id).label(t(label)).flex_1().on_click(
                                cx.listener(move |this, _, _, cx| this.go(page.clone(), cx)),
                            )
                        }),
                    ),
            )
            .child(
                div()
                    .min_h(px(38.))
                    .flex_shrink_0()
                    .px_4()
                    .py_2()
                    .text_xs()
                    .text_color(if self.error {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(t(if self.engine.is_demo() {
                        "演示设备 · 不发送网络指令"
                    } else {
                        &self.status
                    })),
            )
            .into_any_element()
    }
}
impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = self.session.borrow_mut().pending.take();
        if let Some(page) = pending {
            self.go(page, cx);
        }
        if cx.has_global::<crate::diagnostics::Diagnostics>()
            && cx
                .global::<crate::diagnostics::Diagnostics>()
                .take_feedback_draft_clear()
        {
            {
                let mut s = self.session.borrow_mut();
                s.feedback_category = None;
                s.feedback_message.clear();
                s.feedback_link_saved = false;
                s.feedback_show_manual_code = false;
                s.feedback_manual_code.clear();
            }
            self.feedback_input
                .update(cx, |state, cx| state.set_value(String::new(), window, cx));
            self.feedback_parent_input
                .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        }
        let current_fb = self.feedback_input.read(cx).value().to_string();
        if current_fb.chars().count() > MAX_FEEDBACK_MESSAGE_CHARS {
            let truncated: String = current_fb
                .chars()
                .take(MAX_FEEDBACK_MESSAGE_CHARS)
                .collect();
            self.feedback_input.update(cx, |state, cx| {
                state.set_value(truncated.clone(), window, cx);
            });
            self.session.borrow_mut().feedback_message = truncated;
        }
        let login = self.session.borrow().login.clone();
        if let Some(result) = login.take_finished() {
            self.qr = None;
            match result {
                Ok(message) => {
                    self.status = message;
                    self.error = false;
                    if self.page == Page::Login && !login.can_remember() {
                        self.page = self.guide_back(Page::Devices);
                        self.session.borrow_mut().guide_child = None;
                    }
                }
                Err(error) => {
                    self.status = error;
                    self.error = true;
                }
            }
        }
        match self.session.borrow().login.snapshot() {
            mijialan_core::import_job::Progress::Waiting(ticket) => {
                self.qr_counter += 1;
                self.qr = self.assets.qr(&ticket.login_url, self.qr_counter);
                if self.page == Page::Login {
                    self.status = if ticket.renewing_login {
                        "米家登录已过期，用米家 App 扫码后继续导入".into()
                    } else {
                        "用米家 App 扫描二维码，并在手机上确认".into()
                    };
                }
            }
            mijialan_core::import_job::Progress::Fetching => {
                if self.page == Page::Login {
                    self.status = "正在获取二维码…".into();
                }
            }
            mijialan_core::import_job::Progress::Importing if self.page == Page::Login => {
                self.qr = None;
                self.status = "正在导入设备…".into();
            }
            _ => {}
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            self.compact_render(window, cx)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let page = self.page.clone();
            let content = match page {
                Page::Devices => self.devices(cx),
                Page::Detail(did) => self.detail(&did, window, cx),
                Page::Add => self.add_page(cx),
                Page::Discover => self.discover_page(cx),
                Page::Login => self.login_page(cx),
                Page::Guide => self.setup_guide(false, cx),
                Page::Bridge => self.bridge_page(cx),
                Page::PairingDiagnostics => self.pairing_diagnostics(false, cx),
                Page::Settings => self.settings(cx),
                Page::Feedback => self.feedback_page(cx),
                Page::DevicesManagement => self.devices(cx),
            };
            let scroll = self
                .session
                .borrow_mut()
                .scrolls
                .entry(format!("{:?}", self.page))
                .or_default()
                .clone();
            if cfg!(target_os = "macos") {
                return self.panel(content, scroll, cx);
            }
            let body = div()
                .key_context("MijiaLAN")
                .track_focus(&self.focus)
                .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
                .on_action(cx.listener(|this, _: &AddDevice, _, cx| this.go(Page::Add, cx)))
                .on_action(cx.listener(|this, _: &Settings, _, cx| this.go(Page::Settings, cx)))
                .w_full()
                .flex_1()
                .min_h_0()
                .flex()
                .bg(cx.theme().background)
                .text_color(cx.theme().foreground)
                .font_family(if cfg!(target_os = "macos") {
                    ".AppleSystemUIFont"
                } else {
                    "sans-serif"
                })
                .text_sm()
                .child(self.sidebar(cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .h(px(60.))
                                .flex_shrink_0()
                                .px_8()
                                .flex()
                                .items_center()
                                .justify_between()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(if self.engine.is_demo() {
                                            "演示模式"
                                        } else {
                                            "局域网直连"
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(
                                            Button::new("refresh")
                                                .label(t("刷新"))
                                                .disabled(self.busy > 0)
                                                .on_click(
                                                    cx.listener(|this, _, _, cx| this.refresh(cx)),
                                                ),
                                        )
                                        .child(
                                            Button::new("top-feedback")
                                                .label(t("遇到问题？"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.go(Page::Feedback, cx)
                                                })),
                                        )
                                        .child(
                                            Button::new("top-add")
                                                .primary()
                                                .label(t("＋ 添加设备"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.go(Page::Add, cx)
                                                })),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .id("content-scroll")
                                .track_scroll(&scroll)
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .p_8()
                                .when(self.guide_back(Page::Devices) == Page::Guide, |view| {
                                    view.child(
                                        Button::new("back-to-setup-guide")
                                            .label(t("返回引导教程"))
                                            .mb_4()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.go(Page::Guide, cx)
                                            })),
                                    )
                                })
                                .child(content),
                        )
                        .child(
                            div()
                                .min_h(px(42.))
                                .flex_shrink_0()
                                .px_8()
                                .py_3()
                                .border_t_1()
                                .border_color(cx.theme().border)
                                .text_xs()
                                .text_color(if self.error {
                                    cx.theme().danger
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .child(format!(
                                    "{}{}",
                                    if self.busy > 0 { "◌  " } else { "" },
                                    t(&self.status)
                                )),
                        ),
                );
            div()
                .size_full()
                .flex()
                .flex_col()
                .when(
                    matches!(window.window_decorations(), Decorations::Client { .. }),
                    |layout| {
                        layout.child(
                            gpui_component::TitleBar::new()
                                .text_sm()
                                .child("MijiaLAN Rust"),
                        )
                    },
                )
                .child(body)
                .into_any_element()
        }
    }
}
impl Drop for Dashboard {
    fn drop(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.compact_cleanup_edits();
        crate::trace_panel("released");
        let mut saved = self.session.borrow_mut();
        saved.page = self.page.clone();
        saved.room = self.room.clone();
        saved.drafts = self.drafts.clone();
    }
}

fn slider_model(min: f32, max: f32, step: f32, value: f32) -> SliderState {
    // The widget clamps during each builder call. Widen its default 0..100 range before narrowing.
    SliderState::new()
        .max(max.max(100.))
        .min(min)
        .max(max)
        .step(step)
        .default_value(value.clamp(min, max))
}
#[cfg(test)]
mod tests {
    use super::{EmptyPairingReason, HomeKitPairingSectionState, slider_model};
    use gpui_component::slider::SliderValue;
    use mijialan_core::Engine;
    #[test]
    fn real_device_ranges_can_initialize_sliders() {
        for (min, max, step, value) in [
            (2700., 6500., 1., 4200.),
            (-50., -10., 0.5, -20.),
            (1., 100., 1., 50.),
        ] {
            let slider = slider_model(min, max, step, value);
            assert_eq!(slider.value(), SliderValue::Single(value));
        }
        for state in Engine::demo().states() {
            for property in state.spec.properties.iter().filter(|p| p.writable) {
                if let Some([min, max, step]) = property.range.filter(|r| r[0] < r[1]) {
                    let _ = slider_model(min as f32, max as f32, step as f32, min as f32);
                }
            }
        }
    }

    #[test]
    fn homekit_pairing_section_hides_empty_bridge_qr_and_explains_paired_zero_accessories() {
        let eval = |enabled, running, paired, exposed, has_devices, supported, pending| {
            HomeKitPairingSectionState::evaluate(
                enabled,
                running,
                paired,
                exposed,
                has_devices,
                supported,
                pending,
                true,
            )
        };
        assert_eq!(
            eval(false, true, false, 1, true, 1, false),
            HomeKitPairingSectionState::Hidden
        );
        assert_eq!(
            eval(true, false, false, 1, true, 1, false),
            HomeKitPairingSectionState::Hidden
        );

        assert_eq!(
            eval(true, true, false, 0, false, 0, false),
            HomeKitPairingSectionState::UnpairedNoAccessories(EmptyPairingReason::NoDevices)
        );
        assert_eq!(
            eval(true, true, false, 0, true, 2, false),
            HomeKitPairingSectionState::UnpairedNoAccessories(EmptyPairingReason::AllDisabled)
        );
        assert_eq!(
            eval(true, true, false, 0, true, 0, true),
            HomeKitPairingSectionState::UnpairedNoAccessories(EmptyPairingReason::WaitingForSpecs)
        );
        assert_eq!(
            eval(true, true, false, 0, true, 0, false),
            HomeKitPairingSectionState::UnpairedNoAccessories(
                EmptyPairingReason::NoSupportedDevices
            )
        );

        assert_eq!(
            eval(true, true, false, 1, true, 1, false),
            HomeKitPairingSectionState::Pairing
        );
        assert_eq!(
            eval(true, true, true, 0, true, 0, false),
            HomeKitPairingSectionState::PairedEmpty
        );
        assert_eq!(
            eval(true, true, true, 1, true, 1, false),
            HomeKitPairingSectionState::Hidden
        );

        let unpaired_empty = eval(true, true, false, 0, true, 0, false);
        assert!(!unpaired_empty.shows_pairing_diagnostics(false));
        assert!(unpaired_empty.shows_pairing_diagnostics(true));
        assert!(HomeKitPairingSectionState::Pairing.shows_pairing_diagnostics(false));
        assert!(HomeKitPairingSectionState::PairedEmpty.shows_pairing_diagnostics(false));
    }
}
