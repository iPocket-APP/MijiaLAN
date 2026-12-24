use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValidationFailureReason {
    TypeMismatch,
    InvalidBoolean,
    NonFiniteNumber,
    BelowMinimum,
    AboveMaximum,
    UnsupportedFormat,
}

impl ValidationFailureReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TypeMismatch => "typeMismatch",
            Self::InvalidBoolean => "invalidBoolean",
            Self::NonFiniteNumber => "nonFiniteNumber",
            Self::BelowMinimum => "belowMinimum",
            Self::AboveMaximum => "aboveMaximum",
            Self::UnsupportedFormat => "unsupportedFormat",
        }
    }

    pub fn message(self, expected_format: &str, actual_type: &str) -> String {
        let en = crate::localization::english();
        match self {
            Self::TypeMismatch => {
                if en {
                    format!(
                        "The returned data type does not match the specification (received {actual_type}, expected {expected_format})."
                    )
                } else {
                    format!(
                        "设备返回的数据类型与规格不符（收到 {actual_type}，规格为 {expected_format}）"
                    )
                }
            }
            Self::InvalidBoolean => {
                if en {
                    "The returned boolean value does not match the device specification.".into()
                } else {
                    "设备返回的开关状态值不符合规格".into()
                }
            }
            Self::NonFiniteNumber => {
                if en {
                    "The device returned a non-finite number.".into()
                } else {
                    "设备返回的数值无效".into()
                }
            }
            Self::BelowMinimum => {
                if en {
                    "The returned value is below the specification minimum.".into()
                } else {
                    "设备返回的数值低于规格下限".into()
                }
            }
            Self::AboveMaximum => {
                if en {
                    "The returned value is above the specification maximum.".into()
                } else {
                    "设备返回的数值高于规格上限".into()
                }
            }
            Self::UnsupportedFormat => {
                if en {
                    format!("Unsupported property data format ({expected_format}).")
                } else {
                    format!("暂不支持此属性的数据格式（{expected_format}）")
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Choice {
    pub value: Value,
    pub description: String,
    pub description_en: String,
}
impl Choice {
    pub fn label(&self, english: bool) -> &str {
        if english {
            return &self.description_en;
        }
        match self.description.to_ascii_lowercase().as_str() {
            "auto" => "自动",
            "cool" => "制冷",
            "dry" => "除湿",
            "heat" => "制热",
            "fan" => "送风",
            "low" => "低",
            "medium" => "中",
            "high" => "高",
            "off" => "关闭",
            "on" => "开启",
            "pause" => "暂停",
            "paused" => "已暂停",
            "error" | "fault" => "故障",
            "idle" => "待机",
            _ => &self.description,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Property {
    pub siid: u32,
    pub piid: u32,
    pub service: String,
    pub name: String,
    pub description: String,
    pub description_en: String,
    pub format: String,
    pub readable: bool,
    pub writable: bool,
    pub unit: String,
    pub range: Option<[f64; 3]>,
    pub choices: Vec<Choice>,
    #[serde(default)]
    pub title: Option<crate::naming::Name>,
    #[serde(default)]
    pub vendor_defined: bool,
}

impl Property {
    pub fn key(&self) -> String {
        format!("{}.{}", self.siid, self.piid)
    }
    pub fn label(&self) -> &str {
        if let Some(title) = &self.title {
            return title.get(crate::localization::english());
        }
        Self::label_for(
            &self.service,
            &self.name,
            &self.description,
            &self.description_en,
            crate::localization::english(),
        )
    }
    /// Locale-independent English technical label for privacy-minimized diagnostic uploads.
    pub fn english_label(&self) -> &str {
        if let Some(title) = &self.title {
            let label = title.get(true);
            if !label.is_empty() {
                return label;
            }
        }
        let label = Self::label_for(
            &self.service,
            &self.name,
            &self.description,
            &self.description_en,
            true,
        );
        if label.is_empty() { "Property" } else { label }
    }
    pub(crate) fn label_for<'a>(
        service: &str,
        name: &str,
        description: &'a str,
        description_en: &'a str,
        english: bool,
    ) -> &'a str {
        if name == "on" && service == "indicator-light" {
            return if english {
                "Indicator light"
            } else {
                "指示灯"
            };
        }
        if english {
            return match name {
                "on" => "Power",
                "brightness" => "Brightness",
                "color-temperature" => "Color Temperature",
                "speed-level" => "Fan speed",
                "fan-level" => "Fan level",
                "temperature" => "Temperature",
                "pm2.5-density" => "PM2.5",
                "relative-humidity" => "Humidity",
                "target-temperature" => "Target temperature",
                "physical-controls-locked" => "Child lock",
                "filter-life-level" => "Filter life",
                "filter-left-time" => "Filter remaining time",
                _ => description_en,
            };
        }
        match name {
            "on" => "电源",
            "brightness" => "亮度",
            "color-temperature" => "色温",
            "mode" => "模式",
            "fan-level" => "风速档位",
            "speed-level" => "风速",
            "horizontal-swing" => "左右摆风",
            "vertical-swing" => "上下摆风",
            "temperature" => "温度",
            "relative-humidity" => "湿度",
            "pm2.5-density" => "PM2.5",
            "target-temperature" => "设定温度",
            "fault" => "故障码",
            "status" => "状态",
            "physical-controls-locked" => "童锁",
            "indicator-light" => "指示灯",
            "filter-life-level" => "滤芯寿命",
            "filter-left-time" => "滤芯剩余时间",
            "air-quality" => "空气质量",
            _ => description,
        }
    }
    pub fn validate(&self, value: &Value) -> Result<()> {
        if !self.writable {
            return Err(Error::Validation("该属性未开放安全写入".into()));
        }
        if self.format == "bool" {
            return if value.is_boolean() {
                Ok(())
            } else {
                Err(Error::Validation("需要布尔值".into()))
            };
        }
        if self.format == "string" && !value.is_string() {
            return Err(Error::Validation("需要字符串".into()));
        }
        if self.format != "string" {
            let n = value
                .as_f64()
                .filter(|n| n.is_finite())
                .ok_or_else(|| Error::Validation("需要有效数值".into()))?;
            let limits = match self.format.as_str() {
                "uint8" => Some((0., 255.)),
                "uint16" => Some((0., 65535.)),
                "uint32" => Some((0., u32::MAX as f64)),
                "int8" => Some((-128., 127.)),
                "int16" => Some((-32768., 32767.)),
                "int32" | "int" => Some((i32::MIN as f64, i32::MAX as f64)),
                "uint64" | "int64" => Some((
                    if self.format == "uint64" {
                        0.
                    } else {
                        i64::MIN as f64
                    },
                    9223372036854774784.,
                )),
                "float" => None,
                _ => return Err(Error::Validation("不支持的数值格式".into())),
            };
            if let Some((lo, hi)) = limits
                && (n.fract() != 0. || n < lo || n > hi)
            {
                return Err(Error::Validation("数值超出属性格式范围".into()));
            }
        }
        if !self.choices.is_empty() {
            return if self.choices.iter().any(|c| &c.value == value) {
                Ok(())
            } else {
                Err(Error::Validation("不在设备允许的选项内".into()))
            };
        }
        if let Some([min, max, step]) = self.range {
            let number = value
                .as_f64()
                .ok_or_else(|| Error::Validation("需要数值".into()))?;
            let units = (number - min) / step;
            if !number.is_finite()
                || !min.is_finite()
                || !max.is_finite()
                || min > max
                || !step.is_finite()
                || step <= 0.
                || !units.is_finite()
                || number < min
                || number > max
                || (units - units.round()).abs() > 1e-6
            {
                return Err(Error::Validation("数值超出范围或不符合步长".into()));
            }
            if self.format != "float" && (number.fract().abs() > 1e-6) {
                return Err(Error::Validation("该属性只接受整数".into()));
            }
            return Ok(());
        }
        Err(Error::Validation("参数定义不完整，暂不写入".into()))
    }
    pub fn display(&self, value: &Value) -> String {
        if let Some(choice) = self.choices.iter().find(|c| c.value == *value) {
            return choice.label(crate::localization::english()).into();
        }
        if let Some(on) = value.as_bool() {
            return crate::localization::text(if on { "开启" } else { "关闭" });
        }
        let text = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string());
        let unit = match self.unit.as_str() {
            "percentage" => "%",
            "celsius" => " °C",
            "kelvin" => " K",
            "micrograms-per-cubic-meter" | "μg/m3" => " µg/m³",
            "none" => "",
            other => other,
        };
        format!("{text}{unit}")
    }
    /// Timers, wake-up / sleep-aid durations, brightness and fan speeds often report `0` on the wire
    /// while disabled or powered off even when the vendor spec declares a write range starting at `1` or `20`.
    fn allows_zero_when_inactive(&self) -> bool {
        if !self.choices.is_empty() {
            return false;
        }
        if matches!(self.unit.as_str(), "kelvin" | "celsius")
            || self.name.contains("temperature")
            || self.name.ends_with("-ct")
        {
            return false;
        }
        if matches!(
            self.unit.as_str(),
            "minutes" | "seconds" | "hours" | "days" | "percentage"
        ) {
            return true;
        }
        let lower = self.name.to_ascii_lowercase();
        [
            "time",
            "delay",
            "duration",
            "minute",
            "countdown",
            "bright",
            "speed",
            "level",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
    }

    pub fn validate_reading(
        &self,
        value: &Value,
    ) -> std::result::Result<(), ValidationFailureReason> {
        if self.format == "bool" {
            if value.is_boolean() {
                return Ok(());
            }
            if let Some(n) = value.as_f64() {
                return if n == 0.0 || n == 1.0 {
                    Ok(())
                } else {
                    Err(ValidationFailureReason::InvalidBoolean)
                };
            }
            return Err(ValidationFailureReason::TypeMismatch);
        }
        if self.is_numeric() {
            let Some(n) = value.as_f64() else {
                return Err(ValidationFailureReason::TypeMismatch);
            };
            if !n.is_finite() {
                return Err(ValidationFailureReason::NonFiniteNumber);
            }
            if let Some([min, max, _]) = self.range {
                if n < min {
                    if n == 0.0 && min > 0.0 && self.allows_zero_when_inactive() {
                        return Ok(());
                    }
                    return Err(ValidationFailureReason::BelowMinimum);
                }
                if n > max {
                    return Err(ValidationFailureReason::AboveMaximum);
                }
            }
            return Ok(());
        }
        if self.format == "string" {
            return if value.is_string() {
                Ok(())
            } else {
                Err(ValidationFailureReason::TypeMismatch)
            };
        }
        Err(ValidationFailureReason::UnsupportedFormat)
    }

    pub fn is_numeric(&self) -> bool {
        matches!(
            self.format.as_str(),
            "uint8"
                | "uint16"
                | "uint32"
                | "uint64"
                | "int8"
                | "int16"
                | "int32"
                | "int64"
                | "int"
                | "float"
        )
    }
    pub fn display_unit(&self, english: bool) -> String {
        match self.unit.as_str() {
            "percentage" | "%" => "%".into(),
            "celsius" | "°C" | "℃" => "℃".into(),
            "kelvin" | "K" => "K".into(),
            "micrograms-per-cubic-meter" | "μg/m3" | "ug/m3" | "µg/m³" => " µg/m³".into(),
            "days" | "day" => if english { " d" } else { " 天" }.into(),
            "hours" | "hour" => if english { " h" } else { " 小时" }.into(),
            "minutes" | "minute" => if english { " min" } else { " 分钟" }.into(),
            "seconds" | "second" => if english { " s" } else { " 秒" }.into(),
            "none" | "" => String::new(),
            other if other.starts_with(' ') => other.into(),
            other => format!(" {other}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PurifierMetric {
    pub value: Option<f64>,
    pub unit: String,
}

impl PurifierMetric {
    pub fn number(&self) -> Option<String> {
        self.value.map(format_metric_number)
    }

    pub fn formatted(&self) -> Option<String> {
        self.number().map(|number| format!("{number}{}", self.unit))
    }
}

fn format_metric_number(value: f64) -> String {
    if value.fract().abs() < 0.001 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PurifierReadings {
    pub particulate: Option<PurifierMetric>,
    pub temperature: Option<PurifierMetric>,
    pub humidity: Option<PurifierMetric>,
    pub filter_life: Option<PurifierMetric>,
    pub filter_time: Option<PurifierMetric>,
}

impl PurifierReadings {
    pub fn from_state(state: &crate::DeviceState) -> Option<Self> {
        Self::from_state_for_locale(state, crate::localization::english())
    }

    pub fn from_state_for_locale(state: &crate::DeviceState, english: bool) -> Option<Self> {
        if !state.online || !matches!(state.spec.kind.as_str(), "air-purifier" | "air-fresh") {
            return None;
        }
        let metric = |service: &str, name: &str| -> Option<PurifierMetric> {
            let property =
                state.spec.properties.iter().find(|p| {
                    p.service == service && p.name == name && p.readable && p.is_numeric()
                })?;
            let key = property.key();
            let value = if state.errors.contains_key(&key) {
                None
            } else {
                state
                    .values
                    .get(&key)
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite())
            };
            Some(PurifierMetric {
                value,
                unit: property.display_unit(english),
            })
        };
        let readings = Self {
            particulate: metric("environment", "pm2.5-density"),
            temperature: metric("environment", "temperature"),
            humidity: metric("environment", "relative-humidity"),
            filter_life: metric("filter", "filter-life-level"),
            filter_time: metric("filter", "filter-left-time"),
        };
        (readings.has_environment() || readings.has_filter()).then_some(readings)
    }

    pub fn has_environment(&self) -> bool {
        self.particulate.is_some() || self.temperature.is_some() || self.humidity.is_some()
    }

    pub fn has_filter(&self) -> bool {
        self.filter_life.is_some() || self.filter_time.is_some()
    }

    pub fn filter_text(&self) -> Option<String> {
        let parts: Vec<_> = [
            self.filter_life
                .as_ref()
                .and_then(PurifierMetric::formatted),
            self.filter_time
                .as_ref()
                .and_then(PurifierMetric::formatted),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Specification {
    pub kind: String,
    #[serde(default)]
    pub spec_type: String,
    #[serde(default)]
    pub has_gatt_access: bool,
    #[serde(default)]
    pub is_bluetooth_gatt_only: bool,
    pub properties: Vec<Property>,
    #[serde(default)]
    pub actions: Vec<Action>,
    #[serde(default)]
    pub compatibility: Vec<crate::compatibility::Capability>,
}

impl Specification {
    /// True once a MIoT specification document has been parsed for this device.
    pub fn is_loaded(&self) -> bool {
        !self.kind.is_empty()
            || !self.spec_type.is_empty()
            || !self.properties.is_empty()
            || !self.actions.is_empty()
            || !self.compatibility.is_empty()
    }

    /// True when a loaded specification declares no properties or actions outside metadata services
    /// (`device-information`, etc.), such as a pure Bluetooth pass-through gateway (`cgllc.gateway.s1`).
    pub fn has_empty_capability_spec(&self) -> bool {
        self.is_loaded()
            && self.properties.is_empty()
            && self.actions.is_empty()
            && self.compatibility.is_empty()
    }

    /// True when a loaded specification currently exposes neither controllable actions/properties
    /// nor readable properties (either empty spec or unadapted features).
    pub fn has_no_usable_capabilities(&self) -> bool {
        self.is_loaded()
            && !self.properties.iter().any(|p| p.readable || p.writable)
            && self.actions.is_empty()
    }

    /// True when a `gateway` device declares no properties or actions outside metadata services.
    pub fn is_passive_gateway(&self) -> bool {
        self.kind == "gateway" && self.has_empty_capability_spec()
    }

    /// Zero-privacy classification of how the MIoT specification declares property transport access.
    pub fn diagnostic_spec_access(&self, model: &str) -> &'static str {
        if crate::legacy::Profile::for_model(model).is_some() {
            return "legacyMiio";
        }
        if self.is_bluetooth_gatt_only {
            return "gattOnly";
        }
        if self.has_gatt_access {
            "miotAndGatt"
        } else {
            "miot"
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Action {
    pub siid: u32,
    pub aiid: u32,
    #[serde(default)]
    pub service: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub description_en: String,
    pub inputs: Vec<Property>,
    #[serde(default)]
    pub title: Option<crate::naming::Name>,
    #[serde(default)]
    pub vendor_defined: bool,
}

impl Action {
    pub fn label(&self) -> &str {
        self.label_for(crate::localization::english())
    }
    pub fn label_for(&self, english: bool) -> &str {
        if let Some(title) = &self.title {
            return title.get(english);
        }
        action_label(&self.name, english).unwrap_or_else(|| {
            if english && !self.description_en.is_empty() {
                &self.description_en
            } else {
                &self.description
            }
        })
    }
}

pub(crate) fn action_label(name: &str, english: bool) -> Option<&'static str> {
    let (zh, en) = match name {
        "start-cook" => ("开始烹饪", "Start Cooking"),
        "cancel-cooking" => ("停止烹饪", "Stop Cooking"),
        "pause" => ("暂停", "Pause"),
        "resume-cook" => ("继续", "Resume"),
        "start-sweep" => ("开始清扫", "Start Cleaning"),
        "start-only-sweep" => ("仅扫地", "Vacuum Only"),
        "start-mop" => ("仅拖地", "Mop Only"),
        "start-sweep-mop" => ("扫拖", "Vacuum and Mop"),
        "stop-sweeping" => ("停止清扫", "Stop Cleaning"),
        "pause-sweeping" => ("暂停清扫", "Pause Cleaning"),
        "start-charge" => ("回充", "Return to Dock"),
        _ => return None,
    };
    Some(if english { en } else { zh })
}

pub(crate) fn urn_name(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .split(':')
        .nth(3)
        .unwrap_or_default()
        .into()
}

impl Specification {
    pub fn primary_power(&self) -> Option<&Property> {
        self.properties
            .iter()
            .find(|p| p.service == self.kind && p.name == "on")
            .or_else(|| {
                (self.kind == "outlet")
                    .then(|| {
                        self.properties
                            .iter()
                            .find(|p| p.service == "switch" && p.name == "on")
                    })
                    .flatten()
            })
    }
    pub fn parse(text: &str) -> Result<Self> {
        let document: Value =
            serde_json::from_str(text).map_err(|_| Error::Spec("无法解析设备规格".into()))?;
        let mut properties = Vec::new();
        let mut actions = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut readable_non_info_count = 0usize;
        let mut readable_gatt_count = 0usize;
        let mut has_gatt_access = false;
        const UNVERIFIED_READONLY_NAMES: &[&str] = &[
            "swing-updown-manual",
            "swing-lr-manual",
            "start-left",
            "start-right",
            "start-up",
            "start-down",
            "recipe-id",
            "recipe-name",
            "recipe-sync",
            "data-value",
            "enable-time-period",
        ];
        for service in document["services"].as_array().into_iter().flatten() {
            let service_name = urn_name(&service["type"]);
            if ["device-information", "device-diagnosis", "device-config"]
                .contains(&service_name.as_str())
            {
                continue;
            }
            let Some(siid) = service["iid"].as_u64().filter(|id| *id <= u32::MAX as u64) else {
                continue;
            };
            for raw in service["properties"].as_array().into_iter().flatten() {
                let Some(piid) = raw["iid"].as_u64().filter(|id| *id <= u32::MAX as u64) else {
                    continue;
                };
                if !seen.insert((false, siid, piid)) {
                    continue;
                }
                let name = urn_name(&raw["type"]);
                let format = raw["format"].as_str().unwrap_or_default().to_string();
                let access: Vec<_> = raw["access"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let gatt_non_empty = raw["gatt-access"]
                    .as_array()
                    .is_some_and(|list| !list.is_empty());
                if gatt_non_empty {
                    has_gatt_access = true;
                }
                if access.contains(&"read") {
                    readable_non_info_count += 1;
                    if gatt_non_empty {
                        readable_gatt_count += 1;
                    }
                }
                let range = raw["value-range"].as_array().and_then(|r| {
                    if r.len() != 3 {
                        return None;
                    }
                    let range = [r[0].as_f64()?, r[1].as_f64()?, r[2].as_f64()?];
                    (range.iter().all(|n| n.is_finite())
                        && range[0] <= range[1]
                        && (range[1] - range[0]).is_finite()
                        && range[2] > 0.)
                        .then_some(range)
                });
                let mut choices: Vec<_> = raw["value-list"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| {
                        let value = c.get("value")?.clone();
                        let value_fallback = value.to_string();
                        let desc_en = c["description"]
                            .as_str()
                            .and_then(crate::naming::first_line)
                            .unwrap_or_else(|| value_fallback.clone());
                        let desc_zh = c["comment"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| desc_en.clone());
                        Some(Choice {
                            value,
                            description_en: desc_en,
                            description: desc_zh,
                        })
                    })
                    .collect();
                let shortened: Vec<_> = choices
                    .iter()
                    .map(|c| crate::naming::comment(&c.description))
                    .collect();
                for (i, choice) in choices.iter_mut().enumerate() {
                    choice.description = if let Some(name) = &shortened[i]
                        && shortened.iter().filter(|n| *n == &shortened[i]).count() == 1
                    {
                        name.clone()
                    } else {
                        crate::naming::first_line(&choice.description)
                            .unwrap_or_else(|| choice.description_en.clone())
                    };
                    choice.description_en = crate::naming::first_line(&choice.description_en)
                        .unwrap_or_else(|| choice.value.to_string());
                }
                let writable = access.contains(&"write")
                    && (format == "bool" || !choices.is_empty() || range.is_some())
                    && !name.is_empty()
                    && !UNVERIFIED_READONLY_NAMES.contains(&name.as_str());
                let clean_desc_en = raw["description"]
                    .as_str()
                    .and_then(crate::naming::first_line)
                    .unwrap_or_else(|| {
                        if name.is_empty() {
                            "Property".into()
                        } else {
                            name.clone()
                        }
                    });
                let clean_desc_zh = raw["comment"]
                    .as_str()
                    .and_then(crate::naming::first_line)
                    .unwrap_or_else(|| clean_desc_en.clone());
                properties.push(Property {
                    siid: siid as u32,
                    piid: piid as u32,
                    service: service_name.clone(),
                    name,
                    description_en: clean_desc_en,
                    description: clean_desc_zh,
                    format,
                    readable: access.contains(&"read"),
                    writable,
                    unit: raw["unit"].as_str().unwrap_or_default().into(),
                    range,
                    choices,
                    title: None,
                    vendor_defined: !raw["type"]
                        .as_str()
                        .unwrap_or_default()
                        .starts_with("urn:miot-spec-v2:"),
                });
            }
            for action in service["actions"].as_array().into_iter().flatten() {
                let name = urn_name(&action["type"]);
                let Some(input_ids) = action["in"].as_array() else {
                    continue;
                };
                let kitchen = service_name == urn_name(&document["type"])
                    && ["start-cook", "cancel-cooking", "pause", "resume-cook"]
                        .contains(&name.as_str());
                let vacuum = urn_name(&document["type"]) == "vacuum"
                    && crate::vacuum::supports_action(&service_name, &name)
                    && input_ids.is_empty();
                if !kitchen && !vacuum {
                    continue;
                }
                if name.is_empty()
                    || ["reset", "factory", "calibrate", "diagnosis"]
                        .iter()
                        .any(|s| name.contains(s))
                {
                    continue;
                }
                let Some(aiid) = action["iid"].as_u64().filter(|id| *id <= u32::MAX as u64) else {
                    continue;
                };
                if !seen.insert((true, siid, aiid)) {
                    continue;
                }
                let mut inputs = Vec::new();
                let mut supported = true;
                for id in input_ids {
                    let Some(mut input) = properties
                        .iter()
                        .find(|p| p.siid == siid as u32 && Some(p.piid as u64) == id.as_u64())
                        .cloned()
                    else {
                        supported = false;
                        break;
                    };
                    input.writable = input.format == "bool"
                        || input.range.is_some()
                        || !input.choices.is_empty();
                    supported &= input.writable;
                    inputs.push(input);
                }
                if supported {
                    let action_desc_en = action["description"]
                        .as_str()
                        .and_then(crate::naming::first_line)
                        .unwrap_or_else(|| name.clone());
                    let action_desc_zh = action["comment"]
                        .as_str()
                        .and_then(crate::naming::first_line)
                        .unwrap_or_else(|| action_desc_en.clone());
                    actions.push(Action {
                        siid: siid as u32,
                        aiid: aiid as u32,
                        service: service_name.clone(),
                        name,
                        description: action_desc_zh,
                        description_en: action_desc_en,
                        inputs,
                        title: None,
                        vendor_defined: !action["type"]
                            .as_str()
                            .unwrap_or_default()
                            .starts_with("urn:miot-spec-v2:"),
                    });
                }
            }
        }
        let is_bluetooth_gatt_only =
            readable_non_info_count > 0 && readable_gatt_count == readable_non_info_count;
        let mut spec = Self {
            kind: urn_name(&document["type"]),
            spec_type: document["type"].as_str().unwrap_or_default().to_owned(),
            has_gatt_access,
            is_bluetooth_gatt_only,
            properties,
            actions,
            compatibility: Vec::new(),
        };
        crate::naming::apply(&mut spec, &document, false);
        Ok(spec)
    }

    /// Attach support explanations only after applying the model's LAN adapter.
    pub fn for_model(model: &str, text: &str) -> Result<Self> {
        let mut spec = Self::parse(text)?;
        let legacy = crate::legacy::Profile::for_model(model);
        if let Some(profile) = &legacy {
            profile.adapt_spec(&mut spec);
        }
        spec.compatibility = crate::compatibility::inspect(text, &spec, legacy.as_ref())?;
        let document: Value =
            serde_json::from_str(text).map_err(|_| Error::Spec("无法解析设备规格".into()))?;
        crate::naming::apply(&mut spec, &document, Self::bundled(model).is_some());
        Ok(spec)
    }

    pub fn bundled(model: &str) -> Option<&'static str> {
        match model {
            "chuangmi.plug.m3" => Some(include_str!(
                "../../../resources/specs/chuangmi.plug.m3.json"
            )),
            "cuco.plug.v3" => Some(include_str!("../../../resources/specs/cuco.plug.v3.json")),
            "zhimi.airpurifier.rma1" => Some(include_str!(
                "../../../resources/specs/zhimi.airpurifier.rma1.json"
            )),
            "yeelink.light.lamp4" => Some(include_str!(
                "../../../resources/specs/yeelink.light.lamp4.json"
            )),
            "lumi.acpartner.mcn02" => Some(include_str!(
                "../../../resources/specs/lumi.acpartner.mcn02.json"
            )),
            "dmaker.fan.p28" => Some(include_str!("../../../resources/specs/dmaker.fan.p28.json")),
            "chunmi.juicer.a1" => Some(include_str!(
                "../../../resources/specs/chunmi.juicer.a1.json"
            )),
            "chunmi.health_pot.a1" => Some(include_str!(
                "../../../resources/specs/chunmi.health_pot.a1.json"
            )),
            "careli.fryer.maf07c" => Some(include_str!(
                "../../../resources/specs/careli.fryer.maf07c.json"
            )),
            "chunmi.cooker.cmwy3" => Some(include_str!(
                "../../../resources/specs/chunmi.cooker.cmwy3.json"
            )),
            _ => None,
        }
    }
}

fn resolve_model_type(http: &reqwest::blocking::Client, model: &str) -> Result<String> {
    static TYPE_INDEX: OnceLock<Mutex<Option<BTreeMap<String, String>>>> = OnceLock::new();
    let index_mutex = TYPE_INDEX.get_or_init(|| Mutex::new(None));
    let mut cached = index_mutex.lock().unwrap();
    if cached.is_none() {
        let instances: Value = http
            .get("https://miot-spec.org/miot-spec-v2/instances?status=all")
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.json())
            .map_err(|e| Error::Spec(e.to_string()))?;
        let mut best: BTreeMap<String, (u64, String)> = BTreeMap::new();
        for item in instances["instances"].as_array().into_iter().flatten() {
            let (Some(item_model), Some(item_type)) =
                (item["model"].as_str(), item["type"].as_str())
            else {
                continue;
            };
            let version = item["version"].as_u64().unwrap_or(0);
            match best.get(item_model) {
                Some((prev, _)) if *prev >= version => {}
                _ => {
                    best.insert(item_model.to_owned(), (version, item_type.to_owned()));
                }
            }
        }
        if !best.is_empty() {
            *cached = Some(best.into_iter().map(|(m, (_, t))| (m, t)).collect());
        }
    }
    cached
        .as_ref()
        .and_then(|map| map.get(model).cloned())
        .ok_or_else(|| Error::Spec(format!("{model} 暂无 MIoT 规格")))
}

pub fn fetch(model: &str) -> Result<String> {
    let http = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| Error::Spec(e.to_string()))?;
    let kind = resolve_model_type(&http, model)?;
    let text = http
        .get("https://miot-spec.org/miot-spec-v2/instance")
        .query(&[("type", kind.as_str())])
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .map_err(|e| Error::Spec(e.to_string()))?;
    let document: Value =
        serde_json::from_str(&text).map_err(|_| Error::Spec("无法解析设备规格".into()))?;
    if document["type"].as_str() != Some(kind.as_str()) {
        return Err(Error::Spec("下载的设备规格类型不匹配".into()));
    }
    Specification::parse(&text)?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Device, DeviceState};
    use serde_json::json;
    use std::net::Ipv4Addr;

    fn purifier_state() -> DeviceState {
        let model = "zhimi.airpurifier.rma1";
        let text = Specification::bundled(model).unwrap();
        let spec = Specification::for_model(model, text).unwrap();
        DeviceState {
            device: Device {
                did: "purifier".into(),
                name: "Purifier".into(),
                model: model.into(),
                host: Ipv4Addr::new(192, 0, 2, 2),
                room: "Bedroom".into(),
                port: crate::packet::PORT,
                bridged: true,
            },
            spec,
            values: BTreeMap::new(),
            errors: BTreeMap::new(),
            online: true,
            error: None,
            revision: 1,
        }
    }

    #[test]
    fn purifier_readings_appear_on_standby_and_while_running() {
        for on in [false, true] {
            let mut state = purifier_state();
            state.values.extend([
                ("2.1".into(), json!(on)),
                ("3.4".into(), json!(0)),
                ("3.7".into(), json!(23.4)),
                ("3.1".into(), json!(52)),
                ("4.1".into(), json!(76)),
                ("4.4".into(), json!(137)),
                ("4.3".into(), json!(44)),
            ]);
            let en = PurifierReadings::from_state_for_locale(&state, true).unwrap();
            assert_eq!(
                en.particulate.as_ref().unwrap().formatted().as_deref(),
                Some("0 µg/m³")
            );
            assert_eq!(en.temperature.as_ref().unwrap().value, Some(23.4));
            assert_eq!(en.temperature.as_ref().unwrap().unit, "℃");
            assert_eq!(
                en.humidity.as_ref().unwrap().formatted().as_deref(),
                Some("52%")
            );
            assert_eq!(en.filter_text().as_deref(), Some("76% · 137 d"));

            let zh = PurifierReadings::from_state_for_locale(&state, false).unwrap();
            assert_eq!(zh.filter_text().as_deref(), Some("76% · 137 天"));
        }
    }

    #[test]
    fn failed_or_offline_purifier_readings_never_show_stale_values() {
        let mut state = purifier_state();
        state.values.extend([
            ("3.4".into(), json!(12)),
            ("4.1".into(), json!(76)),
            ("4.4".into(), json!(0)),
        ]);
        state.errors.insert("3.4".into(), "设备返回 -4003".into());
        state.errors.insert("4.1".into(), "read failed".into());

        let en = PurifierReadings::from_state_for_locale(&state, true).unwrap();
        assert_eq!(en.particulate.as_ref().unwrap().value, None);
        assert_eq!(en.temperature.as_ref().unwrap().value, None);
        assert_eq!(en.filter_life.as_ref().unwrap().value, None);
        assert_eq!(en.filter_text().as_deref(), Some("0 d"));

        state.online = false;
        assert!(PurifierReadings::from_state_for_locale(&state, true).is_none());
    }
}
