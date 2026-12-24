//! Compact control center shared by macOS menu bar and Windows notification area.
//! All commands still use the shared engine and existing HomeKit identity.
use super::*;
#[cfg(target_os = "macos")]
use crate::macos as native_panel;
#[cfg(target_os = "windows")]
use crate::windows_panel as native_panel;
use gpui_component::{
    Sizable,
    button::ButtonCustomVariant,
    menu::{ContextMenuExt, DropdownMenu, PopupMenuItem},
};
use std::cell::Cell;

#[derive(Default)]
pub(super) struct PanelSession {
    selected_offline: Option<String>,
    expanded: BTreeSet<String>,
    region: Option<String>,
    manual: [String; 3],
    last_scan: Option<std::time::Instant>,
    numeric_drafts: BTreeMap<String, String>,
    heights: BTreeMap<String, f32>,
}
impl PanelSession {
    pub(super) fn height(&self, page: &Page) -> f32 {
        self.heights
            .get(&format!("{page:?}"))
            .copied()
            .unwrap_or(if *page == Page::Feedback { 436. } else { 495. })
    }
}
#[derive(Default)]
pub(super) struct PanelState {
    measured_height: Rc<Cell<f32>>,
    inputs: BTreeMap<String, Entity<InputState>>,
    edited: BTreeSet<String>,
    dragging: Option<String>,
    pending: BTreeMap<String, (String, String, Value)>,
    sending: BTreeSet<String>,
    remove_confirmation: Option<String>,
    reset_confirmation: bool,
    focuses: BTreeMap<String, FocusHandle>,
    scanning: bool,
    status_has_devices: Option<bool>,
}
#[derive(Clone, Copy)]
struct Palette {
    panel: Hsla,
    tile: Hsla,
    subtle: Hsla,
    icon: Hsla,
    primary: Hsla,
    secondary: Hsla,
    tertiary: Hsla,
    blue: Hsla,
    line: Hsla,
    dark: bool,
}
impl Palette {
    fn new(cx: &App) -> Self {
        let dark = cx.theme().mode.is_dark();
        Self {
            panel: rgb(if dark { 0x28282c } else { 0xfafafc }).into(),
            tile: rgb(if dark { 0x3b3b3f } else { 0xe9e9eb }).into(),
            subtle: rgb(if dark { 0x333337 } else { 0xf1f1f3 }).into(),
            icon: rgb(if dark { 0x535357 } else { 0xdcdce0 }).into(),
            primary: rgb(if dark { 0xdddddf } else { 0x252527 }).into(),
            secondary: rgb(if dark { 0x9d9d9f } else { 0x7d7d82 }).into(),
            tertiary: rgb(if dark { 0x747478 } else { 0xaaaab0 }).into(),
            blue: rgb(if dark { 0x009aff } else { 0x007aff }).into(),
            line: rgb(if dark { 0x47474b } else { 0xdddddf }).into(),
            dark,
        }
    }
}
fn l(zh: &str, en: &str) -> String {
    if mijialan_core::localization::english() {
        en.into()
    } else {
        zh.into()
    }
}
fn label(value: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    div()
        .text_size(px(size))
        .line_height(px(size + 3.))
        .text_color(color)
        .child(value.into())
}
fn divider(p: Palette) -> Div {
    div().h(px(0.5)).flex_shrink_0().bg(p.line)
}
fn group(p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .rounded(px(12.))
        .bg(p.subtle)
        .overflow_hidden()
        .border(px(0.5))
        .border_color(p.line.opacity(0.5))
}
fn navigation_row(id: impl Into<SharedString>, p: Palette) -> Stateful<Div> {
    let id = id.into();
    let highlight_group: SharedString = format!("navigation-row:{id}").into();
    div()
        .id(id.clone())
        .group(highlight_group.clone())
        .relative()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(12.))
        .py(px(11.))
        .cursor_pointer()
        .child(
            // Round the highlight itself: GPUI's rectangular overflow clip
            // cannot preserve a parent card's curved corners.
            div()
                .id(SharedString::from(format!("navigation-row-highlight:{id}")))
                .absolute()
                .left(px(6.))
                .right(px(6.))
                .top(px(3.))
                .bottom(px(3.))
                .rounded(px(7.))
                .group_hover(highlight_group.clone(), move |s| {
                    s.bg(p.primary.opacity(0.025))
                })
                .group_active(highlight_group, move |s| s.bg(p.primary.opacity(0.07))),
        )
}
fn section(title: impl Into<SharedString>, p: Palette) -> Div {
    div().flex().flex_col().gap(px(8.)).child(
        label(title, 13., p.primary)
            .font_weight(FontWeight::SEMIBOLD)
            .pl(px(3.)),
    )
}
fn number(value: f64) -> String {
    if value.fract().abs() < 0.001 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}
fn device_name(device: &mijialan_core::Device) -> String {
    let mut name = device.name.as_str();
    let room_prefix = format!("{}-", device.room);
    if !device.room.is_empty() && name.starts_with(&room_prefix) {
        name = &name[room_prefix.len()..];
    }
    for prefix in ["米家智能", "米家"] {
        if let Some(short) = name.strip_prefix(prefix) {
            name = short;
            break;
        }
    }
    let short = name.trim();
    if short.is_empty() {
        device.name.clone()
    } else {
        short.into()
    }
}
fn tile_name(device: &mijialan_core::Device) -> String {
    let title = device_name(device);
    let compact: String = title.chars().filter(|c| !c.is_whitespace()).collect();
    let factory = match device.model.as_str() {
        "zhimi.airpurifier.rma1" => {
            Some(("空气净化器4Lite", l("净化器 4 Lite", "Purifier 4 Lite")))
        }
        "chunmi.health_pot.a1" => Some(("多功能养生壶", l("养生壶", "Health Kettle"))),
        "careli.fryer.maf07c" => Some(("空气炸锅5.5L可视版", l("空气炸锅", "Air Fryer"))),
        "chunmi.cooker.cmwy3" => Some(("微压IH电饭煲3L", l("电饭煲 3L", "Rice Cooker 3L"))),
        "dmaker.fan.p28" => Some(("直流变频循环扇落地式", l("循环扇", "Circulation Fan"))),
        _ => None,
    };
    factory
        .filter(|(original, _)| compact == *original)
        .map(|(_, short)| short)
        .unwrap_or(title)
}
fn symbol(state: &DeviceState) -> &'static str {
    match state.spec.kind.as_str() {
        "light" => "lamp.desk",
        "air-conditioner" => "air.conditioner.horizontal",
        "fan" => "fan",
        "air-purifier" => "air.purifier",
        "outlet" | "switch" => "powerplug",
        "cooker" => "cooktop",
        "health-pot" => "mug",
        "juicer" => "carrot",
        "air-fryer" => "oven",
        "gateway" => "wifi.router",
        _ => "square.grid.2x2",
    }
}
fn primary_power(state: &DeviceState) -> Option<&Property> {
    state
        .spec
        .primary_power()
        .filter(|p| p.writable && p.format == "bool")
}
fn power_value(state: &DeviceState) -> Option<bool> {
    primary_power(state)
        .and_then(|p| state.values.get(&p.key()))
        .and_then(Value::as_bool)
}
fn issue(engine: &Engine, state: &DeviceState) -> (String, String, bool) {
    if engine.is_unsupported_bluetooth_mesh(&state.device.did) {
        return (
            l("蓝牙 Mesh", "Bluetooth Mesh"),
            l(
                "蓝牙 Mesh 设备需通过蓝牙网关接入，当前局域网直连协议暂不支持。",
                "Bluetooth Mesh devices require a gateway; direct LAN control is not supported.",
            ),
            false,
        );
    }
    let raw = state.error.as_deref().unwrap_or_default();
    if state.spec.properties.is_empty() && (raw.contains("规格") || raw.contains("MIoT")) {
        return (
            l("缺少设备规格", "Device Specification Missing"),
            l(
                "连接互联网后点「重试」，即可重新获取此型号的控制项。",
                "Connect to the internet and choose Retry to fetch the controls for this model.",
            ),
            true,
        );
    }
    if raw.contains("Token") || raw.contains("凭据") || raw.contains("校验") {
        return (
            l("需要重新导入", "Re-import Required"),
            l(
                "设备有回应，但保存的访问凭据无法通过验证。可在设置中重新导入设备。",
                "The device responds, but its saved credentials could not be verified. Re-import it in Settings.",
            ),
            true,
        );
    }
    if raw.is_empty() {
        return (
            l("检测中", "Checking"),
            l(
                "正在检查设备连接，状态会自动更新。",
                "Checking the connection. Status will update automatically.",
            ),
            false,
        );
    }
    if raw.contains("权限")
        || raw.contains("Permission denied")
        || raw.contains("Operation not permitted")
    {
        return (
            l("本地网络受限", "Local Network Blocked"),
            l(
                "系统或防火墙拒绝访问本地网络，请检查防火墙/专用网络设置后重试。",
                "Local network access was denied. Check firewall or Private network settings and retry.",
            ),
            true,
        );
    }
    if raw.contains("54321") {
        return (
            l("端口拒绝连接", "LAN Port Refused"),
            l(
                "该 IP 设备在线但未开放局域网控制端口（54321），可能不支持局域网直连或 IP 已变更。",
                "A device is online at this IP but refused LAN port 54321. It may not support direct LAN control or the IP changed.",
            ),
            false,
        );
    }
    let never_seen = engine
        .probe_diagnostics()
        .get(&state.device.did)
        .and_then(|p| p.last_seen)
        .is_none();
    if never_seen
        && engine
            .store
            .device_meta(&state.device.did)
            .and_then(|m| m.cloud_online)
            == Some(false)
    {
        return (
            l("云端离线", "Offline in Cloud"),
            l(
                "导入时在米家云端即显示离线（可能已断电或未联网）。通电联网后可重试。",
                "This device was already offline in Xiaomi Home when imported (powered off or disconnected). Power it on and retry.",
            ),
            false,
        );
    }
    if raw.contains("No route") || raw.contains("unreachable") {
        return (
            l("无法连接", "Cannot Connect"),
            l(
                "当前网络无法到达这台设备。请检查设备供电、Wi-Fi 和路由器连接。",
                "This device cannot be reached from the current network. Check its power, Wi-Fi, and router connection.",
            ),
            false,
        );
    }
    (
        l("无响应", "No Response"),
        l(
            "设备没有回应，可能已离线或 IP 地址改变。可以重试，或重新扫描局域网。",
            "The device did not respond. It may be offline or have a new IP address. Retry or scan the LAN again.",
        ),
        false,
    )
}
fn choice_title(choice: &mijialan_core::spec::Choice) -> String {
    choice.label(mijialan_core::localization::english()).into()
}
fn property_value(property: &Property, value: &Value) -> String {
    property
        .choices
        .iter()
        .find(|c| c.value == *value)
        .map(choice_title)
        .unwrap_or_else(|| property.display(value))
}
fn summary(engine: &Engine, state: &DeviceState) -> String {
    if !state.online {
        return issue(engine, state).0;
    }
    if power_value(state) == Some(false) {
        return l("已关闭", "Off");
    }
    let read = |name: &str| {
        state
            .spec
            .properties
            .iter()
            .find(|p| p.name == name)
            .and_then(|p| state.values.get(&p.key()).map(|v| (p, v)))
    };
    match state.spec.kind.as_str() {
        "light" => {
            if let Some((_, v)) = read("brightness") {
                return l(
                    &format!("亮度 {}%", number(v.as_f64().unwrap_or(0.))),
                    &format!("Brightness {}%", number(v.as_f64().unwrap_or(0.))),
                );
            }
        }
        "air-conditioner" => {
            let mode = read("mode")
                .map(|(p, v)| property_value(p, v))
                .unwrap_or(l("已开启", "On"));
            return read("target-temperature")
                .and_then(|(_, v)| v.as_f64())
                .map(|v| format!("{mode} {}°", number(v)))
                .unwrap_or(mode);
        }
        "fan" => {
            if let Some((_, v)) = read("speed-level").or_else(|| read("fan-level")) {
                return l(
                    &format!("风速 {} 级", number(v.as_f64().unwrap_or(0.))),
                    &format!("Fan speed {}", number(v.as_f64().unwrap_or(0.))),
                );
            }
        }
        _ => {}
    }
    if let Some((p, v)) = read("status") {
        return property_value(p, v);
    }
    if state.spec.is_passive_gateway() {
        return l("无局域网控制项", "No LAN Controls");
    }
    if state.spec.has_empty_capability_spec() {
        return l("无可控制项", "No Controls");
    }
    if state.spec.has_no_usable_capabilities() {
        return l("功能暂未适配", "Controls Not Adapted");
    }
    l("已开启", "On")
}

impl Dashboard {
    pub(super) fn compact_cleanup_edits(&mut self) {
        for key in self
            .compact
            .sending
            .iter()
            .chain(self.compact.pending.keys())
            .chain(self.compact.dragging.iter())
        {
            self.drafts.remove(key);
        }
    }
    fn compact_context_menu(
        &self,
        tile: Stateful<Div>,
        did: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let weak = cx.entity().downgrade();
        let engine = self.engine.clone();
        tile.context_menu(move |menu, _, _| {
            let state = engine.state(&did);
            let supported = state.as_ref().is_some_and(maps_to_home);
            let included = state.as_ref().is_some_and(|s| s.device.bridged);
            let target = weak.clone();
            let bridge_did = did.clone();
            let retry = weak.clone();
            let retry_did = did.clone();
            menu.item(
                PopupMenuItem::new(if !supported {
                    homekit_unavailable(state.as_ref())
                } else if included {
                    l("不放进「家庭」", "Remove from Home")
                } else {
                    l("放进「家庭」", "Show in Home")
                })
                .disabled(!supported)
                .on_click(move |_, _, cx| {
                    let _ = target.update(cx, |this, cx| {
                        this.compact_set_bridged(&bridge_did, !included, cx)
                    });
                }),
            )
            .item(
                PopupMenuItem::new(l("重新连接", "Reconnect")).on_click(move |_, _, cx| {
                    let _ = retry.update(cx, |this, cx| {
                        this.compact_retry(vec![retry_did.clone()], cx)
                    });
                }),
            )
        })
        .into_any_element()
    }
    fn compact_menu_button(
        &self,
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        p: Palette,
        _primary: bool,
    ) -> Button {
        Button::new(id.into())
            .label(title.into())
            .small()
            .h(px(20.))
            .rounded(px(4.))
            .text_size(px(11.))
            .bg(p.icon.opacity(0.7))
            .text_color(p.primary)
    }
    fn compact_home_management(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(cx);
        let info = self.bridge.info();
        let config = self.engine.store.config();
        let mut selected = 0;
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .px(px(16.))
            .pt(px(6.))
            .pb(px(16.))
            .child(
                section(l("家庭桥接", "Home Bridge"), p)
                    .child(group(p).child(self.compact_bridge_toggle(cx))),
            );
        if let Some(error) = &info.error {
            body = body.child(label(error.clone(), 12., rgb(0xff453a).into()));
        }
        if config.bridge_enabled && !info.running && info.error.is_some() {
            body = body.child(self.retry_bridge_button(cx));
        }
        let all_states = self.engine.states();
        let supported_count = all_states
            .iter()
            .filter(|s| !homekit_choices(Some(s), &config).is_empty())
            .count();
        let pending_specs = config.devices.iter().any(|d| {
            all_states
                .iter()
                .find(|s| s.device.did == d.did)
                .is_none_or(|s| !s.spec.is_loaded())
        });
        let skipped_bt = skipped_bluetooth_or_subdevice_count(&config);
        let pairing_state = HomeKitPairingSectionState::evaluate(
            config.bridge_enabled,
            info.running,
            info.paired,
            info.accessories,
            !config.devices.is_empty(),
            supported_count,
            pending_specs,
            !info.code.is_empty(),
        );
        let en = mijialan_core::localization::english();
        match pairing_state {
            HomeKitPairingSectionState::Hidden => {}
            HomeKitPairingSectionState::PairedEmpty => {
                body = body.child(
                    section(
                        l("家庭中未显示配件", "No Accessories Shown in Home"),
                        p,
                    )
                    .child(
                        group(p).child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(8.))
                                .p(px(14.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(self.compact_icon("info.circle", 14., p.primary))
                                        .child(
                                            label(
                                                l(
                                                    "桥接已完成配对，当前为 0 个配件",
                                                    "Bridge Paired · 0 Accessories",
                                                ),
                                                12.5,
                                                p.primary,
                                            )
                                            .font_weight(FontWeight::MEDIUM),
                                        ),
                                )
                                .child(
                                    label(
                                        l(
                                            "桥接已在 iPhone「家庭」中（可在「家庭设置 → 中枢与桥接」找到），因为目前没有暴露给「家庭」的设备，房间视图中不会显示配件。在下方开启或导入支持的设备后会自动出现。",
                                            "The bridge is already paired (find it under Home Settings → Home Hubs & Bridges), but nothing appears in Home rooms while 0 accessories are exposed. Enable or import supported devices below and they will appear automatically.",
                                        ),
                                        11.5,
                                        p.secondary,
                                    )
                                    .text_center(),
                                )
                                .when(skipped_bt > 0 && supported_count == 0, |d| {
                                    d.child(
                                        label(
                                            l(
                                                "未导入的蓝牙、蓝牙 Mesh 或网关子设备无法经由局域网或网关代理接入「家庭」。",
                                                "Skipped Bluetooth, Bluetooth Mesh, and gateway subdevices cannot be bridged over the LAN or proxied through a gateway.",
                                            ),
                                            10.5,
                                            p.secondary,
                                        )
                                        .text_center(),
                                    )
                                }),
                        ),
                    ),
                );
            }
            HomeKitPairingSectionState::UnpairedNoAccessories(reason) => {
                body = body.child(
                    section(l("添加到「家庭」", "Add to Home"), p).child(
                        group(p).child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(8.))
                                .p(px(14.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(self.compact_icon(
                                            "exclamationmark.circle",
                                            14.,
                                            rgb(0xff9f0a).into(),
                                        ))
                                        .child(
                                            label(
                                                l(
                                                    "暂时没有可加入「家庭」的设备",
                                                    "No Devices Available to Add to Home",
                                                ),
                                                12.5,
                                                rgb(0xff9f0a).into(),
                                            )
                                            .font_weight(FontWeight::MEDIUM),
                                        ),
                                )
                                .child(label(reason.hint(en), 11.5, p.secondary).text_center())
                                .when(
                                    reason == EmptyPairingReason::NoSupportedDevices
                                        && skipped_bt > 0,
                                    |d| {
                                        d.child(
                                            label(
                                                l(
                                                    "蓝牙、蓝牙 Mesh 和网关子设备不支持局域网直连，也无法通过网关代理接入「家庭」。",
                                                    "Bluetooth, Bluetooth Mesh, and gateway subdevices do not support direct LAN control and cannot be proxied through a gateway.",
                                                ),
                                                10.5,
                                                p.secondary,
                                            )
                                            .text_center(),
                                        )
                                    },
                                ),
                        ),
                    ),
                );
            }
            HomeKitPairingSectionState::Pairing => {
                body = body.child(
                    section(l("添加到「家庭」", "Add to Home"), p).child(
                        group(p).child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(10.))
                                .p(px(14.))
                                .when_some(self.assets.qr(&info.uri, 0), |d, path| {
                                    d.child(
                                        div()
                                            .size(px(144.))
                                            .p(px(6.))
                                            .rounded(px(8.))
                                            .bg(rgb(0xffffff))
                                            .child(
                                                svg()
                                                    .path(path)
                                                    .size_full()
                                                    .text_color(rgb(0x000000)),
                                            ),
                                    )
                                })
                                .child(
                                    label(info.code, 20., p.primary)
                                        .font_family("Menlo")
                                        .font_weight(FontWeight::SEMIBOLD),
                                )
                                .child(
                                    label(
                                        l(
                                            "打开 iPhone「家庭」App，点 + → 添加配件，扫描二维码。",
                                            "Open Home on your iPhone, tap + → Add Accessory, then scan this code.",
                                        ),
                                        12.,
                                        p.secondary,
                                    )
                                    .text_center(),
                                )
                                .child(
                                    label(
                                        l(
                                            "提示「未认证配件」时，选择「仍然添加」。",
                                            "If an uncertified accessory warning appears, choose Add Anyway.",
                                        ),
                                        11.,
                                        p.secondary,
                                    )
                                    .text_center(),
                                )
                                .child(self.refresh_pairing_button(cx)),
                        ),
                    ),
                );
            }
        }
        if pairing_state.shows_pairing_diagnostics(self.bridge.setup_attempt().is_some()) {
            body = body.child(self.pairing_diagnostics_button(cx));
        }
        let mut devices = group(p);
        for (index, device) in config.devices.iter().enumerate() {
            if index > 0 {
                devices = devices.child(divider(p).mx(px(12.)));
            }
            let did = device.did.clone();
            let state = self.engine.state(&did);
            let choices = homekit_choices(state.as_ref(), &config);
            let supported = !choices.is_empty();
            let shown = choices.iter().filter(|(_, selected)| *selected).count();
            let included = device.bridged && shown > 0;
            selected += usize::from(included);
            let key = format!("home:{did}");
            let expanded = self.session.borrow().home_expanded.contains(&key);
            let detail = if supported {
                let count = homekit_count(if included { shown } else { 0 }, choices.len());
                if device.room.is_empty() {
                    count
                } else {
                    format!("{} · {count}", device.room)
                }
            } else {
                homekit_unavailable(state.as_ref())
            };
            let summary = div()
                .id(SharedString::from(key.clone()))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.))
                .when_some(state.as_ref(), |d, state| {
                    d.child(self.compact_icon(symbol(state), 21., p.secondary))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(label(device_name(device), 13., p.primary).truncate())
                        .child(label(detail, 11., p.secondary)),
                )
                .when(supported, |row| {
                    row.cursor_pointer()
                        .child(self.compact_icon(
                            if expanded {
                                "chevron.down"
                            } else {
                                "chevron.right"
                            },
                            10.,
                            p.tertiary,
                        ))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.toggle_home_expansion(&key, cx)),
                        )
                });
            let device_id = did.clone();
            let enabled = supported && self.busy == 0;
            devices = devices.child(
                div()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(12.))
                            .py(px(10.))
                            .child(summary)
                            .child(
                                self.compact_toggle(
                                    SharedString::from(format!("bridge-device:{did}")),
                                    included,
                                    enabled,
                                    false,
                                    p,
                                )
                                .when(enabled, |toggle| {
                                    toggle.on_click(cx.listener(move |this, _, _, cx| {
                                        this.compact_set_bridged(&device_id, !included, cx)
                                    }))
                                }),
                            ),
                    )
                    .when(expanded && supported, |row| {
                        row.child(self.compact_home_services(
                            &did,
                            &device.model,
                            choices,
                            included,
                            p,
                            cx,
                        ))
                    }),
            );
        }
        body=body.child(section(l(&format!("在「家庭」中显示 · {selected} 台"),&format!("Shown in Home · {selected}")),p)
            .child(if config.devices.is_empty(){
                label(l("请先返回设置导入米家设备。","Return to Settings to import your Mijia devices first."),12.,p.secondary)
            }else{devices}))
            .child(label(l("关闭已加入的设备，会同时移除它在「家庭」中的房间、场景和自动化。已原生接入 HomeKit 的设备可关闭，避免重复。",
                "Turning off an included device also removes its room, scenes, and automations from Home. Turn off devices already connected through native HomeKit to avoid duplicates."),11.,p.secondary))
            .child(label(t("关闭控件会将它从「家庭」的场景和自动化中移除。全部关闭会隐藏设备。"),11.,p.secondary))
            .child(section(l("连接说明","Connection Details"),p).child(label(l("这台电脑和 iPhone 需要连接同一局域网。离家控制和自动化需要家居中枢（HomePod 或 Apple TV）。",
                "This computer and your iPhone must be on the same local network. Remote access and automations require a home hub (HomePod or Apple TV)."),11.,p.secondary)));
        if info.paired {
            body = body.child(divider(p)).child(
                div()
                    .id("reset-pairing")
                    .cursor_pointer()
                    .child(label(
                        l("重置 HomeKit 配对…", "Reset HomeKit Pairing…"),
                        12.,
                        rgb(0xff453a).into(),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.compact.reset_confirmation = true;
                        cx.notify();
                    })),
            );
        }
        if self.compact.reset_confirmation {
            body=body.child(group(p).p(px(12.)).gap(px(10.))
                .child(label(l("重置 HomeKit 配对？「家庭」会把桥当成新配件，房间、场景和自动化需要重新设置。",
                    "Reset HomeKit Pairing? Home will treat this bridge as a new accessory. Rooms, scenes, and automations will need to be set up again."),12.,p.primary))
                .child(div().flex().justify_end().gap(px(8.))
                    .child(self.compact_button("cancel-reset",l("取消","Cancel"),p,false).on_click(cx.listener(|this,_,_,cx|{this.compact.reset_confirmation=false;cx.notify();})))
                    .child(self.compact_button("confirm-reset",l("重置","Reset"),p,false).text_color(rgb(0xff453a)).on_click(cx.listener(|this,_,_,cx|{
                        this.compact.reset_confirmation=false;let bridge=this.bridge.clone();
                        this.run(cx,move|_|{bridge.reset_pairing().map_err(|e|mijialan_core::Error::Validation(e.to_string()))?;Ok(l("配对已重置","Pairing reset"))});
                    })))));
        }
        body.into_any_element()
    }
    fn compact_device_management(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(cx);
        let config = self.engine.store.config();
        let mut rows = group(p);
        for (index, device) in config.devices.iter().enumerate() {
            if index > 0 {
                rows = rows.child(divider(p).mx(px(12.)));
            }
            let did = device.did.clone();
            let state = self.engine.state(&did);
            rows = rows.child(
                navigation_row(SharedString::from(format!("managed:{did}")), p)
                    .when_some(state.as_ref(), |d, state| {
                        d.child(self.compact_icon(symbol(state), 23., p.secondary))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(label(device_name(device), 13., p.primary).truncate())
                            .child(
                                label(
                                    format!(
                                        "{} · {}",
                                        device.room,
                                        state
                                            .as_ref()
                                            .map(|state| summary(&self.engine, state))
                                            .unwrap_or(l("检测中", "Checking"))
                                    ),
                                    11.,
                                    p.secondary,
                                )
                                .truncate(),
                            ),
                    )
                    .child(self.compact_icon("chevron.right", 10., p.tertiary))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.go(Page::Detail(did.clone()), cx)),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .px(px(16.))
            .pt(px(6.))
            .pb(px(16.))
            .child(label(
                l(
                    &format!("已导入 {} 台设备", config.devices.len()),
                    &format!("{} devices imported", config.devices.len()),
                ),
                12.,
                p.secondary,
            ))
            .child(rows)
            .child(self.compact_nav_row(
                "discover-devices",
                l("重新扫描局域网", "Scan the LAN Again"),
                "arrow.clockwise",
                None,
                Page::Discover,
                cx,
            ))
            .child(label(
                l(
                    "设备凭据只保存在本机。日常控制通过局域网完成。",
                    "Device credentials stay on this computer. Everyday control stays on the LAN.",
                ),
                11.,
                p.secondary,
            ))
            .into_any_element()
    }
    fn compact_import(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(cx);
        let job = self.session.borrow().login.clone();
        if job.can_remember() {
            return self.import_complete(cx).px_4().pb_4().into_any_element();
        }
        let progress = job.snapshot();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .px(px(16.))
            .pt(px(6.))
            .pb(px(16.))
            .child(label(
                l(
                    "使用米家 App 扫码，确认后自动导入设备。",
                    "Scan with the Mi Home app and confirm to import your devices.",
                ),
                12.,
                p.secondary,
            ))
            .child(self.compact_region_picker(cx));
        if let mijialan_core::import_job::Progress::ChooseHome {
            homes,
            total_devices,
        } = progress
        {
            body = body.child(label(
                l(
                    "检测到多个米家家庭，请选择当前局域网所在的家庭。",
                    "Multiple Xiaomi Home households found. Choose the one on this LAN.",
                ),
                12.,
                p.primary,
            ));
            let mut list = div().flex().flex_col().gap(px(8.));
            for (idx, home) in homes.into_iter().enumerate() {
                let home_id = home.id.clone();
                let title = if mijialan_core::localization::english() {
                    format!("{} ({} devices)", home.name, home.device_count)
                } else {
                    format!("{}（{} 台）", home.name, home.device_count)
                };
                list = list.child(
                    self.compact_button(
                        SharedString::from(format!("compact-choose-home:{idx}")),
                        title,
                        p,
                        true,
                    )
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
            body = body
                .child(list)
                .child(
                    self.compact_button("compact-choose-home-all", all_label, p, false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.borrow().login.select_home(&this.engine, None);
                            cx.notify();
                        })),
                )
                .child(
                    self.compact_button("cancel-import-home", l("取消", "Cancel"), p, false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.borrow().login.cancel();
                            this.qr = None;
                            this.go(this.guide_back(Page::Settings), cx);
                        })),
                );
            return body.into_any_element();
        }
        if let Some(path) = self.qr.clone() {
            body = body.child(
                div().flex().justify_center().py(px(8.)).child(
                    div()
                        .size(px(192.))
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(rgb(0xffffff))
                        .child(svg().path(path).size_full().text_color(rgb(0x000000))),
                ),
            );
        }
        let text = match progress {
            mijialan_core::import_job::Progress::Waiting(ticket) if ticket.renewing_login => l(
                "米家登录已过期，用米家 App 扫码后继续导入",
                "Your sign-in expired. Scan with Xiaomi Home to continue importing.",
            ),
            mijialan_core::import_job::Progress::Waiting(_) => {
                l("等待手机确认…", "Waiting for phone confirmation…")
            }
            mijialan_core::import_job::Progress::Fetching => {
                l("正在获取二维码…", "Requesting QR code…")
            }
            mijialan_core::import_job::Progress::Importing => {
                l("正在导入设备…", "Importing devices…")
            }
            _ => l("点击下方按钮获取登录二维码", "Get a login QR code below"),
        };
        body = body.child(label(text, 12., p.secondary).text_center());
        if !job.busy() {
            body = body.child(
                self.compact_button(
                    "start-import",
                    l("获取登录二维码", "Get login QR code"),
                    p,
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| this.login(cx))),
            );
        } else {
            body = body.child(
                self.compact_button("cancel-import", l("取消", "Cancel"), p, false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session.borrow().login.cancel();
                        this.qr = None;
                        this.go(this.guide_back(Page::Settings), cx);
                    })),
            );
        }
        body.child(self.saved_login_controls(cx))
            .child(label(
                l(
                    "扫码读取设备信息，后续控制只走局域网。",
                    "Scan to import. All later control stays on the LAN.",
                ),
                11.,
                p.secondary,
            ))
            .into_any_element()
    }
    fn compact_manual(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(cx);
        let can_add = self.busy == 0
            && !self.host.read(cx).value().is_empty()
            && !self.token.read(cx).value().is_empty();
        let field = |title: String, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(label(title, 12., p.primary).font_weight(FontWeight::MEDIUM))
                .child(Input::new(input).small())
        };
        div().flex().flex_col().gap(px(14.)).px(px(16.)).pt(px(6.)).pb(px(16.))
            .child(label(l("已有设备 IP 和 token 时，可以手动添加。","Add a device using its IP address and token."),12.,p.secondary))
            .child(group(p).p(px(14.)).gap(px(12.))
                .child(field(l("名称（可选）","Name (Optional)"),&self.name))
                .child(field(l("IP 地址","IP Address"),&self.host))
                .child(field(l("设备 Token","Device Token"),&self.token))
                .child(self.compact_button("manual-add",if self.busy>0{l("正在添加…","Adding…")}else{l("添加设备","Add Device")},p,true)
                    .opacity(if can_add{1.}else{0.45})
                    .on_click(cx.listener(move|this,_,window,cx|if can_add{this.add(window,cx);}))))
            .child(label(l("设备和这台电脑 需要在同一局域网。重新配网可能使旧 token 失效，可重新扫码导入。",
                "The device and this computer must be on the same LAN. Setting up the device again may invalidate its token; re-import it if needed."),11.,p.secondary))
            .when(!self.error&&self.status.starts_with("已添加"),|d|d.child(label(t(&self.status),12.,rgb(0x30d158).into())))
            .into_any_element()
    }
    fn compact_discovery(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(cx);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(16.))
            .pt(px(6.))
            .pb(px(16.))
            .child(label(
                l(
                    "广播查找 miIO 设备，并按设备 ID 更新已知 IP。",
                    "Find miIO devices and update known IP addresses by device ID.",
                ),
                12.,
                p.secondary,
            ))
            .child(
                self.compact_button(
                    "search-lan",
                    if self.busy > 0 {
                        l("正在扫描…", "Scanning…")
                    } else {
                        l("搜索局域网", "Search local network")
                    },
                    p,
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.busy == 0 {
                        this.discover(cx);
                    }
                })),
            );
        for device in &self.found {
            body = body.child(group(p).p(px(12.)).child(self.compact_info_row(
                "IP".into(),
                device.host.to_string(),
                p,
            )));
        }
        body.into_any_element()
    }
    pub(super) fn compact_render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(cx);
        let has_devices = !self.engine.store.config().devices.is_empty();
        if self.compact.status_has_devices != Some(has_devices) {
            self.compact.status_has_devices = Some(has_devices);
            if cx.has_global::<crate::TrayState>() {
                #[cfg(target_os = "macos")]
                crate::macos::status_symbol(
                    &cx.global::<crate::TrayState>().0,
                    has_devices,
                    cx.global::<crate::updater::Updater>().available().is_some(),
                );
            }
        }

        if self.busy == 0 {
            self.compact.scanning = false;
        }
        let home = self.page == Page::Devices;
        let header = self.compact_header(cx);
        let body = match self.page.clone() {
            Page::Devices => self.compact_home(cx),
            Page::Detail(did) => self.compact_detail(&did, window, cx),
            Page::Settings => self.compact_settings(cx),
            Page::Feedback => self.compact_feedback(cx),
            Page::Guide => self.setup_guide(true, cx),
            Page::Bridge => self.compact_home_management(cx),
            Page::PairingDiagnostics => self.pairing_diagnostics(true, cx),
            Page::DevicesManagement => self.compact_device_management(cx),
            Page::Login => self.compact_import(cx),
            Page::Add => self.compact_manual(cx),
            Page::Discover => self.compact_discovery(cx),
        };
        let scroll = self
            .session
            .borrow_mut()
            .scrolls
            .entry(format!("{:?}", self.page))
            .or_default()
            .clone();
        let measured = self.compact.measured_height.clone();
        let session = self.session.clone();
        let page_key = format!("{:?}", self.page);
        let header_height = if home { 64. } else { 48. };
        let footer_height = if home { 31. } else { 0. };
        let mut contents = div()
            .relative()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .when(self.error, |d| {
                d.child(
                    label(t(&self.status), 11., rgb(0xff9f0a).into())
                        .px(px(16.))
                        .py(px(8.)),
                )
            })
            .child(body);
        contents = contents.child(
            canvas(
                move |bounds, window, cx| {
                    let content_height = f32::from(bounds.size.height);
                    let target =
                        (content_height.max(90.) + header_height + footer_height).min(660.);
                    if (measured.get() - target).abs() > 0.5 {
                        measured.set(target);
                        session
                            .borrow_mut()
                            .compact
                            .heights
                            .insert(page_key.clone(), target);
                        let handle = window.window_handle();
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, window, cx| {
                                native_panel::resize_panel(window, target, cx)
                            });
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        let mut panel = div()
            .id("compact-control-center")
            .relative()
            .key_context("MijiaLAN")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.compact_scan(cx)))
            .on_action(cx.listener(|this, _: &AddDevice, _, cx| this.go(Page::Add, cx)))
            .on_action(cx.listener(|this, _: &Settings, _, cx| this.go(Page::Settings, cx)))
            .on_action(cx.listener(|_, _: &Dismiss, window, _| window.remove_window()))
            .on_action(cx.listener(|this, _: &crate::Back, _, cx| {
                let route = match this.page {
                    Page::Detail(_) | Page::Settings | Page::Feedback => Page::Devices,
                    Page::PairingDiagnostics => Page::Bridge,
                    _ => this.guide_back(Page::Settings),
                };
                this.go(route, cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(18.))
            .bg(p.panel)
            .text_color(p.primary)
            .font_family(if cfg!(target_os = "windows") {
                "Segoe UI"
            } else {
                ".AppleSystemUIFont"
            })
            .text_size(px(13.))
            .line_height(px(16.))
            .child(header)
            .child(
                div()
                    .id("compact-page-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(contents),
            );
        if home {
            let notice = cx.global::<crate::updater::Updater>().available();
            let footer_action = if let Some(notice) = notice {
                self.compact_button("footer-view-update", notice.label(), p, false)
                    .text_size(px(11.))
                    .on_click(|_, _, cx| crate::updater::check(cx))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(self.compact_icon("lock", 10., p.secondary))
                    .child(label(
                        if self.engine.is_demo() {
                            l("演示设备 · 不控制真实设备", "Demo · No real device control")
                        } else {
                            l("控制只走局域网", "LAN Control Only")
                        },
                        11.,
                        p.secondary,
                    ))
                    .into_any_element()
            };
            let scan = self
                .session
                .borrow()
                .compact
                .last_scan
                .map(|at| {
                    if at.elapsed().as_secs() < 60 {
                        l("上次扫描 刚刚", "Scanned just now")
                    } else {
                        l(
                            &format!("扫描 {} 分钟前", at.elapsed().as_secs() / 60),
                            &format!("Scanned {} minutes ago", at.elapsed().as_secs() / 60),
                        )
                    }
                })
                .unwrap_or(l("尚未扫描", "Not Scanned Yet"));
            panel = panel.child(
                div()
                    .h(px(31.))
                    .flex_shrink_0()
                    .px(px(16.))
                    .py(px(9.))
                    .border_t(px(0.5))
                    .border_color(p.line)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(footer_action)
                    .child(label(scan, 11., p.secondary)),
            );
        }
        panel.into_any_element()
    }
    pub(super) fn compact_restore_manual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.region = self
            .session
            .borrow()
            .compact
            .region
            .clone()
            .unwrap_or_else(|| "cn".into());
        let saved = self.session.borrow().compact.manual.clone();
        for (index, input) in [self.name.clone(), self.host.clone(), self.token.clone()]
            .into_iter()
            .enumerate()
        {
            input.update(cx, |state, cx| {
                state.set_value(saved[index].clone(), window, cx)
            });
            self.subscriptions.push(cx.subscribe(
                &input,
                move |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.session.borrow_mut().compact.manual[index] =
                            input.read(cx).value().to_string();
                    }
                },
            ));
        }
    }
    fn compact_numeric_input(
        &mut self,
        state: &DeviceState,
        property: &Property,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let full = format!("{}:{}", state.device.did, property.key());
        let actual = self
            .drafts
            .get(&full)
            .or_else(|| state.values.get(&property.key()))
            .and_then(Value::as_f64);
        if let Some(input) = self.compact.inputs.get(&full).cloned() {
            let focused = input.read(cx).focus_handle(cx).is_focused(window);
            let text = actual.map(number).unwrap_or_default();
            if !focused
                && !self.compact.edited.contains(&full)
                && input.read(cx).value().as_ref() != text
            {
                input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
            return input;
        }
        let persisted = self
            .session
            .borrow()
            .compact
            .numeric_drafts
            .get(&full)
            .cloned();
        if persisted.is_some() {
            self.compact.edited.insert(full.clone());
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(persisted.unwrap_or_else(|| actual.map(number).unwrap_or_default()))
                .placeholder("—")
        });
        let key = full.clone();
        let read_did = state.device.did.clone();
        let read_key = property.key();
        self.subscriptions.push(cx.subscribe(
            &input,
            move |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value().to_string();
                    let actual = this
                        .engine
                        .state(&read_did)
                        .and_then(|s| s.values.get(&read_key).and_then(Value::as_f64));
                    if text.trim().parse::<f64>().ok() == actual {
                        this.compact.edited.remove(&key);
                        this.session
                            .borrow_mut()
                            .compact
                            .numeric_drafts
                            .remove(&key);
                    } else {
                        this.compact.edited.insert(key.clone());
                        this.session
                            .borrow_mut()
                            .compact
                            .numeric_drafts
                            .insert(key.clone(), text);
                    }
                    cx.notify();
                }
            },
        ));
        let did = state.device.did.clone();
        let property = property.clone();
        self.subscriptions.push(cx.subscribe(
            &input,
            move |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let text = input.read(cx).value().to_string();
                    this.compact_apply_number(&did, &property, &text, cx);
                }
            },
        ));
        self.compact.inputs.insert(full, input.clone());
        input
    }
    fn compact_apply_number(
        &mut self,
        did: &str,
        property: &Property,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        match text.trim().parse::<f64>() {
            Ok(value) if value.is_finite() => {
                let value = numeric(value, &property.format);
                if let Err(error) = property.validate(&value) {
                    self.error = true;
                    self.status = error.to_string();
                    cx.notify();
                    return;
                }
                self.compact
                    .edited
                    .remove(&format!("{did}:{}", property.key()));
                self.compact_submit(did.into(), property.key(), value, cx);
            }
            _ => {
                self.error = true;
                self.status = l("请输入有效数字", "Enter a valid number.");
                cx.notify();
            }
        }
    }
    /// One in-flight write per control, retaining only the latest drag value.
    /// Tasks keep a weak view; hiding the panel discards unsent edits.
    fn compact_submit(&mut self, did: String, key: String, value: Value, cx: &mut Context<Self>) {
        let full = format!("{did}:{key}");
        if !self.compact.sending.contains(&full)
            && self
                .engine
                .state(&did)
                .and_then(|s| s.values.get(&key).and_then(Value::as_f64))
                .zip(value.as_f64())
                .is_some_and(|(actual, requested)| actual == requested)
        {
            self.drafts.remove(&full);
            cx.notify();
            return;
        }
        self.compact.edited.remove(&full);
        self.session
            .borrow_mut()
            .compact
            .numeric_drafts
            .remove(&full);
        self.drafts.insert(full.clone(), value.clone());
        self.compact.pending.insert(full.clone(), (did, key, value));
        if !self.compact.sending.insert(full.clone()) {
            cx.notify();
            return;
        }
        self.error = false;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let next = this.update(cx, |this, _| this.compact.pending.remove(&full));
                let Ok(Some((did, key, value))) = next else {
                    break;
                };
                let engine = match this.read_with(cx, |this, _| this.engine.clone()) {
                    Ok(engine) => engine,
                    Err(_) => break,
                };
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        if let Some(state) = engine.state(&did)
                            && state.spec.kind == "light"
                            && state
                                .spec
                                .properties
                                .iter()
                                .any(|p| p.key() == key && p.name == "brightness")
                            && power_value(&state) == Some(false)
                            && let Some(power) = primary_power(&state)
                        {
                            engine.write(&did, &power.key(), json!(true))?;
                        }
                        engine.write(&did, &key, value)?;
                        let _ = engine.refresh(&did);
                        Ok::<_, mijialan_core::Error>(())
                    })
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if let Err(error) = result {
                            this.error = true;
                            this.status = error.to_string();
                        }
                        let more = this.compact.pending.contains_key(&full);
                        if !more {
                            this.compact.sending.remove(&full);
                            if this.compact.dragging.as_ref() != Some(&full) {
                                this.drafts.remove(&full);
                            }
                        }
                        cx.notify();
                        more
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }
    fn compact_slider(
        &mut self,
        state: &DeviceState,
        property: &Property,
        filled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(cx);
        let full = format!("{}:{}", state.device.did, property.key());
        let Some([min, max, step]) = property.range.filter(|r| {
            r.iter().all(|v| v.is_finite()) && r[0] < r[1] && (r[1] - r[0]).is_finite() && r[2] > 0.
        }) else {
            return div().into_any_element();
        };
        let current = self
            .drafts
            .get(&full)
            .or_else(|| state.values.get(&property.key()))
            .and_then(Value::as_f64);
        let fraction = ((current.unwrap_or(min) - min) / (max - min)).clamp(0., 1.) as f32;
        let enabled = state.online && property.writable;
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let measure = bounds.clone();
        let did = state.device.did.clone();
        let key = property.key();
        let format = property.format.clone();
        let move_bounds = bounds.clone();
        let move_full = full.clone();
        let move_did = did.clone();
        let move_key = key.clone();
        let move_format = format.clone();
        let up_full = full.clone();
        let up_did = did.clone();
        let up_key = key.clone();
        let out_full = full.clone();
        let focus = self
            .compact
            .focuses
            .entry(full.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let key_focus = focus.clone();
        let keyboard_did = did.clone();
        let keyboard_key = key.clone();
        let keyboard_format = format.clone();
        let mut bar = div()
            .id(SharedString::from(format!("compact-slider:{full}")))
            .relative()
            .w_full()
            .h(px(if filled { 48. } else { 20. }))
            .flex_shrink_0()
            .when(enabled, |d| d.cursor_pointer())
            .opacity(if enabled { 1. } else { 0.5 });
        if filled {
            bar = bar
                .rounded(px(12.))
                .overflow_hidden()
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(if p.dark { rgb(0xeeeeef) } else { rgb(0x373739) }, fraction),
                    linear_color_stop(p.tile, (fraction + 0.00001).min(1.)),
                ))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .px(px(14.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(self.compact_icon(
                            "sun.max",
                            18.,
                            if fraction > 0.14 {
                                if p.dark {
                                    rgb(0x18181a).into()
                                } else {
                                    rgb(0xffffff).into()
                                }
                            } else {
                                p.primary
                            },
                        ))
                        .child(
                            label(
                                current
                                    .map(|v| format!("{}%", number(v)))
                                    .unwrap_or(l("尚无读数", "No Reading")),
                                13.,
                                if fraction > 0.91 {
                                    if p.dark {
                                        rgb(0x18181a).into()
                                    } else {
                                        rgb(0xffffff).into()
                                    }
                                } else {
                                    p.primary
                                },
                            )
                            .font_weight(FontWeight::SEMIBOLD),
                        ),
                );
        } else {
            bar = bar
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(8.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(p.icon),
                )
                .child(
                    div()
                        .absolute()
                        .left(relative(fraction))
                        .ml(px(-9.))
                        .top(px(1.))
                        .size(px(18.))
                        .rounded_full()
                        .bg(rgb(0xffffff))
                        .shadow_sm(),
                );
        }
        bar.track_focus(&key_focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if !enabled {
                    return;
                }
                let delta = match event.keystroke.key.as_str() {
                    "left" => -step,
                    "right" => step,
                    _ => return,
                };
                let next = numeric(
                    (current.unwrap_or(min) + delta).clamp(min, max),
                    &keyboard_format,
                );
                this.compact_submit(keyboard_did.clone(), keyboard_key.clone(), next, cx);
                cx.stop_propagation();
            }))
            .child(
                canvas(
                    move |b, _, _| {
                        measure.set(b);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if !enabled {
                        return;
                    }
                    focus.focus(window);
                    this.compact.dragging = Some(full.clone());
                    let b = bounds.get();
                    let fraction =
                        ((event.position.x - b.left()) / b.size.width).clamp(0., 1.) as f64;
                    let value =
                        (min + ((fraction * (max - min)) / step).round() * step).clamp(min, max);
                    this.compact_submit(did.clone(), key.clone(), numeric(value, &format), cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if !enabled
                    || this.compact.dragging.as_ref() != Some(&move_full)
                    || event.pressed_button != Some(MouseButton::Left)
                {
                    return;
                }
                let b = move_bounds.get();
                let fraction = ((event.position.x - b.left()) / b.size.width).clamp(0., 1.) as f64;
                let value = numeric(
                    (min + ((fraction * (max - min)) / step).round() * step).clamp(min, max),
                    &move_format,
                );
                if this.drafts.get(&move_full) != Some(&value) {
                    this.compact_submit(move_did.clone(), move_key.clone(), value, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if this.compact.dragging.as_ref() != Some(&up_full) {
                        return;
                    }
                    this.compact.dragging = None;
                    if let Some(value) = this.drafts.get(&up_full).cloned() {
                        this.compact_submit(up_did.clone(), up_key.clone(), value, cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if this.compact.dragging.as_ref() == Some(&out_full) {
                        this.compact.dragging = None;
                        cx.notify();
                    }
                }),
            )
            .into_any_element()
    }
    fn compact_property(
        &mut self,
        state: &DeviceState,
        property: &Property,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(cx);
        let full = format!("{}:{}", state.device.did, property.key());
        let value = self
            .drafts
            .get(&full)
            .or_else(|| state.values.get(&property.key()))
            .cloned();
        let compact = state.spec.kind == "light" && property.name == "color-temperature";
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .py(px(if compact { 0. } else { 4. }));
        let mut top = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                label(property.label().to_owned(), 12., p.primary)
                    .font_weight(FontWeight::MEDIUM)
                    .flex_1(),
            );
        if !property.writable {
            top = top.child(label(
                value
                    .as_ref()
                    .map(|v| property_value(property, v))
                    .unwrap_or(l("尚无读数", "No Reading")),
                12.,
                p.secondary,
            ));
        } else if property.format == "bool" {
            let on = value.as_ref().and_then(Value::as_bool);
            let did = state.device.did.clone();
            let key = property.key();
            let enabled = state.online && self.busy == 0 && on.is_some();
            top = top.child(
                self.compact_toggle(
                    SharedString::from(format!("property:{full}")),
                    on.unwrap_or(false),
                    enabled,
                    true,
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if enabled {
                        this.write(did.clone(), key.clone(), json!(!on.unwrap()), cx);
                    }
                })),
            );
        } else if !property.choices.is_empty() {
            let title = value
                .as_ref()
                .map(|v| property_value(property, v))
                .unwrap_or(l("请选择", "Select…"));
            let weak = cx.entity().downgrade();
            let did = state.device.did.clone();
            let property = property.clone();
            let cooking = ["cooker", "health-pot", "juicer", "air-fryer"]
                .contains(&property.service.as_str());
            let enabled = (state.online && self.busy == 0) || cooking;
            top = top.child(
                self.compact_menu_button(
                    SharedString::from(format!("choice:{full}")),
                    title,
                    p,
                    false,
                )
                .max_w(px(180.))
                .disabled(!enabled)
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    for choice in &property.choices {
                        let target = weak.clone();
                        let did = did.clone();
                        let key = property.key();
                        let value = choice.value.clone();
                        let is_cooking = ["cooker", "health-pot", "juicer", "air-fryer"]
                            .contains(&property.service.as_str());
                        menu = menu.item(PopupMenuItem::new(choice_title(choice)).on_click(
                            move |_, _, cx| {
                                let _ = target.update(cx, |this, cx| {
                                    if !enabled {
                                        return;
                                    }
                                    if is_cooking {
                                        this.drafts.insert(format!("{did}:{key}"), value.clone());
                                        cx.notify();
                                    } else {
                                        this.write(did.clone(), key.clone(), value.clone(), cx);
                                    }
                                });
                            },
                        ));
                    }
                    menu
                }),
            );
        } else if property.range.is_some() {
            let input = self.compact_numeric_input(state, property, window, cx);
            let text = input.read(cx).value().to_string();
            let dirty = state.online
                && text.trim().parse::<f64>().ok() != value.as_ref().and_then(Value::as_f64);
            let did = state.device.did.clone();
            let prop = property.clone();
            let apply = input.clone();
            top = top.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        Input::new(&input)
                            .small()
                            .appearance(false)
                            .h(px(16.))
                            .min_h(px(16.))
                            .max_h(px(16.))
                            .text_right()
                            .text_size(px(11.))
                            .px(px(5.))
                            .py_0()
                            .w(px(66.))
                            .rounded(px(4.))
                            .bg(p.icon.opacity(0.45))
                            .border(px(0.5))
                            .border_color(p.line)
                            .disabled(!state.online),
                    )
                    .when(!property.unit.is_empty(), |d| {
                        d.child(label(
                            if property.unit == "kelvin" {
                                "K".into()
                            } else {
                                property.unit.clone()
                            },
                            11.,
                            p.secondary,
                        ))
                    })
                    .child(
                        self.compact_button(
                            SharedString::from(format!("apply:{full}")),
                            l("应用", "Apply"),
                            p,
                            false,
                        )
                        .h(px(16.))
                        .text_size(px(11.))
                        .px(px(5.))
                        .opacity(if dirty && state.online { 1. } else { 0.4 })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if dirty {
                                let text = apply.read(cx).value().to_string();
                                this.compact_apply_number(&did, &prop, &text, cx);
                            }
                        })),
                    ),
            );
        }
        row = row.child(top);
        row.into_any_element()
    }
    fn compact_detail(
        &mut self,
        did: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(state) = self.engine.state(did) else {
            return div()
                .child(l("设备已移除", "Device removed"))
                .into_any_element();
        };
        let p = Palette::new(cx);
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .px(px(16.))
            .pt(px(8.))
            .pb(px(16.));
        if !state.online {
            content = content.child(self.compact_offline_card(&state, false, cx));
        }
        if let Some(readings) = mijialan_core::PurifierReadings::from_state(&state) {
            content = content.child(self.compact_purifier_readings(&readings, p));
        }
        let mut excluded = BTreeSet::new();
        if let Some(power) = primary_power(&state) {
            excluded.insert(power.key());
        }
        if state.spec.kind == "light" {
            if let Some(brightness) = state
                .spec
                .properties
                .iter()
                .find(|p| p.name == "brightness" && p.writable)
            {
                excluded.insert(brightness.key());
                content = content.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(self.compact_slider(&state, brightness, true, cx))
                        .child(
                            label(
                                if power_value(&state) == Some(false) {
                                    l(
                                        "已关闭 · 拖动滑块即可开灯",
                                        "Off · Drag the slider to turn on",
                                    )
                                } else {
                                    l("拖动调节亮度", "Drag to adjust brightness")
                                },
                                12.,
                                p.secondary,
                            )
                            .text_center()
                            .h(px(16.)),
                        ),
                );
            }
            if let Some(temperature) = state
                .spec
                .properties
                .iter()
                .find(|p| p.name == "color-temperature" && p.writable)
            {
                excluded.insert(temperature.key());
                content = content.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(self.compact_property(&state, temperature, window, cx))
                        .child(self.compact_slider(&state, temperature, false, cx))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(label(l("暖光", "Warm"), 11., p.secondary))
                                .child(label(l("冷光", "Cool"), 11., p.secondary)),
                        ),
                );
            }
        } else if state.spec.kind == "air-conditioner" {
            if let Some(target) = state
                .spec
                .properties
                .iter()
                .find(|p| p.name == "target-temperature")
            {
                excluded.insert(target.key());
                let value = state.values.get(&target.key()).and_then(Value::as_f64);
                let mut thermostat = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.))
                    .pt(px(6.));
                let did = state.device.did.clone();
                let key = target.key();
                let prop = target.clone();
                for (index, delta) in [-1., 1.].into_iter().enumerate() {
                    if index == 1 {
                        thermostat = thermostat.child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex()
                                        .items_start()
                                        .child(
                                            label(
                                                value.map(number).unwrap_or("—".into()),
                                                52.,
                                                p.primary,
                                            )
                                            .font_weight(FontWeight::EXTRA_LIGHT),
                                        )
                                        .child(label("°C", 20., p.secondary).pt(px(7.))),
                                )
                                .child(label(summary(&self.engine, &state), 12., p.secondary)),
                        );
                    }
                    let did = did.clone();
                    let key = key.clone();
                    let prop = prop.clone();
                    let enabled = state.online && value.is_some();
                    thermostat = thermostat.child(
                        div()
                            .id(("temperature-step", index))
                            .size(px(38.))
                            .rounded_full()
                            .bg(p.tile)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(self.compact_icon(
                                if delta < 0. { "minus" } else { "plus" },
                                16.,
                                p.primary,
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if enabled {
                                    let next = numeric(value.unwrap() + delta, &prop.format);
                                    if prop.validate(&next).is_ok() {
                                        this.write(did.clone(), key.clone(), next, cx);
                                    }
                                }
                            })),
                    );
                }
                content = content.child(thermostat);
            }
            if let Some(mode) = state
                .spec
                .properties
                .iter()
                .find(|p| p.name == "mode" && p.service == "air-conditioner")
            {
                excluded.insert(mode.key());
                let mut modes = div().flex().gap(px(6.));
                for (index, choice) in mode.choices.iter().enumerate() {
                    let selected = state.values.get(&mode.key()).and_then(Value::as_f64)
                        == choice.value.as_f64();
                    let color = if selected {
                        rgb(0xffffff).into()
                    } else {
                        p.secondary
                    };
                    let icon = match choice.value.as_i64() {
                        Some(0) => "sparkles",
                        Some(1) => "snowflake",
                        Some(2) => "drop",
                        Some(3) => "sun.max",
                        _ => "wind",
                    };
                    let did = state.device.did.clone();
                    let key = mode.key();
                    let value = choice.value.clone();
                    let enabled = state.online && self.busy == 0;
                    modes = modes.child(
                        div()
                            .id(("ac-mode", index))
                            .flex_1()
                            .py(px(9.))
                            .rounded(px(10.))
                            .bg(if selected { p.blue } else { p.subtle })
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(5.))
                            .cursor_pointer()
                            .opacity(if enabled { 1. } else { 0.5 })
                            .child(self.compact_icon(icon, 17., color))
                            .child(label(choice_title(choice), 12., color))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if enabled {
                                    this.write(did.clone(), key.clone(), value.clone(), cx);
                                }
                            })),
                    );
                }
                content = content.child(modes);
            }
            if let Some(fan) = state
                .spec
                .properties
                .iter()
                .find(|p| p.name == "fan-level" && p.service == "fan-control")
            {
                excluded.insert(fan.key());
                let options: Vec<_> = fan
                    .choices
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (choice_title(c), i.to_string()))
                    .collect();
                let selected = fan
                    .choices
                    .iter()
                    .position(|c| {
                        c.value.as_f64() == state.values.get(&fan.key()).and_then(Value::as_f64)
                    })
                    .map(|i| i.to_string())
                    .unwrap_or_default();
                let did = state.device.did.clone();
                let property = fan.clone();
                let enabled = state.online;
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(label(l("风速", "Fan Speed"), 12., p.secondary))
                        .child(self.compact_segments(
                            "ac-fan",
                            options,
                            selected,
                            246.,
                            cx,
                            move |this, index, _, cx| {
                                if enabled
                                    && let Ok(index) = index.parse::<usize>()
                                    && let Some(choice) = property.choices.get(index)
                                {
                                    this.write(
                                        did.clone(),
                                        property.key(),
                                        choice.value.clone(),
                                        cx,
                                    );
                                }
                            },
                        )),
                );
            }
            if let Some(swing) = state
                .spec
                .properties
                .iter()
                .find(|p| p.name == "vertical-swing")
            {
                excluded.insert(swing.key());
                content = content.child(self.compact_property(&state, swing, window, cx));
            }
            content=content.child(label(l("家庭中的当前温度使用设定温度占位，此设备没有实测室温读数。",
                "Home uses the target temperature as a placeholder for the current temperature. This device does not report measured room temperature."),11.,p.secondary));
        }
        let remaining: Vec<_> = state
            .spec
            .properties
            .iter()
            .filter(|prop| (prop.readable || prop.writable) && !excluded.contains(&prop.key()))
            .cloned()
            .collect();
        if state.online && state.spec.has_no_usable_capabilities() {
            let (notice_title, notice_detail) =
                passive_device_notice_texts(&state, mijialan_core::localization::english());
            let remove_did = did.to_string();
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(12.))
                    .bg(p.subtle)
                    .border(px(0.5))
                    .border_color(p.line)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(self.compact_icon("info.circle", 14., p.primary))
                            .child(
                                label(notice_title, 13., p.primary)
                                    .font_weight(FontWeight::SEMIBOLD),
                            ),
                    )
                    .child(label(notice_detail, 12., p.secondary))
                    .child(
                        div().flex().child(
                            self.compact_button(
                                "passive-remove-device",
                                l("从清单移除", "Remove from List"),
                                p,
                                false,
                            )
                            .text_color(rgb(0xff453a))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.compact.remove_confirmation = Some(remove_did.clone());
                                    cx.notify();
                                },
                            )),
                        ),
                    ),
            );
        } else if !remaining.is_empty() {
            let id = format!("{did}:controls");
            let special = state.spec.kind == "light" || state.spec.kind == "air-conditioner";
            let expanded = !special || self.session.borrow().compact.expanded.contains(&id);
            if special {
                content =
                    content.child(self.compact_disclosure(&id, l("更多控制", "More Controls"), cx));
            }
            if expanded {
                let mut rows = div().flex().flex_col().gap(px(8.));
                if ["cooker", "health-pot", "juicer", "air-fryer"]
                    .contains(&state.spec.kind.as_str())
                {
                    rows=rows.child(label(l("先选择下次菜单，再点开始。选择参数不会启动设备。","Choose the next menu, then press Start. Selecting settings does not start the device."),11.,p.secondary));
                }
                for prop in remaining {
                    rows = rows.child(self.compact_property(&state, &prop, window, cx));
                }
                content = content.child(rows);
            }
        }
        for action in &state.spec.actions {
            let did = did.to_string();
            let siid = action.siid;
            let aiid = action.aiid;
            let confirms_state = state.spec.kind == "vacuum";
            let inputs: Option<Vec<_>> = action
                .inputs
                .iter()
                .map(|prop| {
                    self.drafts
                        .get(&format!("{did}:{}", prop.key()))
                        .or_else(|| state.values.get(&prop.key()))
                        .cloned()
                })
                .collect();
            let enabled = state.online && inputs.is_some() && self.busy == 0;
            content = content.child(
                self.compact_button(
                    SharedString::from(format!("action:{siid}:{aiid}")),
                    action.label().to_owned(),
                    p,
                    false,
                )
                .opacity(if enabled { 1. } else { 0.4 })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if enabled {
                        let did = did.clone();
                        let inputs = inputs.clone().unwrap_or_default();
                        this.run(cx, move |engine| {
                            engine.action(&did, siid, aiid, inputs)?;
                            Ok(if confirms_state {
                                l("设备状态已确认", "Device state confirmed")
                            } else {
                                l("设备已确认动作", "Device acknowledged the action")
                            })
                        });
                    }
                })),
            );
        }
        content = content.child(divider(p));
        let information = format!("{did}:information");
        content = content.child(self.compact_disclosure(
            &information,
            l("设备信息", "Device Information"),
            cx,
        ));
        if self
            .session
            .borrow()
            .compact
            .expanded
            .contains(&information)
        {
            let mut info = div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(self.compact_info_row(l("名称", "Name"), state.device.name.clone(), p))
                .child(self.compact_info_row(l("房间", "Room"), state.device.room.clone(), p))
                .child(self.compact_info_row(
                    l("IP 地址", "IP Address"),
                    state.device.host.to_string(),
                    p,
                ))
                .child(self.compact_info_row(l("型号", "Model"), state.device.model.clone(), p))
                .child(divider(p))
                .child(
                    label(l("当前读数", "Current Readings"), 11., p.primary)
                        .font_weight(FontWeight::MEDIUM),
                );
            let readable_props: Vec<_> = state
                .spec
                .properties
                .iter()
                .filter(|p| p.readable)
                .collect();
            if readable_props.is_empty() {
                info = info.child(label(
                    if state.spec.has_empty_capability_spec() {
                        l(
                            "此设备规格无可读属性",
                            "No readable properties in this device specification.",
                        )
                    } else {
                        l(
                            "当前版本暂未适配可读属性",
                            "No readable properties are adapted in this version yet.",
                        )
                    },
                    11.,
                    p.secondary,
                ));
            } else {
                for prop in readable_props {
                    let value = state
                        .values
                        .get(&prop.key())
                        .map(|v| property_value(prop, v))
                        .unwrap_or(l("尚未读取", "Not Read Yet"));
                    info = info.child(self.compact_info_row(prop.label().into(), value, p));
                }
            }
            if !state.spec.compatibility.is_empty() {
                let compatibility = format!("{did}:compatibility");
                info = info.child(divider(p)).child(self.compact_disclosure(
                    &compatibility,
                    l("兼容性说明", "Compatibility"),
                    cx,
                ));
                if self
                    .session
                    .borrow()
                    .compact
                    .expanded
                    .contains(&compatibility)
                {
                    let english = mijialan_core::localization::english();
                    let mut notes = div().flex().flex_col().gap(px(10.))
                        .child(label(l("以下为当前版本的功能支持情况，无需手动确认。",
                            "Feature support in this version is listed below. No manual confirmation is needed."), 11., p.secondary));
                    for capability in &state.spec.compatibility {
                        notes = notes.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(label(capability.title(english).to_owned(), 11., p.primary))
                                .child(label(
                                    capability.explanation(english).to_owned(),
                                    11.,
                                    p.secondary,
                                )),
                        );
                    }
                    info = info.child(notes);
                }
            }
            content = content.child(info);
        }
        let management = format!("{did}:management");
        content = content.child(self.compact_disclosure(
            &management,
            l("设备管理", "Device Management"),
            cx,
        ));
        if self.session.borrow().compact.expanded.contains(&management) {
            let supported = maps_to_home(&state);
            let bridged = self
                .engine
                .store
                .config()
                .devices
                .iter()
                .find(|d| d.did == state.device.did)
                .is_some_and(|d| d.bridged);
            let did = did.to_string();
            let remove = did.clone();
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(label(l("在「家庭」中显示", "Show in Home"), 12., p.primary))
                    .child(
                        self.compact_toggle(
                            "show-device",
                            bridged && supported,
                            supported,
                            true,
                            p,
                        )
                        .when(supported, |toggle| {
                            toggle.on_click(cx.listener(move |this, _, _, cx| {
                                this.compact_set_bridged(&did, !bridged, cx)
                            }))
                        }),
                    ),
            );
            if !supported {
                let unsupported_message = if !state.spec.is_loaded() {
                    homekit_unavailable(Some(&state))
                } else if state.spec.is_passive_gateway() {
                    l(
                        "纯网关不支持加入「家庭」，且无法代理其下的蓝牙或子设备。",
                        "Gateways cannot be added to Home and cannot proxy Bluetooth or subdevices connected through them.",
                    )
                } else if state.spec.has_empty_capability_spec() {
                    l(
                        "这台设备没有可映射到「家庭」的功能项。",
                        "This device has no features that map to Home.",
                    )
                } else if state.spec.has_no_usable_capabilities() {
                    l(
                        "当前版本暂未适配此设备的局域网控制项，暂不支持加入「家庭」。",
                        "LAN controls for this device are not adapted in this version yet, so it cannot be added to Home.",
                    )
                } else {
                    l(
                        "「家庭」没有对应的配件类型，这台设备只能在这里控制。",
                        "No matching accessory type in Home. Control this device here.",
                    )
                };
                content = content.child(label(unsupported_message, 11., p.secondary));
            }
            content = content.child(
                div()
                    .id("remove-device")
                    .cursor_pointer()
                    .child(label(
                        l("从清单移除", "Remove from List"),
                        12.,
                        rgb(0xff453a).into(),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.compact.remove_confirmation = Some(remove.clone());
                        cx.notify();
                    })),
            );
        }
        if self.compact.remove_confirmation.as_deref() == Some(did) {
            let remove = did.to_string();
            content=content.child(group(p).p(px(12.)).gap(px(10.))
                .child(label(l("从设备清单移除？也会从此桥的家庭配件中移除。","Remove from Device List? It will also be removed from this bridge in Home."),12.,p.primary))
                .child(div().flex().justify_end().gap(px(8.))
                    .child(self.compact_button("cancel-remove",l("取消","Cancel"),p,false).on_click(cx.listener(|this,_,_,cx|{this.compact.remove_confirmation=None;cx.notify();})))
                    .child(self.compact_button("confirm-remove",l("移除","Remove"),p,false).text_color(rgb(0xff453a)).on_click(cx.listener(move|this,_,_,cx|{
                        this.compact.remove_confirmation=None;
                        let remove=remove.clone();
                        this.run(cx,move|engine|{engine.remove(&remove)?;Ok(l("设备已移除","Device removed"))});this.go(Page::Devices,cx);
                    })))));
        }
        content.into_any_element()
    }
    fn compact_purifier_readings(
        &self,
        readings: &mijialan_core::PurifierReadings,
        p: Palette,
    ) -> Div {
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(p.subtle);
        if readings.has_environment() {
            let mut row = div().flex().items_center().gap(px(12.));
            if let Some(pm) = &readings.particulate {
                row = row.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(label("PM2.5", 11., p.secondary))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(4.))
                                .child(
                                    label(
                                        pm.number().unwrap_or_else(|| "—".into()),
                                        29.,
                                        p.primary,
                                    )
                                    .font_weight(FontWeight::MEDIUM),
                                )
                                .when(pm.value.is_some(), |line| {
                                    line.child(label(pm.unit.trim().to_owned(), 11., p.secondary))
                                }),
                        ),
                );
            }
            if readings.temperature.is_some() || readings.humidity.is_some() {
                if readings.particulate.is_some() {
                    row = row.child(div().w(px(0.5)).h(px(38.)).flex_shrink_0().bg(p.line));
                }
                let mut side = div().flex_1().flex().flex_col().gap(px(6.));
                if let Some(temperature) = &readings.temperature {
                    side = side.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(self.compact_icon("thermometer", 12., p.secondary))
                            .child(label(l("温度", "Temperature"), 12., p.secondary).flex_1())
                            .child(label(
                                temperature.formatted().unwrap_or_else(|| "—".into()),
                                12.,
                                p.primary,
                            )),
                    );
                }
                if let Some(humidity) = &readings.humidity {
                    side = side.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(self.compact_icon("drop", 12., p.secondary))
                            .child(label(l("湿度", "Humidity"), 12., p.secondary).flex_1())
                            .child(label(
                                humidity.formatted().unwrap_or_else(|| "—".into()),
                                12.,
                                p.primary,
                            )),
                    );
                }
                row = row.child(side);
            }
            card = card.child(row);
        }
        if readings.has_filter() {
            if readings.has_environment() {
                card = card.child(divider(p));
            }
            let mut row = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(label(l("滤芯剩余", "Filter remaining"), 12., p.secondary).flex_1());
            if let Some(percent) = readings
                .filter_life
                .as_ref()
                .filter(|m| m.unit == "%")
                .and_then(|m| m.value)
            {
                let ratio = (percent / 100.).clamp(0., 1.) as f32;
                row = row.child(
                    div()
                        .w(px(40.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(p.icon)
                        .overflow_hidden()
                        .child(div().h_full().w(relative(ratio)).rounded_full().bg(p.blue)),
                );
            }
            row = row.child(label(
                readings.filter_text().unwrap_or_else(|| "—".into()),
                12.,
                p.primary,
            ));
            card = card.child(row);
        }
        card
    }
    fn compact_set_bridged(&mut self, did: &str, bridged: bool, cx: &mut Context<Self>) {
        self.change_home_selection(did.into(), None, bridged, cx);
    }

    fn compact_home_services(
        &self,
        did: &str,
        model: &str,
        choices: Vec<(HomeService, bool)>,
        included: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let (advanced, main): (Vec<_>, Vec<_>) = choices
            .into_iter()
            .partition(|(service, _)| service.advanced_for(model));
        let mut list = div().pl(px(43.)).pr(px(12.)).pb(px(5.));
        for (service, selected) in main {
            list = list.child(self.compact_home_service(did, service, selected, included, p, cx));
        }
        if !advanced.is_empty() {
            let key = format!("home-advanced:{did}");
            let open = self.session.borrow().compact.expanded.contains(&key);
            list = list
                .child(divider(p))
                .child(div().py(px(5.)).child(self.compact_disclosure(
                    &key,
                    format!("{} ({})", t("高级项目"), advanced.len()),
                    cx,
                )));
            if open {
                for (service, selected) in advanced {
                    list = list
                        .child(self.compact_home_service(did, service, selected, included, p, cx));
                }
            }
        }
        list
    }

    fn compact_home_service(
        &self,
        did: &str,
        service: HomeService,
        selected: bool,
        included: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let did = did.to_owned();
        let enabled = included && self.busy == 0;
        div().child(divider(p)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .py(px(5.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(label(
                            service.title().to_owned(),
                            12.,
                            if included { p.primary } else { p.secondary },
                        ))
                        .child(label(service.detail(), 11., p.secondary)),
                )
                .child(
                    self.compact_toggle(
                        SharedString::from(format!("home-service:{did}:{}", service.key)),
                        included && selected,
                        enabled,
                        true,
                        p,
                    )
                    .when(enabled, |toggle| {
                        toggle.on_click(cx.listener(move |this, _, _, cx| {
                            this.change_home_selection(
                                did.clone(),
                                Some(service.key.clone()),
                                !selected,
                                cx,
                            );
                        }))
                    }),
                ),
        )
    }

    fn compact_icon(&self, name: &str, size: f32, color: Hsla) -> Div {
        div()
            .size(px(size))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .when_some(self.assets.symbol(name), |d, path| {
                d.child(
                    svg()
                        .path(path)
                        .size(px(size * 1.2))
                        .flex_shrink_0()
                        .text_color(color),
                )
            })
    }
    fn compact_icon_button(
        &self,
        id: impl Into<SharedString>,
        name: &str,
        p: Palette,
    ) -> Stateful<Div> {
        div()
            .id(id.into())
            .size(px(30.))
            .flex_shrink_0()
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(p.primary.opacity(0.055)))
            .child(self.compact_icon(name, 14., p.secondary))
    }
    fn compact_button(
        &self,
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        p: Palette,
        primary: bool,
    ) -> Stateful<Div> {
        div()
            .id(id.into())
            .px(px(8.))
            .h(px(24.))
            .rounded(px(5.))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.))
            .line_height(px(15.))
            .bg(if primary {
                p.blue
            } else {
                p.icon.opacity(0.65)
            })
            .text_color(if primary {
                rgb(0xffffff).into()
            } else {
                p.primary
            })
            .hover(move |s| s.bg(if primary { p.blue.opacity(0.8) } else { p.icon }))
            .child(title.into())
    }
    fn compact_toggle(
        &self,
        id: impl Into<SharedString>,
        on: bool,
        enabled: bool,
        mini: bool,
        p: Palette,
    ) -> Stateful<Div> {
        let (w, h) = if mini { (26., 15.) } else { (32., 18.) };
        div()
            .id(id.into())
            .w(px(w))
            .h(px(h))
            .rounded(px(h / 2.))
            .flex_shrink_0()
            .bg(if on { p.blue } else { p.icon })
            .opacity(if enabled { 1. } else { 0.55 })
            .when(enabled, |d| d.cursor_pointer())
            .relative()
            .child(
                div()
                    .absolute()
                    .top(px(1.))
                    .left(px(if on { w - h + 1. } else { 1. }))
                    .size(px(h - 2.))
                    .rounded_full()
                    .bg(rgb(0xf3f3f4))
                    .shadow_sm(),
            )
    }
    fn compact_retry(&mut self, dids: Vec<String>, cx: &mut Context<Self>) {
        self.run(cx, move |engine| {
            for did in dids {
                let _ = engine.retry(&did);
            }
            Ok(l("设备状态已刷新", "Device states refreshed"))
        });
    }
    fn compact_scan(&mut self, cx: &mut Context<Self>) {
        self.session.borrow_mut().compact.last_scan = Some(std::time::Instant::now());
        self.compact.scanning = true;
        if self.engine.is_demo() {
            cx.notify();
            return;
        }
        self.run(cx, |engine| {
            let found = discovery::discover(Duration::from_secs(3))?;
            engine.update_discovered_hosts(&found)?;
            engine.refresh_all();
            Ok(l("局域网扫描完成", "LAN scan complete"))
        });
    }
    fn compact_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(cx);
        if self.page == Page::Devices {
            let states = self.engine.states();
            let count = states.iter().filter(|s| s.online).count();
            return div()
                .h(px(64.))
                .flex_shrink_0()
                .pl(px(16.))
                .pr(px(12.))
                .pt(px(14.))
                .pb(px(12.))
                .flex()
                .justify_between()
                .items_start()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            label(
                                if self.engine.is_demo() {
                                    l("米家局域网桥 · 演示", "MijiaLAN · Demo")
                                } else {
                                    l("米家局域网桥", "MijiaLAN")
                                },
                                15.,
                                p.primary,
                            )
                            .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().size(px(7.)).rounded_full().bg(if count > 0 {
                                    rgb(0x30d158).into()
                                } else {
                                    p.secondary
                                }))
                                .child(label(
                                    if self.compact.scanning {
                                        l("正在扫描局域网…", "Scanning the LAN…")
                                    } else {
                                        l(
                                            &format!("{count} 台在线 · 共 {} 台", states.len()),
                                            &format!("{count} online · {} total", states.len()),
                                        )
                                    },
                                    12.,
                                    p.secondary,
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(2.))
                        .child(
                            self.compact_icon_button("compact-refresh", "arrow.clockwise", p)
                                .on_click(cx.listener(|this, _, _, cx| this.compact_scan(cx))),
                        )
                        .child({
                            let has_badge = cx.has_global::<crate::diagnostics::Diagnostics>()
                                && cx
                                    .global::<crate::diagnostics::Diagnostics>()
                                    .has_updated_since_saved();
                            self.compact_icon_button("compact-feedback", "questionmark.circle", p)
                                .relative()
                                .when(has_badge, |btn| {
                                    btn.child(
                                        div()
                                            .absolute()
                                            .top(px(4.))
                                            .right(px(4.))
                                            .size(px(6.))
                                            .rounded_full()
                                            .bg(p.blue),
                                    )
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.go(Page::Feedback, cx)))
                        })
                        .child(
                            self.compact_icon_button("compact-settings", "gearshape", p)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.go(Page::Settings, cx)),
                                ),
                        ),
                )
                .into_any_element();
        }
        let (title, back, route) = match &self.page {
            Page::Detail(did) => (
                self.engine
                    .state(did)
                    .map(|s| device_name(&s.device))
                    .unwrap_or(l("设备", "Devices")),
                l("设备", "Devices"),
                Page::Devices,
            ),
            Page::Settings => (l("设置", "Settings"), l("设备", "Devices"), Page::Devices),
            Page::Feedback => (
                l("遇到问题？", "Report an Issue"),
                l("设备", "Devices"),
                Page::Devices,
            ),
            Page::Guide => (
                l("引导教程", "Setup Guide"),
                l("设置", "Settings"),
                Page::Settings,
            ),
            Page::Bridge => (
                l("管理家庭设备", "Manage Home Devices"),
                l("设置", "Settings"),
                Page::Settings,
            ),
            Page::PairingDiagnostics => (
                l("配对诊断", "Pairing Diagnostics"),
                l("桥接", "Bridge"),
                Page::Bridge,
            ),
            Page::DevicesManagement => (
                l("米家设备", "Mijia Devices"),
                l("设置", "Settings"),
                Page::Settings,
            ),
            Page::Login => (
                l("扫码导入", "QR Import"),
                l("设置", "Settings"),
                Page::Settings,
            ),
            Page::Add => (
                l("手动添加设备", "Add Device Manually"),
                l("设置", "Settings"),
                Page::Settings,
            ),
            Page::Discover => (
                l("发现设备", "Discover Devices"),
                l("设置", "Settings"),
                Page::Settings,
            ),
            Page::Devices => unreachable!(),
        };
        let route = self.guide_back(route);
        let back = if route == Page::Guide {
            l("教程", "Guide")
        } else {
            back
        };
        let side = if mijialan_core::localization::english() {
            80.
        } else {
            62.
        };
        let mut trailing = div()
            .w(px(side))
            .h(px(30.))
            .flex()
            .items_center()
            .justify_end();
        if let Page::Detail(did) = &self.page
            && let Some(state) = self.engine.state(did)
            && let Some(power) = primary_power(&state)
        {
            if let Some(on) = power_value(&state) {
                let did = did.clone();
                let key = power.key();
                let enabled = state.online && self.busy == 0;
                trailing = trailing.child(
                    self.compact_toggle("header-power", on, enabled, true, p)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if enabled {
                                this.write(did.clone(), key.clone(), json!(!on), cx);
                            }
                        })),
                );
            } else {
                trailing = trailing.child(label(l("未知", "Unknown"), 11., p.secondary));
            }
        }
        div()
            .h(px(48.))
            .flex_shrink_0()
            .px(px(14.))
            .pt(px(10.))
            .pb(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .id("compact-back")
                    .w(px(side))
                    .h(px(30.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(self.compact_icon("chevron.left", 12., p.blue))
                    .child(label(back, 13., p.blue))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(route.clone(), cx))),
            )
            .child(
                label(title, 15., p.primary)
                    .flex_1()
                    .text_center()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(trailing)
            .into_any_element()
    }
    fn compact_home(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(cx);
        let states = self.engine.states();
        let online: Vec<_> = states.iter().filter(|s| s.online).collect();
        let offline: Vec<_> = states.iter().filter(|s| !s.online).collect();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(12.))
            .pt(px(2.))
            .pb(px(12.));
        if states.is_empty() {
            body = body.child(
                div()
                    .py(px(30.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .child(self.compact_icon("house", 30., p.secondary))
                    .child(
                        label(l("把设备带到控制中心", "Add Your Devices"), 13., p.primary)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(
                        label(
                            l(
                                "导入米家设备后，即可在这里通过局域网控制。",
                                "Import your Mijia devices to control them here over the LAN.",
                            ),
                            12.,
                            p.secondary,
                        )
                        .text_center(),
                    )
                    .child(
                        self.compact_button(
                            "empty-setup",
                            l("导入设备", "Import Devices"),
                            p,
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.go(Page::Settings, cx))),
                    ),
            );
        } else if online.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(12.))
                    .child(self.compact_icon("wifi.slash", 20., p.secondary))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(label(
                                l("暂时没有在线设备", "No Devices Online"),
                                13.,
                                p.primary,
                            ))
                            .child(label(
                                l(
                                    "设备连接后会自动出现在这里",
                                    "Devices appear here when they reconnect.",
                                ),
                                11.,
                                p.secondary,
                            )),
                    ),
            );
        } else {
            let mut grid = div().flex().flex_wrap().gap(px(8.));
            for state in online {
                let did = state.device.did.clone();
                let open = did.clone();
                let key = primary_power(state).map(Property::key);
                let on = power_value(state);
                let is_on = on == Some(true);
                let mut subtitle = state.device.room.clone();
                if !subtitle.is_empty() {
                    subtitle.push_str(" · ");
                }
                subtitle.push_str(&summary(&self.engine, state));
                let tile = div()
                    .id(SharedString::from(format!("online:{did}")))
                    .w(px(164.))
                    .min_h(px(104.))
                    .p(px(12.))
                    .rounded(px(14.))
                    .bg(p.tile)
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.primary.opacity(0.12)))
                    .child(
                        div()
                            .size(px(32.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if is_on { p.blue } else { p.icon })
                            .child(self.compact_icon(
                                symbol(state),
                                20.,
                                if is_on {
                                    rgb(0xffffff).into()
                                } else {
                                    p.primary
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .w_full()
                            .child(
                                label(tile_name(&state.device), 14., p.primary)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_clamp(2),
                            )
                            .child(label(subtitle, 12., p.secondary).line_clamp(2)),
                    )
                    .child(
                        self.compact_icon_button(
                            SharedString::from(format!("detail:{did}")),
                            "chevron.right",
                            p,
                        )
                        .absolute()
                        .right(px(5.))
                        .top(px(5.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.go(Page::Detail(open.clone()), cx);
                        })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.busy > 0 {
                            return;
                        }
                        if let (Some(key), Some(on)) = (&key, on) {
                            this.write(did.clone(), key.clone(), json!(!on), cx);
                        } else {
                            this.go(Page::Detail(did.clone()), cx);
                        }
                    }));
                grid = grid.child(self.compact_context_menu(tile, state.device.did.clone(), cx));
            }
            body = body.child(grid);
        }
        if !offline.is_empty() {
            let selected = self.session.borrow().compact.selected_offline.clone();
            let all_unknown = offline.iter().all(|s| s.error.is_none());
            let dids: Vec<_> = offline.iter().map(|s| s.device.did.clone()).collect();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(4.))
                    .pt(px(2.))
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .child(
                                label(
                                    if all_unknown {
                                        l("正在检测", "Checking")
                                    } else {
                                        l("离线设备", "Offline Devices")
                                    },
                                    11.,
                                    p.secondary,
                                )
                                .font_weight(FontWeight::MEDIUM),
                            )
                            .child(label(offline.len().to_string(), 11., p.tertiary)),
                    )
                    .child(
                        div()
                            .id("retry-all")
                            .cursor_pointer()
                            .child(label(
                                if self.busy > 0 {
                                    l("正在重试…", "Retrying…")
                                } else {
                                    l("全部重试", "Retry All")
                                },
                                11.,
                                p.blue,
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.busy == 0 {
                                    this.compact_retry(dids.clone(), cx);
                                }
                            })),
                    ),
            );
            let mut grid = div().flex().flex_wrap().gap(px(8.));
            for state in &offline {
                let did = state.device.did.clone();
                let active = selected.as_deref() == Some(&did);
                let tile = div()
                    .id(SharedString::from(format!("offline:{did}")))
                    .w(px(106.66))
                    .h(px(75.))
                    .p(px(10.))
                    .rounded(px(10.))
                    .bg(p.subtle)
                    .border(px(if active { 1.5 } else { 0. }))
                    .border_color(p.blue)
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .relative()
                    .hover(move |s| s.bg(p.tile))
                    .child(self.compact_icon(symbol(state), 18., p.secondary))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .w_full()
                            .child(
                                label(tile_name(&state.device), 11., p.secondary)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate(),
                            )
                            .child(
                                label(
                                    if state.device.room.is_empty() {
                                        l("未分配房间", "No Room Assigned")
                                    } else {
                                        state.device.room.clone()
                                    },
                                    10.,
                                    p.secondary,
                                )
                                .truncate(),
                            ),
                    )
                    .when(issue(&self.engine, state).2, |d| {
                        d.child(
                            div()
                                .absolute()
                                .right(px(9.))
                                .top(px(9.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(rgb(0xff9f0a)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut session = this.session.borrow_mut();
                        session.compact.selected_offline =
                            if session.compact.selected_offline.as_deref() == Some(&did) {
                                None
                            } else {
                                Some(did.clone())
                            };
                        cx.notify();
                    }));
                grid = grid.child(self.compact_context_menu(tile, state.device.did.clone(), cx));
            }
            body = body.child(grid);
            if let Some(state) = offline
                .into_iter()
                .find(|s| selected.as_deref() == Some(&s.device.did))
            {
                body = body.child(self.compact_offline_card(state, true, cx));
            }
        }
        body.into_any_element()
    }
    fn compact_disclosure(&self, id: &str, title: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = Palette::new(cx);
        let expanded = self.session.borrow().compact.expanded.contains(id);
        let key = id.to_string();
        div()
            .id(SharedString::from(format!("disclosure:{id}")))
            .flex()
            .items_center()
            .gap(px(5.))
            .min_h(px(23.))
            .cursor_pointer()
            .child(self.compact_icon(
                if expanded {
                    "chevron.down"
                } else {
                    "chevron.right"
                },
                9.,
                p.primary,
            ))
            .child(label(title, 12., p.primary).font_weight(FontWeight::MEDIUM))
            .on_click(cx.listener(move |this, _, _, cx| {
                let mut session = this.session.borrow_mut();
                if !session.compact.expanded.remove(&key) {
                    session.compact.expanded.insert(key.clone());
                }
                cx.notify();
            }))
    }
    fn compact_offline_card(
        &self,
        state: &DeviceState,
        show_open: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = Palette::new(cx);
        let (title, message, attention) = issue(&self.engine, state);
        let did = state.device.did.clone();
        let open = did.clone();
        let error_key = format!("{did}:raw-error");
        let expanded = self.session.borrow().compact.expanded.contains(&error_key);
        div()
            .p(px(12.))
            .rounded(px(10.))
            .bg(p.subtle)
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(4.))
                    .child(
                        label(device_name(&state.device), 13., p.primary)
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex_1()
                            .line_clamp(2),
                    )
                    .child(label(
                        title,
                        11.,
                        if attention {
                            rgb(0xff9f0a).into()
                        } else {
                            p.secondary
                        },
                    )),
            )
            .child(label(message, 12., p.secondary))
            .child(self.compact_info_row(
                l("房间", "Room"),
                if state.device.room.is_empty() {
                    l("未分配", "Unassigned")
                } else {
                    state.device.room.clone()
                },
                p,
            ))
            .child(self.compact_info_row("IP".into(), state.device.host.to_string(), p))
            .when_some(state.error.clone(), |d, error| {
                d.child(self.compact_disclosure(&error_key, l("原始错误", "Original Error"), cx))
                    .when(expanded, |d| {
                        d.child(label(error, 11., p.secondary).font_family("Menlo"))
                    })
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        self.compact_button(
                            SharedString::from(format!("retry:{did}")),
                            l("重试", "Retry"),
                            p,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.busy == 0 {
                                this.compact_retry(vec![did.clone()], cx);
                            }
                        })),
                    )
                    .when(show_open, |d| {
                        d.child(
                            div()
                                .id("open-offline")
                                .cursor_pointer()
                                .child(label(l("查看设备", "View Device"), 12., p.blue))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.go(Page::Detail(open.clone()), cx)
                                })),
                        )
                    }),
            )
    }
    fn compact_info_row(&self, name: String, value: String, p: Palette) -> Div {
        div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(12.))
            .child(label(name, 11., p.secondary).flex_shrink_0())
            .child(label(value, 11., p.primary).text_right().flex_1())
    }
    fn compact_bridge_status(&self) -> String {
        let info = self.bridge.info();
        if !info.running {
            return if !self.engine.store.config().bridge_enabled {
                l("已关闭", "Off")
            } else if info.error.is_some() {
                l("启动失败", "Could Not Start")
            } else {
                l("正在启动", "Starting")
            };
        }
        if info.paired {
            l(
                &format!("已配对 · {} 个配件", info.accessories),
                &format!("Paired · {} accessories", info.accessories),
            )
        } else if info.accessories == 0 {
            l(
                "尚未配对 · 暂无可桥接配件",
                "Not paired · No bridgeable accessories",
            )
        } else {
            l(
                "尚未配对 · 请打开管理家庭设备",
                "Not paired · Open Manage Home Devices",
            )
        }
    }
    fn compact_bridge_toggle(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(cx);
        let info = self.bridge.info();
        let enabled_in_settings = self.engine.store.config().bridge_enabled;
        let enabled = self.busy == 0 && !self.engine.is_demo();
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(11.))
            .child(self.compact_icon("house", 24., p.primary))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(label(
                        l("启用家庭桥接", "Enable Home Bridge"),
                        13.,
                        p.primary,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(div().size(px(6.)).rounded_full().bg(if info.running {
                                rgb(0x30d158).into()
                            } else {
                                p.secondary
                            }))
                            .child(label(self.compact_bridge_status(), 11., p.secondary)),
                    ),
            )
            .child(
                self.compact_toggle("bridge-on", enabled_in_settings, enabled, false, p)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_bridge_enabled(!enabled_in_settings, cx);
                    })),
            )
    }
    fn compact_nav_row(
        &self,
        id: &str,
        title: String,
        icon: &str,
        value: Option<String>,
        route: Page,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = Palette::new(cx);
        navigation_row(SharedString::from(id.to_string()), p)
            .child(self.compact_icon(icon, 24., p.primary))
            .child(label(title, 13., p.primary).flex_1())
            .when_some(value, |d, v| d.child(label(v, 12., p.secondary)))
            .child(self.compact_icon("chevron.right", 10., p.tertiary))
            .on_click(cx.listener(move |this, _, _, cx| this.go(route.clone(), cx)))
    }
    #[cfg(target_os = "macos")]
    fn compact_login_item(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::macos::login_item::{self, Status};

        let demo = self.engine.is_demo();
        let status = if demo { None } else { login_item::status() };
        let description = if demo {
            l(
                "演示模式中无法更改登录项。",
                "Login items are disabled in demo mode.",
            )
        } else {
            match status {
                Some(Status::PendingApproval) => l(
                    "请在系统设置中允许 MijiaLAN 自动启动。",
                    "Allow MijiaLAN to launch in System Settings.",
                ),
                None => l(
                    "macOS 暂时无法读取登录项状态。",
                    "Login item status is unavailable.",
                ),
                _ => l(
                    "登录 Mac 后在菜单栏启动 MijiaLAN。",
                    "Start MijiaLAN in the menu bar when you log in.",
                ),
            }
        };
        section(l("启动", "Startup"), p)
            .child(
                group(p).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(11.))
                        .child(self.compact_icon("power", 24., p.primary))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(label(l("登录时启动", "Launch at Login"), 13., p.primary))
                                .child(label(description, 11., p.secondary)),
                        )
                        .child(
                            Switch::new("launch-at-login")
                                .checked(status.is_some_and(|status| status != Status::Disabled))
                                .disabled(status.is_none())
                                .on_click(cx.listener(move |this, enabled, _, cx| {
                                    if !this.engine.is_demo() {
                                        let result = login_item::set(*enabled);
                                        this.error = result.is_err();
                                        this.status =
                                            result.err().map_or_else(String::new, |error| {
                                                l(
                                                    &format!("无法更改登录项。{error}"),
                                                    &format!(
                                                        "Could not change the login item. {error}"
                                                    ),
                                                )
                                            });
                                    }
                                    cx.notify();
                                })),
                        ),
                ),
            )
            .when(status == Some(Status::PendingApproval), |view| {
                view.child(
                    self.compact_button(
                        "login-items-settings",
                        l("打开登录项设置…", "Open Login Items Settings…"),
                        p,
                        false,
                    )
                    .on_click(|_, _, _| login_item::open_settings()),
                )
            })
    }

    fn compact_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(cx);
        let config = self.engine.store.config();
        let selected = self
            .engine
            .states()
            .iter()
            .filter(|state| state.device.bridged && maps_to_home(state))
            .count();
        let awake = config.keep_awake;
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(16.))
            .pt(px(6.))
            .pb(px(14.));
        #[cfg(target_os = "macos")]
        {
            body = body.child(self.compact_login_item(p, cx)).child(divider(p));
        }
        body = body.child(
            section(l("Apple「家庭」", "Apple Home"), p)
                .child(
                    group(p)
                        .child(self.compact_bridge_toggle(cx))
                        .child(divider(p).mx(px(12.)))
                        .child(self.compact_nav_row(
                            "manage-home",
                            l("管理家庭设备", "Manage Home Devices"),
                            "gearshape",
                            Some(l(
                                &format!("{selected} 台"),
                                &format!("{selected} selected"),
                            )),
                            Page::Bridge,
                            cx,
                        )),
                )
                .child(
                    group(p).mt(px(2.)).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(12.))
                            .py(px(11.))
                            .child(self.compact_icon("moon", 24., p.primary))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(label(
                                        l("保持电脑唤醒", "Keep Computer Awake"),
                                        13.,
                                        p.primary,
                                    ))
                                    .child(label(
                                        l("家庭桥接运行时生效", "While the Home bridge is running"),
                                        11.,
                                        p.secondary,
                                    )),
                            )
                            .child(
                                self.compact_toggle("keep-awake", awake, true, false, p)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.run(cx, move |engine| {
                                            engine.store.update(|c| c.keep_awake = !awake)?;
                                            Ok(l(
                                                "闲置休眠设置已保存",
                                                "Idle sleep preference saved",
                                            ))
                                        });
                                    })),
                            ),
                    ),
                ),
        );
        body = body.child(divider(p)).child(
            section(l("设备接入", "Device Setup"), p).child(
                group(p)
                    .child(self.compact_nav_row(
                        "open-setup-guide",
                        l("引导教程", "Setup Guide"),
                        "list.bullet.rectangle",
                        None,
                        Page::Guide,
                        cx,
                    ))
                    .child(divider(p).mx(px(12.)))
                    .child(self.compact_nav_row(
                        "mijia-devices",
                        l("米家设备", "Mijia Devices"),
                        "externaldrive",
                        Some(l(
                            &format!("已导入 {} 台", config.devices.len()),
                            &format!("{} imported", config.devices.len()),
                        )),
                        Page::DevicesManagement,
                        cx,
                    ))
                    .child(divider(p).mx(px(12.)))
                    .child(self.compact_region_picker(cx))
                    .when(
                        self.session.borrow().login.saved_region().is_some(),
                        |view| view.child(self.saved_login_controls(cx).px(px(10.)).pb(px(8.))),
                    )
                    .child(
                        self.compact_button(
                            "qr-import",
                            if config.devices.is_empty() {
                                l("扫码导入设备", "Scan to Import Devices")
                            } else {
                                l("重新扫码导入", "Re-import with QR Code")
                            },
                            p,
                            true,
                        )
                        .h(px(25.))
                        .mx(px(10.))
                        .mb(px(9.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.region = this
                                .session
                                .borrow()
                                .compact
                                .region
                                .clone()
                                .unwrap_or_else(|| "cn".into());
                            this.login(cx);
                            this.go(Page::Login, cx);
                        })),
                    )
                    .child(divider(p).mx(px(12.)))
                    .child(self.compact_nav_row(
                        "manual-device",
                        l("手动添加设备", "Add Device Manually"),
                        "plus.circle",
                        None,
                        Page::Add,
                        cx,
                    ))
                    .child(
                        label(
                            l(
                                "扫码读取设备信息，后续控制只走局域网。",
                                "Scan to import. All later control stays on the LAN.",
                            ),
                            11.,
                            p.secondary,
                        )
                        .px(px(12.))
                        .pb(px(11.)),
                    ),
            ),
        );
        let appearance = config.appearance.clone();
        body = body.child(divider(p)).child(
            section(l("外观", "Appearance"), p).child(
                group(p).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(11.))
                        .child(self.compact_icon("paintpalette", 24., p.primary))
                        .child(label(l("外观", "Appearance"), 13., p.primary).flex_1())
                        .child(self.compact_segments(
                            "appearance",
                            vec![
                                (l("自动", "Auto"), "system".into()),
                                (l("浅色", "Light"), "light".into()),
                                (l("深色", "Dark"), "dark".into()),
                            ],
                            if appearance.is_empty() {
                                "system".into()
                            } else {
                                appearance
                            },
                            166.,
                            cx,
                            |this, value, window, cx| this.change_appearance(value, window, cx),
                        )),
                ),
            ),
        );
        let updater = cx.global::<crate::updater::Updater>();
        let updates_enabled = updater.enabled();
        let can_check = updater.can_check();
        let automatically_checks = updater.automatically_checks();
        let automatically_downloads = updater.automatically_downloads();
        let check_label = updater.check_label();
        let notice = updater.available();
        let update_description = if updates_enabled {
            l(
                "安装更新会重启 App，家庭桥接会短暂离线。设备与配对资料会保留。",
                "Installing an update restarts the app and briefly interrupts the Home bridge. Devices and pairing are preserved.",
            )
        } else {
            updater.reason().to_string()
        };
        body = body.child(divider(p)).child(
            section(l("软件更新", "Software Update"), p).child(
                group(p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(12.))
                            .py(px(11.))
                            .child(label(
                                format!("MijiaLAN · Rust {}", env!("CARGO_PKG_VERSION")),
                                13.,
                                p.primary,
                            ))
                            .child(
                                self.compact_button("check-updates", check_label, p, false)
                                    .when(!can_check, |button| button.opacity(0.5))
                                    .when(can_check, |button| {
                                        button.on_click(|_, _, cx| crate::updater::check(cx))
                                    }),
                            ),
                    )
                    .when(updates_enabled, |group| {
                        group.child(divider(p).mx(px(12.))).child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(12.))
                                .py(px(11.))
                                .child(label(
                                    l("自动检查更新", "Automatically Check for Updates"),
                                    13.,
                                    p.primary,
                                ))
                                .child(
                                    self.compact_toggle(
                                        "automatic-updates",
                                        automatically_checks,
                                        true,
                                        false,
                                        p,
                                    )
                                    .on_click(|_, _, cx| {
                                        let updater = cx.global::<crate::updater::Updater>();
                                        updater.set_automatically_checks(
                                            !updater.automatically_checks(),
                                        );
                                        cx.refresh_windows();
                                    }),
                                ),
                        )
                    })
                    .when_some(automatically_downloads, |group, enabled| {
                        group.child(divider(p).mx(px(12.))).child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.))
                                .px(px(12.))
                                .py(px(11.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(label(
                                            l("退出时自动安装", "Install Automatically on Quit"),
                                            13.,
                                            p.primary,
                                        ))
                                        .child(label(
                                            l(
                                                "提前下载，在退出 App 时安装",
                                                "Download ahead and install when the app quits",
                                            ),
                                            11.,
                                            p.secondary,
                                        )),
                                )
                                .child(
                                    self.compact_toggle(
                                        "automatic-downloads",
                                        enabled,
                                        automatically_checks,
                                        false,
                                        p,
                                    )
                                    .when(
                                        automatically_checks,
                                        |toggle| {
                                            toggle.on_click(|_, _, cx| {
                                                let updater =
                                                    cx.global::<crate::updater::Updater>();
                                                updater.set_automatically_downloads(
                                                    !updater
                                                        .automatically_downloads()
                                                        .unwrap_or(false),
                                                );
                                                cx.refresh_windows();
                                            })
                                        },
                                    ),
                                ),
                        )
                    })
                    .when_some(notice, |group, notice| {
                        group.child(label(notice.label(), 11., p.blue).px(px(12.)).pb(px(8.)))
                    })
                    .child(
                        label(update_description, 11., p.secondary)
                            .px(px(12.))
                            .pb(px(11.)),
                    ),
            ),
        );
        let diagnostics = cx.global::<crate::diagnostics::Diagnostics>();
        let collecting = diagnostics.collecting();
        let sending = diagnostics.sending();
        let busy_diagnostics = diagnostics.busy();
        let can_send = diagnostics.can_send() && !self.engine.is_demo();
        let send_label = diagnostics.send_button_label();
        let upload_state = diagnostics.upload_state();
        let copied_code = diagnostics.copied_code();
        let saved_record = diagnostics.saved_record();
        let updated_since_saved = diagnostics.has_updated_since_saved();
        let follow_up_activity = diagnostics.follow_up_activity();
        let export_state = diagnostics.state();
        let exported = matches!(export_state, crate::diagnostics::ExportState::Exported(_));
        body = body.child(divider(p)).child(
            section(l("诊断", "Diagnostics"), p).child(
                group(p).child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(11.))
                        .child(self.compact_icon("stethoscope", 24., p.primary))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(label(
                                    l("诊断报告", "Diagnostic Report"),
                                    13.,
                                    p.primary,
                                ))
                                .child(label(
                                    l(
                                        "在线发送仅上传型号、属性状态与家庭错误码，不含自定义名称、实时读数值、凭据或网络地址。",
                                        "Send Report uploads only models, property statuses, and Home error codes—never custom names, live values, credentials, or addresses.",
                                    ),
                                    11.,
                                    p.secondary,
                                ))
                                .when_some(
                                    match &upload_state {
                                        crate::diagnostics::UploadState::Sent(receipt) => {
                                            Some(Ok(receipt.clone()))
                                        }
                                        crate::diagnostics::UploadState::Failed(message) => {
                                            Some(Err(message.clone()))
                                        }
                                        _ => None,
                                    },
                                    |column, outcome| match outcome {
                                        Ok(receipt) => column.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(5.))
                                                        .child(
                                                            div()
                                                                .size(px(6.))
                                                                .rounded_full()
                                                                .bg(rgb(0x30d158)),
                                                        )
                                                        .child(label(
                                                            l("已发送 · 诊断码", "Sent · Code"),
                                                            11.,
                                                            p.secondary,
                                                        ))
                                                        .child(
                                                            label(receipt.code, 11., p.primary)
                                                                .font_family("Menlo")
                                                                .font_weight(FontWeight::SEMIBOLD),
                                                        ),
                                                )
                                                .child(label(
                                                    if let Some(parent) = receipt.parent_code {
                                                        l(
                                                            &format!("已关联上次诊断码 {parent} 供更新前后对比。"),
                                                            &format!("Linked to previous code {parent} for before/after comparison."),
                                                        )
                                                    } else {
                                                        l(
                                                            "反馈问题时请附上该诊断码。",
                                                            "Include this code when reporting your issue.",
                                                        )
                                                    },
                                                    10.5,
                                                    p.secondary,
                                                )),
                                        ),
                                        Err(message) => column.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.))
                                                .child(
                                                    div()
                                                        .size(px(6.))
                                                        .flex_shrink_0()
                                                        .rounded_full()
                                                        .bg(rgb(0xff9f0a)),
                                                )
                                                .child(label(
                                                    format!(
                                                        "{}{message}",
                                                        l("发送失败：", "Could not send: ")
                                                    ),
                                                    11.,
                                                    p.secondary,
                                                )),
                                        ),
                                    },
                                )
                                .when_some(
                                    (!matches!(
                                        upload_state,
                                        crate::diagnostics::UploadState::Sent(_)
                                    ))
                                    .then(|| saved_record.clone())
                                    .flatten(),
                                    |column, record| {
                                        let is_resolved = matches!(
                                            &follow_up_activity,
                                            crate::diagnostics::FollowUpActivity::Verified(check)
                                                if check.verdict == VerificationVerdict::LooksResolved
                                        );
                                        let code_copy = record.code.clone();
                                        let code_resend = record.code.clone();
                                        let is_copied =
                                            copied_code.as_deref() == Some(record.code.as_str());
                                        column.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(4.))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(5.))
                                                        .child(
                                                            div()
                                                                .size(px(6.))
                                                                .rounded_full()
                                                                .bg(if updated_since_saved {
                                                                    p.blue
                                                                } else {
                                                                    p.secondary
                                                                }),
                                                        )
                                                        .child(label(
                                                            if updated_since_saved {
                                                                l("上次诊断（已更新，可复检）", "Previous report (updated)")
                                                            } else {
                                                                l("上次诊断", "Previous report")
                                                            },
                                                            11.,
                                                            p.secondary,
                                                        ))
                                                        .child(
                                                            label(record.code, 11., p.primary)
                                                                .font_family("Menlo")
                                                                .font_weight(FontWeight::SEMIBOLD),
                                                        ),
                                                )
                                                .when_some(
                                                    match &follow_up_activity {
                                                        crate::diagnostics::FollowUpActivity::VerifyingLocalFix => Some((
                                                            l("正在本机实时探测设备与家庭桥状态…", "Checking local devices & Home bridge…"),
                                                            p.secondary,
                                                        )),
                                                        crate::diagnostics::FollowUpActivity::Verified(check) => Some((
                                                            check.summary_text(),
                                                            match check.verdict {
                                                                VerificationVerdict::LooksResolved => rgb(0x30d158).into(),
                                                                VerificationVerdict::Improved => p.blue,
                                                                _ => p.secondary,
                                                            },
                                                        )),
                                                        _ => None,
                                                    },
                                                    |col, (text, color)| {
                                                        col.child(label(text, 10.5, color))
                                                    },
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_wrap()
                                                        .gap(px(6.))
                                                        .child(
                                                            self.compact_button(
                                                                "settings-copy-prev-code",
                                                                if is_copied {
                                                                    l("已复制", "Copied")
                                                                } else {
                                                                    l("复制上次诊断码", "Copy Previous Code")
                                                                },
                                                                p,
                                                                false,
                                                            )
                                                            .h(px(20.))
                                                            .on_click(move |_, _, cx| {
                                                                crate::diagnostics::copy_code(
                                                                    code_copy.clone(),
                                                                    cx,
                                                                )
                                                            }),
                                                        )
                                                        .child(
                                                            self.compact_button(
                                                                "settings-local-check",
                                                                l("本地复检", "Local Check"),
                                                                p,
                                                                false,
                                                            )
                                                            .h(px(20.))
                                                            .when(busy_diagnostics, |b| b.opacity(0.45))
                                                            .when(!busy_diagnostics, |b| {
                                                                b.on_click(|_, _, cx| {
                                                                    crate::diagnostics::verify_saved_fix(cx)
                                                                })
                                                            }),
                                                        )
                                                        .when(is_resolved, |row| {
                                                            row.child(
                                                                self.compact_button(
                                                                    "settings-resolved-clear",
                                                                    l("已解决 · 清除", "Resolved · Clear"),
                                                                    p,
                                                                    true,
                                                                )
                                                                .h(px(20.))
                                                                .when(busy_diagnostics, |b| b.opacity(0.45))
                                                                .when(!busy_diagnostics, |b| {
                                                                    b.on_click(|_, _, cx| {
                                                                        crate::diagnostics::confirm_saved_resolved(cx)
                                                                    })
                                                                }),
                                                            )
                                                        })
                                                        .when(!is_resolved, |row| {
                                                            row.child(
                                                                self.compact_button(
                                                                    "settings-resend-followup",
                                                                    l("关联此码重发", "Send Follow-up"),
                                                                    p,
                                                                    false,
                                                                )
                                                                .h(px(20.))
                                                                .when(!can_send, |b| b.opacity(0.45))
                                                                .when(can_send, |b| {
                                                                    b.on_click(move |_, _, cx| {
                                                                        crate::diagnostics::send_with_follow_up(
                                                                            Some(code_resend.clone()),
                                                                            cx,
                                                                        )
                                                                    })
                                                                }),
                                                            )
                                                            .child(
                                                                self.compact_button(
                                                                    "settings-dismiss-saved",
                                                                    l("清除记录", "Clear"),
                                                                    p,
                                                                    false,
                                                                )
                                                                .h(px(20.))
                                                                .when(busy_diagnostics, |b| b.opacity(0.45))
                                                                .when(!busy_diagnostics, |b| {
                                                                    b.on_click(|_, _, cx| {
                                                                        crate::diagnostics::dismiss_saved_record(cx)
                                                                    })
                                                                }),
                                                            )
                                                        }),
                                                ),
                                        )
                                    },
                                )
                                .when_some(
                                    match &export_state {
                                        crate::diagnostics::ExportState::Exported(path) => Some(Ok(
                                            path.file_name()
                                                .unwrap_or_default()
                                                .to_string_lossy()
                                                .into_owned(),
                                        )),
                                        crate::diagnostics::ExportState::Failed(message) => {
                                            Some(Err(message.clone()))
                                        }
                                        _ => None,
                                    },
                                    |column, outcome| match outcome {
                                        Ok(file_name) => column.child(label(
                                            format!("{} {file_name}", l("已保存", "Saved")),
                                            11.,
                                            p.secondary,
                                        )),
                                        Err(message) => column.child(label(
                                            format!(
                                                "{} {message}",
                                                l("导出失败：", "Could not export:")
                                            ),
                                            11.,
                                            rgb(0xff9f0a).into(),
                                        )),
                                    },
                                )
                                .child({
                                    let mut actions =
                                        div().flex().flex_wrap().items_center().gap(px(8.)).pt(px(2.));
                                    match &upload_state {
                                        crate::diagnostics::UploadState::Sending => {
                                            actions = actions.child(label(
                                                l("正在读取并发送…", "Reading & sending…"),
                                                11.,
                                                p.secondary,
                                            ));
                                        }
                                        crate::diagnostics::UploadState::Sent(receipt) => {
                                            let code = receipt.code.clone();
                                            let is_copied =
                                                copied_code.as_deref() == Some(code.as_str());
                                            actions = actions
                                                .child(
                                                    self.compact_button(
                                                        "copy-diagnostic-code",
                                                        if is_copied {
                                                            l("已复制", "Copied")
                                                        } else {
                                                            l("复制诊断码", "Copy Code")
                                                        },
                                                        p,
                                                        true,
                                                    )
                                                    .h(px(22.))
                                                    .on_click(move |_, _, cx| {
                                                        crate::diagnostics::copy_code(
                                                            code.clone(),
                                                            cx,
                                                        )
                                                    }),
                                                )
                                                .child(
                                                    self.compact_button(
                                                        "send-diagnostics-again",
                                                        send_label,
                                                        p,
                                                        false,
                                                    )
                                                    .h(px(22.))
                                                    .when(!can_send, |b| b.opacity(0.45))
                                                    .when(can_send, |b| {
                                                        b.on_click(|_, _, cx| {
                                                            crate::diagnostics::send(cx)
                                                        })
                                                    }),
                                                );
                                        }
                                        crate::diagnostics::UploadState::Idle
                                        | crate::diagnostics::UploadState::Failed(_) => {
                                            actions = actions.child(
                                                self.compact_button(
                                                    "send-diagnostics",
                                                    send_label,
                                                    p,
                                                    true,
                                                )
                                                .h(px(22.))
                                                .when(!can_send, |b| b.opacity(0.45))
                                                .when(can_send, |b| {
                                                    b.on_click(|_, _, cx| {
                                                        crate::diagnostics::send(cx)
                                                    })
                                                }),
                                            );
                                        }
                                    }
                                    if collecting {
                                        actions = actions.child(label(
                                            l("正在导出…", "Exporting…"),
                                            11.,
                                            p.secondary,
                                        ));
                                    } else {
                                        actions = actions.child(
                                            self.compact_button(
                                                "export-diagnostics",
                                                l("导出", "Export"),
                                                p,
                                                false,
                                            )
                                            .h(px(22.))
                                            .when(busy_diagnostics, |button| button.opacity(0.45))
                                            .when(!busy_diagnostics, |button| {
                                                button.on_click(|_, _, cx| {
                                                    crate::diagnostics::export(cx, false)
                                                })
                                            }),
                                        );
                                    }
                                    actions
                                })
                                .when(!sending && !collecting, |column| {
                                    column.child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(9.))
                                            .when(exported, |row| {
                                                row.child(
                                                    self.compact_button(
                                                        "reveal-diagnostics",
                                                        l("在文件夹中显示", "Show in Folder"),
                                                        p,
                                                        false,
                                                    )
                                                    .h(px(20.))
                                                    .on_click(|_, _, cx| {
                                                        crate::diagnostics::reveal(cx)
                                                    }),
                                                )
                                            })
                                            .child(
                                                self.compact_button(
                                                    "email-diagnostics",
                                                    l("用邮件发送", "Send by Email"),
                                                    p,
                                                    false,
                                                )
                                                .h(px(20.))
                                                .on_click(|_, _, cx| {
                                                    crate::diagnostics::export(cx, true)
                                                }),
                                            ),
                                    )
                                }),
                        ),
                ),
            ),
        );
        body.child(divider(p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(self.compact_icon("lock", 11., p.secondary))
                            .child(label(
                                l("仅局域网控制", "LAN Control Only"),
                                11.,
                                p.secondary,
                            )),
                    )
                    .child(
                        self.compact_button("quit", l("退出 MijiaLAN", "Quit MijiaLAN"), p, false)
                            .h(px(20.))
                            .on_click(|_, _, cx| cx.quit()),
                    ),
            )
            .into_any_element()
    }
    fn compact_feedback(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(cx);
        let en = mijialan_core::localization::english();
        let selected = self.session.borrow().feedback_category;
        let link_saved = self.session.borrow().feedback_link_saved;
        let show_manual = self.session.borrow().feedback_show_manual_code;
        let text_value = self.feedback_input.read(cx).value().to_string();
        let char_count = text_value.chars().count().min(MAX_FEEDBACK_MESSAGE_CHARS);
        let has_content = selected.is_some() || !text_value.trim().is_empty();

        let diagnostics = cx.global::<crate::diagnostics::Diagnostics>();
        let upload_state = diagnostics.feedback_upload_state();
        let copied_code = diagnostics.feedback_copied_code();
        let saved_record = diagnostics.saved_record();
        let updated = diagnostics.has_updated_since_saved();
        let activity = diagnostics.follow_up_activity();
        let hints = diagnostics.local_environment_hints();
        let busy = diagnostics.busy();
        let active_parent =
            self.active_follow_up_code(saved_record.as_ref().map(|r| r.code.as_str()), cx);
        let normalized_parent = active_parent.as_deref().and_then(normalize_report_code);
        let manual_valid =
            self.manual_code_valid(saved_record.as_ref().map(|r| r.code.as_str()), cx);
        let can_submit = (has_content || normalized_parent.is_some())
            && manual_valid
            && diagnostics.can_send()
            && !self.engine.is_demo();
        let button_label = diagnostics.feedback_button_label(normalized_parent.as_deref());
        let guide_hint = FeedbackCategory::placeholder(selected, en);

        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for category in FeedbackCategory::ALL {
            let is_selected = selected == Some(category);
            let chip_title = l(category.zh_label(), category.en_label());
            chips = chips.child(
                div()
                    .id(SharedString::from(format!(
                        "feedback-category:{}",
                        category.as_str()
                    )))
                    .px(px(10.))
                    .h(px(26.))
                    .rounded(px(13.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .border(px(0.5))
                    .border_color(if is_selected {
                        p.blue
                    } else {
                        p.line.opacity(0.85)
                    })
                    .bg(if is_selected { p.blue } else { p.subtle })
                    .text_color(if is_selected {
                        rgb(0xffffff).into()
                    } else {
                        p.primary
                    })
                    .hover(move |s| {
                        s.bg(if is_selected {
                            p.blue.opacity(0.86)
                        } else {
                            p.tile
                        })
                    })
                    .child(chip_title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_feedback_category(category, cx);
                    })),
            );
        }

        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(11.))
            .px(px(16.))
            .pt(px(4.))
            .pb(px(16.))
            .child(label(
                l(
                    "选择问题类型或简要描述现象，点击发送后会将匿名设备诊断一并传回诊断台。",
                    "Pick an issue type or describe what happened. Sending attaches an anonymous technical snapshot.",
                ),
                12.,
                p.secondary,
            ));

        // 1. Purely local saved report / post-update verification banner
        if let Some(record) = &saved_record {
            let code = record.code.clone();
            let copy_target = code.clone();
            let is_copied = copied_code.as_deref() == Some(code.as_str());
            let current_ver = crate::diagnostics::application_info().version;
            let mut sub_parts = Vec::new();
            if updated && !record.app_version.is_empty() && !current_ver.is_empty() {
                sub_parts.push(format!("v{} → v{current_ver}", record.app_version));
            } else if !record.app_version.is_empty() {
                sub_parts.push(format!("v{}", record.app_version));
            }
            if let Some(cat) = record.category {
                sub_parts.push(l(cat.zh_label(), cat.en_label()));
            }
            let subtitle = if sub_parts.is_empty() {
                l(
                    "可本地复检之前记录的异常是否已恢复",
                    "Check whether previously recorded issues have cleared",
                )
            } else {
                sub_parts.join(" · ")
            };
            body = body.child(
                div()
                    .p(px(10.))
                    .rounded(px(10.))
                    .bg(p.subtle)
                    .border(px(if updated { 0.9 } else { 0.6 }))
                    .border_color(if updated {
                        p.blue.opacity(0.45)
                    } else {
                        p.line
                    })
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(
                                                label(
                                                    if updated {
                                                        l("更新后复检", "Post-Update Check")
                                                    } else {
                                                        l("上次诊断", "Previous Report")
                                                    },
                                                    11.5,
                                                    p.primary,
                                                )
                                                .font_weight(FontWeight::SEMIBOLD),
                                            )
                                            .child(
                                                label(code.clone(), 11.5, p.primary)
                                                    .font_family(if cfg!(target_os = "windows") {
                                                        "Consolas"
                                                    } else {
                                                        "Menlo"
                                                    })
                                                    .font_weight(FontWeight::SEMIBOLD),
                                            ),
                                    )
                                    .child(label(subtitle, 10.5, p.secondary)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        self.compact_button(
                                            "compact-copy-saved-code",
                                            if is_copied {
                                                l("已复制", "Copied")
                                            } else {
                                                l("复制", "Copy")
                                            },
                                            p,
                                            false,
                                        )
                                        .h(px(20.))
                                        .on_click(
                                            move |_, _, cx| {
                                                crate::diagnostics::copy_feedback_code(
                                                    copy_target.clone(),
                                                    cx,
                                                )
                                            },
                                        ),
                                    )
                                    .child(
                                        div()
                                            .id("compact-dismiss-saved-code")
                                            .size(px(20.))
                                            .rounded(px(5.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(p.primary.opacity(0.08)))
                                            .child(label("×", 12., p.secondary))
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
                            crate::diagnostics::FollowUpActivity::VerifyingLocalFix => Some((
                                l(
                                    "正在本机实时探测设备与家庭桥状态…",
                                    "Checking local devices & Home bridge…",
                                ),
                                p.secondary,
                            )),
                            crate::diagnostics::FollowUpActivity::Verified(check) => Some((
                                check.summary_text(),
                                match check.verdict {
                                    VerificationVerdict::LooksResolved => rgb(0x30d158).into(),
                                    VerificationVerdict::Improved => p.blue,
                                    VerificationVerdict::IssuesPersist => rgb(0xff9f0a).into(),
                                    VerificationVerdict::NoTechnicalAnomalyRecorded => p.secondary,
                                },
                            )),
                            _ => None,
                        },
                        |card, (msg, color)| card.child(label(msg, 11., color)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                self.compact_button(
                                    "compact-local-check",
                                    l("本地复检", "Local Check"),
                                    p,
                                    false,
                                )
                                .h(px(22.))
                                .when(busy, |b| b.opacity(0.45))
                                .when(!busy, |b| {
                                    b.on_click(|_, _, cx| crate::diagnostics::verify_saved_fix(cx))
                                }),
                            )
                            .child(
                                self.compact_button(
                                    "compact-resolved-clear",
                                    l("已解决 · 清除", "Resolved · Clear"),
                                    p,
                                    false,
                                )
                                .h(px(22.))
                                .when(busy, |b| b.opacity(0.45))
                                .when(!busy, |b| {
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.session.borrow_mut().feedback_link_saved = false;
                                        crate::diagnostics::confirm_saved_resolved(cx);
                                    }))
                                }),
                            ),
                    )
                    .child(
                        div()
                            .id("compact-toggle-link-saved")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .child(
                                div()
                                    .size(px(13.))
                                    .rounded(px(3.))
                                    .border(px(1.))
                                    .border_color(if link_saved { p.blue } else { p.secondary })
                                    .bg(if link_saved {
                                        p.blue
                                    } else {
                                        transparent_black()
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(link_saved, |box_el| {
                                        box_el.child(label("✓", 9.5, rgb(0xffffff).into()))
                                    }),
                            )
                            .child(label(
                                l(
                                    &format!("仍有问题 · 本次发送关联 {code}"),
                                    &format!("Issue persists · Link {code} when sending"),
                                ),
                                11.,
                                if link_saved { p.primary } else { p.secondary },
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let mut s = this.session.borrow_mut();
                                s.feedback_link_saved = !s.feedback_link_saved;
                                cx.notify();
                            })),
                    ),
            );
        } else if let crate::diagnostics::FollowUpActivity::ConfirmedResolved(code) = &activity {
            body = body.child(group(p).p(px(9.)).child(label(
                l(
                    &format!("已标记 {code} 解决，并已清除本机复检基线。"),
                    &format!("Marked {code} resolved and cleared the local baseline."),
                ),
                11.5,
                p.secondary,
            )));
        }

        // 2. Instant zero-network local environment self-check cards
        for (idx, hint) in hints.iter().enumerate() {
            let accent: Hsla = if hint.is_self_service_actionable() {
                rgb(0xff9f0a).into()
            } else {
                p.blue
            };
            let mut header = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(
                    label(hint.title(), 11.5, p.primary)
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_1(),
                );
            match &hint.kind {
                LocalEnvironmentHintKind::TokenRejected { .. } => {
                    header = header.child(
                        self.compact_button(
                            SharedString::from(format!("compact-hint-reimport-{idx}")),
                            l("去重新导入", "Re-import"),
                            p,
                            false,
                        )
                        .h(px(20.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.region = this
                                .session
                                .borrow()
                                .compact
                                .region
                                .clone()
                                .unwrap_or_else(|| "cn".into());
                            this.login(cx);
                            this.go(Page::Login, cx);
                        })),
                    );
                }
                LocalEnvironmentHintKind::NetworkIsolation { .. } => {
                    header = header.child(
                        self.compact_button(
                            SharedString::from(format!("compact-hint-rescan-{idx}")),
                            l("重新扫描", "Rescan"),
                            p,
                            false,
                        )
                        .h(px(20.))
                        .when(self.compact.scanning, |b| b.opacity(0.45))
                        .when(!self.compact.scanning, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.compact_scan(cx)))
                        }),
                    );
                }
                LocalEnvironmentHintKind::LanDiscoveryBlocked { .. } => {
                    header = header.child(
                        self.compact_button(
                            SharedString::from(format!("compact-hint-rescan-{idx}")),
                            l("重新扫描", "Rescan"),
                            p,
                            false,
                        )
                        .h(px(20.))
                        .when(self.compact.scanning, |b| b.opacity(0.45))
                        .when(!self.compact.scanning, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.compact_scan(cx)))
                        }),
                    );
                }
                LocalEnvironmentHintKind::ProtocolAdaptationNeeded { .. }
                | LocalEnvironmentHintKind::NoBridgeableHomeKitDevices { .. } => {}
            }
            body = body.child(
                div()
                    .p(px(9.))
                    .rounded(px(9.))
                    .bg(p.subtle)
                    .border(px(0.7))
                    .border_color(accent.opacity(0.35))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(header)
                    .child(label(hint.detail(), 10.5, p.secondary)),
            );
        }

        body = body
            .child(section(l("问题类型", "Issue Type"), p).child(chips))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(3.))
                            .child(
                                label(l("问题描述", "Description"), 13., p.primary)
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(label(
                                format!("{char_count}/{MAX_FEEDBACK_MESSAGE_CHARS}"),
                                11.,
                                p.secondary,
                            )),
                    )
                    .child(label(guide_hint, 10.5, p.secondary).px(px(2.)))
                    .child(Input::new(&self.feedback_input).h(px(94.)).small()),
            );

        // 3. Optional manual parent code input when no saved baseline exists
        if saved_record.is_none() {
            if show_manual {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(label(l("关联旧诊断码", "Previous Code"), 11., p.secondary))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.feedback_parent_input).small()),
                                )
                                .child(
                                    div()
                                        .id("compact-cancel-manual-code")
                                        .cursor_pointer()
                                        .child(label(l("取消", "Cancel"), 11., p.blue))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let mut s = this.session.borrow_mut();
                                            s.feedback_show_manual_code = false;
                                            s.feedback_manual_code.clear();
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(!manual_valid, |col| {
                            col.child(label(
                                l(
                                    "请输入形如 MJ-XXXX-XXXX 的 8 位诊断码。",
                                    "Enter a valid code formatted as MJ-XXXX-XXXX.",
                                ),
                                10.5,
                                rgb(0xff9f0a).into(),
                            ))
                        }),
                );
            } else {
                body = body.child(
                    div()
                        .id("compact-show-manual-code")
                        .cursor_pointer()
                        .child(label(
                            l(
                                "更新后问题仍在？关联之前的诊断码…",
                                "Issue persists after updating? Link a previous code…",
                            ),
                            11.,
                            p.blue,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.borrow_mut().feedback_show_manual_code = true;
                            cx.notify();
                        })),
                );
            }
        }

        match upload_state {
            crate::diagnostics::UploadState::Sent(receipt) => {
                let code = receipt.code;
                let is_copied = copied_code.as_deref() == Some(code.as_str());
                let copy_target = code.clone();
                body = body.child(
                    group(p)
                        .p(px(11.))
                        .gap(px(5.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .size(px(7.))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .bg(rgb(0x30d158)),
                                        )
                                        .child(label(
                                            l("已发送至诊断后台", "Sent to Diagnostics"),
                                            11.5,
                                            p.secondary,
                                        ))
                                        .child(
                                            label(code, 11.5, p.primary)
                                                .font_family(if cfg!(target_os = "windows") {
                                                    "Consolas"
                                                } else {
                                                    "Menlo"
                                                })
                                                .font_weight(FontWeight::SEMIBOLD),
                                        ),
                                )
                                .child(
                                    self.compact_button(
                                        "copy-feedback-code",
                                        if is_copied {
                                            l("已复制", "Copied")
                                        } else {
                                            l("复制诊断码", "Copy Code")
                                        },
                                        p,
                                        true,
                                    )
                                    .h(px(22.))
                                    .on_click(
                                        move |_, _, cx| {
                                            crate::diagnostics::copy_feedback_code(
                                                copy_target.clone(),
                                                cx,
                                            )
                                        },
                                    ),
                                ),
                        )
                        .when_some(receipt.parent_code, |card, parent| {
                            card.child(label(
                                l(
                                    &format!("已关联原诊断码 {parent}，便于对比更新前后状态。"),
                                    &format!("Linked to previous code {parent} for before/after comparison."),
                                ),
                                10.5,
                                p.secondary,
                            ))
                        })
                        .child(label(
                            l(
                                "本机已记录异常基线，更新后续版本后可回到此处点击「本地复检」验证；如需联系开发者，请在 GitHub Issue 中附上该诊断码。",
                                "A local baseline was saved so you can run Local Check after updating. Include this code in a GitHub Issue if you contact the developer.",
                            ),
                            10.5,
                            p.secondary,
                        )),
                );
            }
            crate::diagnostics::UploadState::Failed(message) => {
                body = body.child(
                    group(p).p(px(10.)).child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(6.))
                            .child(
                                div()
                                    .mt(px(4.))
                                    .size(px(6.))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(rgb(0xff9f0a)),
                            )
                            .child(label(
                                format!("{}{message}", l("发送失败：", "Could not send: ")),
                                11.,
                                p.secondary,
                            )),
                    ),
                );
            }
            crate::diagnostics::UploadState::Idle | crate::diagnostics::UploadState::Sending => {}
        }

        body = body
            .child(
                div()
                    .id("submit-feedback-diagnostics")
                    .w_full()
                    .h(px(32.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .bg(p.blue)
                    .text_color(rgb(0xffffff))
                    .opacity(if can_submit { 1. } else { 0.45 })
                    .when(can_submit, |btn| {
                        btn.cursor_pointer()
                            .hover(move |s| s.bg(p.blue.opacity(0.85)))
                            .on_click(cx.listener(|this, _, _, cx| this.submit_feedback(cx)))
                    })
                    .child(button_label),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(7.))
                    .pt(px(1.))
                    .child(
                        div()
                            .pt(px(1.5))
                            .child(self.compact_icon("lock.shield", 12., p.secondary)),
                    )
                    .child(label(
                        if self.engine.is_demo() {
                            l("演示模式不发送在线反馈。", "Online feedback is disabled in demo mode.")
                        } else {
                            l(
                                "零隐私保护：仅附带公开设备型号与错误状态，不含自定义名称、实时读数、IP、token 或个人信息。",
                                "Zero-privacy report: includes only public device models and error codes—no custom names, live readings, IPs, tokens, or personal info.",
                            )
                        },
                        11.,
                        p.secondary,
                    )),
            );

        body.into_any_element()
    }
    fn compact_segments(
        &self,
        id: &str,
        options: Vec<(String, String)>,
        selected: String,
        width: f32,
        cx: &mut Context<Self>,
        select: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + Clone + 'static,
    ) -> Div {
        let p = Palette::new(cx);
        let mut row = div()
            .w(px(width))
            .h(px(20.))
            .rounded(px(4.))
            .bg(p.icon.opacity(0.7))
            .flex()
            .overflow_hidden();
        let count = options.len();
        for (index, (title, value)) in options.into_iter().enumerate() {
            let on = value == selected;
            let select = select.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id}:{value}")))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .cursor_pointer()
                    // GPUI's overflow clip is rectangular; each end segment
                    // must round its own background to match the outer rail.
                    .when(index == 0, |segment| segment.rounded_l(px(4.)))
                    .when(index + 1 == count, |segment| segment.rounded_r(px(4.)))
                    .bg(if on { p.blue } else { transparent_black() })
                    .text_color(if on { rgb(0xffffff).into() } else { p.primary })
                    .child(title)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        select(this, value.clone(), window, cx)
                    })),
            );
        }
        row
    }
    fn compact_region_picker(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(cx);
        let region = self
            .session
            .borrow()
            .compact
            .region
            .clone()
            .unwrap_or_else(|| "cn".into());
        let name = region_name(&region);
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let measured = bounds.clone();
        let keyboard_bounds = bounds.clone();
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(9.))
            .child(self.compact_icon("server.rack", 24., p.primary))
            .child(label(l("服务器", "Server"), 13., p.primary).flex_1())
            .child(
                div()
                    .relative()
                    .w(px(118.))
                    .h(px(20.))
                    .child(
                        self.compact_menu_button("server-picker", name, p, false)
                            .custom(
                                ButtonCustomVariant::new(cx)
                                    .color(p.icon.opacity(0.7))
                                    .foreground(p.primary)
                                    .border(p.line)
                                    .hover(p.icon.opacity(0.85))
                                    .active(p.icon),
                            )
                            .w_full()
                            .h_full()
                            .on_key_down(cx.listener(
                                move |this, event: &KeyDownEvent, window, cx| {
                                    if ["enter", "space", "down"]
                                        .contains(&event.keystroke.key.as_str())
                                        && !event.keystroke.modifiers.modified()
                                    {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                        this.compact_open_region_menu(
                                            keyboard_bounds.get(),
                                            window,
                                            cx,
                                        );
                                    }
                                },
                            ))
                            .on_key_up(|event, window, cx| {
                                if ["enter", "space", "down"]
                                    .contains(&event.keystroke.key.as_str())
                                {
                                    // Native tracking owns activation; don't synthesize
                                    // another GPUI click when the opening key is released.
                                    window.prevent_default();
                                    cx.stop_propagation();
                                }
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.compact_open_region_menu(bounds.get(), window, cx);
                            })),
                    )
                    .child(
                        canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    ),
            )
    }
    fn compact_open_region_menu(
        &self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let region = self
            .session
            .borrow()
            .compact
            .region
            .clone()
            .unwrap_or_else(|| "cn".into());
        let regions: Vec<String> = cloud::regions().iter().map(|s| (*s).into()).collect();
        let selected = regions.iter().position(|r| *r == region).unwrap_or(0);
        let titles = regions.iter().map(|r| region_name(r)).collect();
        let weak = cx.entity().downgrade();
        native_panel::show_popup_menu(
            window,
            bounds,
            titles,
            selected,
            Palette::new(cx).dark,
            cx,
            move |index, cx| {
                if let Some(region) = regions.get(index) {
                    let _ = weak.update(cx, |this, cx| {
                        this.region = region.clone();
                        this.session.borrow_mut().compact.region = Some(region.clone());
                        cx.notify();
                    });
                }
            },
        );
    }
}
fn region_name(region: &str) -> String {
    match region {
        "cn" => l("中国大陆", "Mainland China"),
        "de" => l("欧洲", "Europe"),
        "us" => l("美国", "United States"),
        "sg" => l("新加坡", "Singapore"),
        "ru" => l("俄罗斯", "Russia"),
        "i2" => l("印度", "India"),
        _ => region.into(),
    }
}
