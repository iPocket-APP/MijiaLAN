//! Xiaomi QR import and optional, encrypted session reuse.
use crate::{
    Device, Engine, Error, Result, Token,
    store::{DeviceMeta, SkippedDeviceRecord},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use rand::RngCore;
use reqwest::{Url, blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::{
    net::Ipv4Addr,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{runtime, time};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

const LOGIN_KEY: &str = "xiaomi:remembered_login";

#[derive(Clone)]
pub struct Ticket {
    pub login_url: String,
    pub poll_url: String,
    pub timeout: Duration,
    pub renewing_login: bool,
}

#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct Session {
    user_id: String,
    ssecurity: String,
    service_token: String,
    region: String,
}

pub fn regions() -> &'static [&'static str] {
    &["cn", "de", "us", "sg", "ru", "i2"]
}
fn http() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(16))
        .redirect(Policy::none())
        .build()
        .map_err(|_| Error::Response("无法初始化登录网络服务".into()))
}
fn account_url(text: &str) -> Result<Url> {
    let url = Url::parse(text).map_err(|_| Error::Response("无效的小米登录地址".into()))?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https"
        || !(host == "xiaomi.com"
            || host.ends_with(".xiaomi.com")
            || host == "mi.com"
            || host.ends_with(".mi.com"))
    {
        return Err(Error::Response("登录服务返回了不受信任的地址".into()));
    }
    Ok(url)
}
pub fn parse_account_json(text: &str) -> Result<Value> {
    serde_json::from_str(
        text.trim()
            .strip_prefix("&&&START&&&")
            .unwrap_or(text.trim()),
    )
    .map_err(|_| Error::Response("小米账号服务返回了无效数据".into()))
}
pub fn start() -> Result<Ticket> {
    let response = http()?
        .get("https://account.xiaomi.com/longPolling/loginUrl")
        .query(&[
            ("_qrsize", "480".to_string()),
            ("qs", "%3Fsid%3Dxiaomiio%26_json%3Dtrue".into()),
            ("callback", "https://sts.api.io.mi.com/sts".into()),
            ("_hasLogo", "false".into()),
            ("sid", "xiaomiio".into()),
            ("serviceParam", String::new()),
            ("_locale", "zh_CN".into()),
            (
                "_dc",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .to_string(),
            ),
        ])
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| Error::Response(format!("无法获取小米登录二维码：{}", e.without_url())))?;
    let body = response
        .text()
        .map_err(|_| Error::Response("无法读取二维码响应".into()))?;
    let value = parse_account_json(&body)?;
    let login_url = value["loginUrl"]
        .as_str()
        .ok_or_else(|| Error::Response("二维码响应缺少登录地址".into()))?
        .to_string();
    let poll_url = value["lp"]
        .as_str()
        .ok_or_else(|| Error::Response("二维码响应缺少轮询地址".into()))?
        .to_string();
    account_url(&poll_url)?;
    Ok(Ticket {
        login_url,
        poll_url,
        timeout: Duration::from_secs(value["timeout"].as_u64().unwrap_or(300).clamp(1, 600)),
        renewing_login: false,
    })
}
pub fn wait(ticket: &Ticket, region: &str, cancelled: &AtomicBool) -> Result<Session> {
    if !regions().contains(&region) {
        return Err(Error::Validation("未知服务器地区".into()));
    }
    let poll_url = account_url(&ticket.poll_url)?;
    let runtime = runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Error::Response("无法初始化扫码轮询".into()))?;
    let scan = runtime.block_on(async {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .redirect(Policy::none())
            .build()
            .map_err(|_| Error::Response("无法初始化登录网络服务".into()))?;
        wait_for_scan(&client, poll_url, ticket.timeout, cancelled).await
    })?;
    drop(runtime);

    let http = http()?;
    let mut url = scan.location;
    for _ in 0..5 {
        if cancelled.load(Ordering::Relaxed) {
            return Err(Error::Validation("扫码导入已取消".into()));
        }
        let response = http
            .get(url.clone())
            .send()
            .map_err(|_| Error::Response("已收到扫码确认，但无法交换登录凭据".into()))?;
        for cookie in response.headers().get_all(reqwest::header::SET_COOKIE) {
            if let Ok(cookie) = cookie.to_str()
                && let Some(token) = cookie
                    .split(';')
                    .next()
                    .and_then(|c| c.trim().strip_prefix("serviceToken="))
                && !token.is_empty()
            {
                return Ok(Session {
                    user_id: scan.user_id,
                    ssecurity: scan.ssecurity,
                    service_token: token.into(),
                    region: region.into(),
                });
            }
        }
        if !response.status().is_redirection() {
            break;
        }
        let next = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Error::Response("登录跳转缺少地址".into()))?;
        url = account_url(
            url.join(next)
                .map_err(|_| Error::Response("登录跳转地址无效".into()))?
                .as_str(),
        )?;
    }
    Err(Error::Response(
        "已收到扫码确认，但未取得服务凭据，请重新扫码".into(),
    ))
}

struct ScanResult {
    user_id: String,
    ssecurity: String,
    location: Url,
}

async fn wait_for_scan(
    client: &reqwest::Client,
    url: Url,
    lifetime: Duration,
    cancelled: &AtomicBool,
) -> Result<ScanResult> {
    tokio::select! {
        biased;
        _ = async {
            while !cancelled.load(Ordering::Relaxed) {
                time::sleep(Duration::from_millis(100)).await;
            }
        } => Err(Error::Validation("扫码导入已取消".into())),
        result = poll_scan(client, url, time::Instant::now() + lifetime) => result,
    }
}

async fn poll_scan(
    client: &reqwest::Client,
    url: Url,
    deadline: time::Instant,
) -> Result<ScanResult> {
    let mut last_failure = None;
    while time::Instant::now() < deadline {
        // The account service may leave this request pending until the user confirms.
        let response = time::timeout_at(deadline, async {
            let response = client.get(url.clone()).send().await?;
            let status = response.status();
            let body = if status.is_success() {
                Some(response.text().await?)
            } else {
                None
            };
            Ok::<_, reqwest::Error>((status, body))
        })
        .await;
        last_failure = Some(match response {
            Err(_) => break,
            Ok(Err(_)) => "无法连接或读取小米扫码服务，请检查网络后重新获取二维码".into(),
            Ok(Ok((status, None))) => format!("小米扫码轮询返回 HTTP {}", status.as_u16()),
            Ok(Ok((_, Some(body)))) => {
                let value = parse_account_json(&body)?;
                if let (Some(user), Some(security), Some(location)) = (
                    value.get("userId"),
                    value["ssecurity"].as_str(),
                    value["location"].as_str(),
                ) {
                    return Ok(ScanResult {
                        user_id: user
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| user.to_string()),
                        ssecurity: security.into(),
                        location: account_url(location)?,
                    });
                }
                match value["code"].as_i64() {
                    Some(code) if code != 0 => {
                        format!("小米扫码服务返回错误 {code}，请重新获取二维码")
                    }
                    _ => "小米扫码服务未返回确认信息，请重新获取二维码".into(),
                }
            }
        });
        time::sleep_until(deadline.min(time::Instant::now() + Duration::from_secs(1))).await;
    }
    match last_failure {
        Some(message) => Err(Error::Response(message)),
        None => Err(Error::Validation("二维码已过期，请重新获取".into())),
    }
}

pub fn rc4(key: &[u8], input: &[u8]) -> Result<Vec<u8>> {
    if key.is_empty() {
        return Err(Error::Response("加密密钥为空".into()));
    }
    let mut s = [0u8; 256];
    for (index, value) in s.iter_mut().enumerate() {
        *value = index as u8;
    }
    let mut j = 0usize;
    for i in 0..256 {
        j = (j + s[i] as usize + key[i % key.len()] as usize) & 255;
        s.swap(i, j);
    }
    let (mut i, mut j) = (0usize, 0usize);
    let mut output = Vec::with_capacity(input.len());
    for index in 0..1024 + input.len() {
        i = (i + 1) & 255;
        j = (j + s[i] as usize) & 255;
        s.swap(i, j);
        let byte = s[(s[i] as usize + s[j] as usize) & 255];
        if index >= 1024 {
            output.push(input[index - 1024] ^ byte);
        }
    }
    s.zeroize();
    Ok(output)
}
fn base64(text: &str) -> Result<Vec<u8>> {
    B64.decode(text.trim())
        .map_err(|_| Error::Response("云服务加密数据无效".into()))
}
fn signature(path: &str, fields: &[(String, String)], signed: &str) -> String {
    let mut parts = vec!["POST".into(), path.into()];
    parts.extend(fields.iter().map(|(k, v)| format!("{k}={v}")));
    parts.push(signed.into());
    B64.encode(Sha1::digest(parts.join("&").as_bytes()))
}

impl Session {
    #[cfg(test)]
    pub(crate) fn fixture(region: &str, token: &str) -> Self {
        Self {
            user_id: "fixture-user".into(),
            ssecurity: "AAAAAAAAAAAAAAAAAAAAAA==".into(),
            service_token: token.into(),
            region: region.into(),
        }
    }

    #[cfg(test)]
    pub(crate) fn service_token(&self) -> &str {
        &self.service_token
    }

    pub(crate) fn region(&self) -> &str {
        &self.region
    }

    pub(crate) fn set_region(&mut self, region: String) {
        if regions().contains(&region.as_str()) {
            self.region = region;
        }
    }

    pub(crate) fn load(vault: &crate::store::Vault) -> Result<Option<Self>> {
        vault
            .get(LOGIN_KEY)?
            .map(|encoded| {
                let encoded = Zeroizing::new(encoded);
                let invalid = || Error::Storage("无法读取已保存的米家登录".into());
                let session: Self = serde_json::from_str(&encoded).map_err(|_| invalid())?;
                if !regions().contains(&session.region.as_str())
                    || session.user_id.is_empty()
                    || session.service_token.is_empty()
                    || session.ssecurity.is_empty()
                {
                    return Err(invalid());
                }
                Ok(session)
            })
            .transpose()
    }

    pub(crate) fn remember(&self, vault: &crate::store::Vault) -> Result<()> {
        let encoded =
            serde_json::to_string(self).map_err(|_| Error::Storage("无法保存米家登录".into()))?;
        vault.set(LOGIN_KEY, Some(encoded))
    }

    pub(crate) fn forget(vault: &crate::store::Vault) -> Result<()> {
        vault.set(LOGIN_KEY, None)
    }

    fn request(&self, api: &str, data: Value) -> Result<Value> {
        let mut nonce = vec![0u8; 8];
        rand::thread_rng().fill_bytes(&mut nonce);
        nonce.extend_from_slice(
            &((SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                / 60) as u32)
                .to_be_bytes(),
        );
        let mut sign = base64(&self.ssecurity)?;
        sign.extend_from_slice(&nonce);
        let signed_key = Sha256::digest(&sign);
        sign.zeroize();
        let signed = B64.encode(signed_key);
        let path = format!("/{api}");
        let data = data.to_string();
        let hash = signature(&path, &[("data".into(), data.clone())], &signed);
        let encrypted = vec![
            (
                "data".into(),
                B64.encode(rc4(&signed_key, &data.into_bytes())?),
            ),
            (
                "rc4_hash__".into(),
                B64.encode(rc4(&signed_key, hash.as_bytes())?),
            ),
        ];
        let signature = signature(&path, &encrypted, &signed);
        let mut fields = encrypted;
        fields.extend([
            ("signature".into(), signature),
            ("ssecurity".into(), self.ssecurity.clone()),
            ("_nonce".into(), B64.encode(nonce)),
        ]);
        let base = if self.region == "cn" {
            "https://api.io.mi.com/app".to_string()
        } else {
            format!("https://{}.api.io.mi.com/app", self.region)
        };
        let cookie = format!(
            "userId={}; serviceToken={}; yetAnotherServiceToken={}; locale=zh_CN; timezone=GMT+08:00; is_daylight=0; dst_offset=0; channel=MI_APP_STORE",
            self.user_id, self.service_token, self.service_token
        );
        let response = http()?
            .post(format!("{base}{path}"))
            .header(
                "User-Agent",
                "MijiaLAN-Rust APP/com.xiaomi.mihome APPV/10.5.201",
            )
            .header("x-xiaomi-protocal-flag-cli", "PROTOCAL-HTTP2")
            .header("MIOT-ENCRYPT-ALGORITHM", "ENCRYPT-RC4")
            .header("Accept-Encoding", "identity")
            .header("Cookie", cookie)
            .form(&fields)
            .send()
            .map_err(|_| Error::Response("无法获取小米设备列表".into()))?;
        let status = response.status().as_u16();
        if matches!(status, 401 | 403) {
            return Err(Error::CloudSessionExpired);
        }
        let text = response
            .text()
            .map_err(|_| Error::Response("无法读取云响应".into()))?;
        if let Ok(plain) = serde_json::from_str::<Value>(&text)
            && plain.is_object()
        {
            return cloud_result(plain, status);
        }
        if !(200..300).contains(&status) {
            return Err(Error::Response(format!("小米云返回 HTTP {status}")));
        }
        let value: Value = serde_json::from_slice(&rc4(&signed_key, &base64(&text)?)?)
            .map_err(|_| Error::Response("无法解密云响应".into()))?;
        cloud_result(value, status)
    }
    pub fn import(&self, engine: &Engine, cancelled: &AtomicBool) -> Result<ImportReport> {
        self.import_with_default(engine, cancelled, true, true)
    }

    pub(crate) fn import_with_default(
        &self,
        engine: &Engine,
        cancelled: &AtomicBool,
        bridged: bool,
        try_other_regions: bool,
    ) -> Result<ImportReport> {
        let snapshot = self.fetch_import_snapshot(cancelled, try_other_regions)?;
        snapshot.apply(engine, None, bridged)
    }

    pub fn fetch_import_snapshot(
        &self,
        cancelled: &AtomicBool,
        try_other_regions: bool,
    ) -> Result<CloudImportSnapshot> {
        let mut order = vec![self.region.as_str()];
        if try_other_regions {
            order.extend(regions().iter().copied().filter(|r| *r != self.region));
        }
        for region in order {
            if cancelled.load(Ordering::Relaxed) {
                return Err(Error::Validation("导入已取消".into()));
            }
            let mut scoped = self.clone();
            scoped.region = region.into();
            let result = scoped.request("home/device_list",json!({"getVirtualModel":false,"getHuamiDevices":0,"get_split_device":false,"support_smart_home":true}))?;
            let Some(list) = result["list"].as_array() else {
                return Err(Error::Response(if crate::localization::english() {
                    "Missing device list".into()
                } else {
                    "小米云响应缺少设备清单".into()
                }));
            };
            if list.is_empty() {
                continue;
            }
            let rooms = match scoped.request("v2/homeroom/gethome_merged",json!({"fg":true,"fetch_share":true,"fetch_share_dev":true,"limit":300,"app_ver":7})) {
                Err(Error::CloudSessionExpired) => return Err(Error::CloudSessionExpired),
                result => result.unwrap_or(Value::Null),
            };
            return Ok(build_import_snapshot(region, list, &rooms));
        }
        Ok(CloudImportSnapshot {
            region: self.region.clone(),
            homes: Vec::new(),
            devices: Vec::new(),
            skipped: Vec::new(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudHome {
    pub id: String,
    pub name: String,
    pub device_count: usize,
}

#[derive(Clone, Debug)]
pub struct CloudImportEntry {
    pub parsed: ParsedCloudDevice,
    pub room: String,
    pub home_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CloudImportSnapshot {
    pub region: String,
    pub homes: Vec<CloudHome>,
    pub devices: Vec<CloudImportEntry>,
    pub skipped: Vec<SkippedCloudDevice>,
}

impl CloudImportSnapshot {
    pub fn apply(
        &self,
        engine: &Engine,
        selected_home_id: Option<&str>,
        bridged: bool,
    ) -> Result<ImportReport> {
        let mut report = ImportReport {
            imported: 0,
            skipped: Vec::new(),
            region: self.region.clone(),
        };
        let mut skipped_records = Vec::new();
        for skipped in &self.skipped {
            if skipped.unsupported_lan && !skipped.did.is_empty() {
                let _ = engine.remove(&skipped.did);
            }
            if !skipped.model.is_empty() {
                skipped_records.push(SkippedDeviceRecord {
                    model: skipped.model.clone(),
                    reason: skipped.reason_code.to_owned(),
                });
            }
            report.skipped.push(skipped.name.clone());
        }
        for entry in &self.devices {
            let parsed = &entry.parsed;
            if let Some(target) = selected_home_id
                && entry.home_id.as_deref() != Some(target)
            {
                if engine
                    .store
                    .device_meta(&parsed.did)
                    .and_then(|m| m.added_via)
                    .as_deref()
                    != Some("manual")
                {
                    let _ = engine.remove(&parsed.did);
                }
                if !parsed.model.is_empty() {
                    skipped_records.push(SkippedDeviceRecord {
                        model: parsed.model.clone(),
                        reason: "otherHome".into(),
                    });
                }
                report.skipped.push(parsed.name.clone());
                continue;
            }
            let did = parsed.did.clone();
            engine.import(
                Device {
                    did: parsed.did.clone(),
                    name: parsed.name.clone(),
                    model: parsed.model.clone(),
                    host: parsed.host,
                    room: entry.room.clone(),
                    port: crate::packet::PORT,
                    bridged,
                },
                &parsed.token,
            )?;
            let _ = engine.store.set_device_meta(
                &did,
                DeviceMeta {
                    cloud_pid: parsed.cloud_pid,
                    added_via: Some("cloud".into()),
                    spec_type: parsed.spec_type.clone(),
                    cloud_online: parsed.cloud_online,
                },
            );
            report.imported += 1;
        }
        let _ = engine.store.update(|c| c.skipped = skipped_records);
        Ok(report)
    }
}

struct HomeMembership {
    home_order: Vec<(String, String)>,
    did_home: std::collections::HashMap<String, String>,
    did_room: std::collections::HashMap<String, String>,
}

fn parse_home_rooms(rooms: &Value) -> HomeMembership {
    let mut membership = HomeMembership {
        home_order: Vec::new(),
        did_home: std::collections::HashMap::new(),
        did_room: std::collections::HashMap::new(),
    };
    for home in rooms["homelist"].as_array().into_iter().flatten() {
        let home_id = json_id_string(&home["id"]);
        let home_name = home["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if crate::localization::english() {
                    "Unnamed Home".into()
                } else {
                    "未命名家庭".into()
                }
            });
        if !home_id.is_empty() && !membership.home_order.iter().any(|(id, _)| id == &home_id) {
            membership.home_order.push((home_id.clone(), home_name));
        }
        for r in home["roomlist"].as_array().into_iter().flatten() {
            let room_name = r["name"].as_str().unwrap_or_default().to_owned();
            for did_val in r["dids"].as_array().into_iter().flatten() {
                let did = json_id_string(did_val);
                if did.is_empty() {
                    continue;
                }
                if !home_id.is_empty() {
                    membership.did_home.insert(did.clone(), home_id.clone());
                }
                if !room_name.is_empty() {
                    membership.did_room.insert(did, room_name.clone());
                }
            }
        }
        for did_val in home["dids"].as_array().into_iter().flatten() {
            let did = json_id_string(did_val);
            if !did.is_empty() && !home_id.is_empty() {
                membership
                    .did_home
                    .entry(did)
                    .or_insert_with(|| home_id.clone());
            }
        }
    }
    membership
}

pub fn build_import_snapshot(region: &str, list: &[Value], rooms: &Value) -> CloudImportSnapshot {
    let membership = parse_home_rooms(rooms);
    let mut devices = Vec::new();
    let mut skipped = Vec::new();
    let mut home_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for item in list {
        match classify_cloud_device(item) {
            Ok(parsed) => {
                let home_id = membership.did_home.get(&parsed.did).cloned();
                if let Some(hid) = &home_id {
                    *home_counts.entry(hid.clone()).or_default() += 1;
                }
                let room = membership
                    .did_room
                    .get(&parsed.did)
                    .cloned()
                    .unwrap_or_default();
                devices.push(CloudImportEntry {
                    parsed,
                    room,
                    home_id,
                });
            }
            Err(skip) => skipped.push(skip),
        }
    }
    let homes = membership
        .home_order
        .into_iter()
        .filter_map(|(id, name)| {
            let device_count = *home_counts.get(&id)?;
            (device_count > 0).then_some(CloudHome {
                id,
                name,
                device_count,
            })
        })
        .collect();
    CloudImportSnapshot {
        region: region.into(),
        homes,
        devices,
        skipped,
    }
}

fn cloud_result(value: Value, status: u16) -> Result<Value> {
    let code = value["code"].as_i64().unwrap_or_default();
    let message = value["message"]
        .as_str()
        .or_else(|| value["desc"].as_str())
        .unwrap_or_default();
    let lower = message.trim().to_ascii_lowercase();
    // Xiaomi can return code 0 with SERVICETOKEN_EXPIRED, even on HTTP 426.
    let mentions_login =
        lower.contains("token") || lower.contains("session") || lower.contains("login");
    let expired_login =
        (mentions_login && lower.contains("expired")) || (status == 426 && lower == "expired");
    if matches!(code, 2 | 3)
        || expired_login
        || lower.contains("auth err")
        || lower.contains("invalid signature")
    {
        return Err(Error::CloudSessionExpired);
    }
    if code != 0 {
        return Err(Error::Response(format!("小米云返回错误 {code}")));
    }
    if !(200..300).contains(&status) {
        return Err(Error::Response(format!("小米云返回 HTTP {status}")));
    }
    Ok(value["result"].clone())
}

#[derive(Debug, Default)]
pub struct ImportReport {
    pub imported: usize,
    pub skipped: Vec<String>,
    pub region: String,
}

#[derive(Clone, Debug)]
pub struct ParsedCloudDevice {
    pub did: String,
    pub name: String,
    pub model: String,
    pub host: Ipv4Addr,
    pub token: Token,
    pub cloud_pid: Option<u32>,
    pub spec_type: Option<String>,
    pub cloud_online: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedCloudDevice {
    pub did: String,
    pub name: String,
    pub model: String,
    pub reason_code: &'static str,
    pub unsupported_lan: bool,
}

fn json_id_string(value: &Value) -> String {
    if let Some(s) = value.as_str() {
        s.trim().to_owned()
    } else if let Some(n) = value.as_i64() {
        n.to_string()
    } else if let Some(n) = value.as_u64() {
        n.to_string()
    } else {
        String::new()
    }
}

fn json_pid(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .or_else(|| value.as_i64().and_then(|n| u32::try_from(n).ok()))
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<u32>().ok()))
}

/// Identifies device categories that do not support direct local LAN control (UDP 54321 miIO).
/// Intentionally keeps `gateway` importable to preserve existing behavior; HomeKit excludes it separately.
pub fn unsupported_lan_category(model: &str, spec_type: Option<&str>) -> Option<&'static str> {
    if let Some(spec_type) = spec_type
        && let Some(rest) = spec_type.strip_prefix("urn:miot-spec-v2:device:")
        && let Some(kind) = rest.split(':').next()
    {
        return match kind {
            "router" => Some("router"),
            "speaker" => Some("speaker"),
            "television" => Some("television"),
            "stb" => Some("stb"),
            "tv-box" => Some("tv-box"),
            "split-tv" => Some("split-tv"),
            "camera" => Some("camera"),
            "video-doorbell" => Some("video-doorbell"),
            "control-panel" => Some("control-panel"),
            "lock" => Some("lock"),
            _ => None,
        };
    }
    let segment = model.split('.').nth(1).unwrap_or_default();
    match segment {
        "router" => Some("router"),
        "wifispeaker" | "speaker" => Some("speaker"),
        "tv" | "mitv" => Some("television"),
        "camera" => Some("camera"),
        "doorbell" => Some("video-doorbell"),
        "lock" => Some("lock"),
        "controller" if model.ends_with(".oh4w") => Some("control-panel"),
        _ => None,
    }
}

/// Classifies one Xiaomi cloud `home/device_list` item, filtering non-LAN protocols (`pid` 3/6/15/16/17,
/// `blt.*`, `group.*`, gateway subdevices, and non-LAN device categories) before validating LAN token and IPv4 address.
pub fn classify_cloud_device(
    item: &Value,
) -> std::result::Result<ParsedCloudDevice, SkippedCloudDevice> {
    let name = item["name"].as_str().unwrap_or("未命名设备").to_owned();
    let did = json_id_string(&item["did"]);
    let model = item["model"].as_str().unwrap_or_default().trim().to_owned();
    let parent = json_id_string(&item["parent_id"]);
    let pid = json_pid(&item["pid"]);
    let spec_type = item["spec_type"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let skip = |reason_code: &'static str, unsupported_lan: bool| SkippedCloudDevice {
        did: did.clone(),
        name: name.clone(),
        model: model.clone(),
        reason_code,
        unsupported_lan,
    };

    if did.starts_with("blt.") || pid == Some(6) {
        return Err(skip("bluetooth", true));
    }
    if did.starts_with("group.") {
        return Err(skip("cloudGroup", true));
    }
    if pid == Some(16) {
        return Err(skip("bluetoothMesh", true));
    }
    if pid == Some(15) {
        return Err(skip("infraredVirtual", true));
    }
    if pid == Some(17) {
        return Err(skip("virtualGroup", true));
    }
    if (!parent.is_empty() && parent != "0") || pid == Some(3) {
        return Err(skip("gatewaySubdevice", true));
    }
    if unsupported_lan_category(&model, spec_type.as_deref()).is_some() {
        return Err(skip("unsupportedLanCategory", true));
    }
    let Some(token) = item["token"].as_str().and_then(|t| Token::parse(t).ok()) else {
        return Err(skip("missingToken", false));
    };
    let Some(host) = item["localip"]
        .as_str()
        .and_then(|h| h.parse::<Ipv4Addr>().ok())
        .filter(|h| !h.is_unspecified() && !h.is_multicast() && !h.is_broadcast())
    else {
        return Err(skip("missingLocalIP", false));
    };
    if model.is_empty() {
        return Err(skip("other", false));
    }
    let cloud_online = item.get("isOnline").and_then(Value::as_bool);
    Ok(ParsedCloudDevice {
        did,
        name,
        model,
        host,
        token,
        cloud_pid: pid,
        spec_type,
        cloud_online,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[tokio::test]
    async fn scan_keeps_waiting_past_the_short_http_timeout() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/poll", server.local_addr().unwrap())).unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let cancelled = AtomicBool::new(false);
        let reply = async {
            let (mut connection, _) = server.accept().await.unwrap();
            assert!(connection.read(&mut [0; 1024]).await.unwrap() > 0);
            time::sleep(Duration::from_secs(17)).await;
            let body = r#"&&&START&&&{"userId":42,"ssecurity":"test","location":"https://sts.api.io.mi.com/sts"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            connection.write_all(response.as_bytes()).await.unwrap();
        };
        let (scan, ()) = time::timeout(Duration::from_secs(25), async {
            tokio::join!(
                wait_for_scan(&client, url, Duration::from_secs(24), &cancelled),
                reply
            )
        })
        .await
        .unwrap();
        assert_eq!(scan.unwrap().user_id, "42");
    }

    #[tokio::test]
    async fn cancelling_scan_interrupts_the_pending_request() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/poll", server.local_addr().unwrap())).unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let cancelled = AtomicBool::new(false);
        let cancel_after_request = async {
            let (mut connection, _) = server.accept().await.unwrap();
            assert!(connection.read(&mut [0; 1024]).await.unwrap() > 0);
            cancelled.store(true, Ordering::Relaxed);
            let mut tail = Vec::new();
            connection.read_to_end(&mut tail).await.unwrap();
        };
        let (scan, ()) = time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                wait_for_scan(&client, url, Duration::from_secs(30), &cancelled),
                cancel_after_request
            )
        })
        .await
        .unwrap();
        assert!(matches!(scan, Err(Error::Validation(message)) if message == "扫码导入已取消"));
    }
    #[test]
    fn remembering_a_login_is_explicit_and_removes_only_the_session() {
        let store = crate::Store::memory();
        let login = Session {
            user_id: "synthetic-user".into(),
            ssecurity: "synthetic-secret".into(),
            service_token: "synthetic-token".into(),
            region: "de".into(),
        };
        store
            .vault
            .set("device:77", Some("device-credential".into()))
            .unwrap();
        assert!(Session::load(&store.vault).unwrap().is_none());
        login.remember(&store.vault).unwrap();
        assert_eq!(Session::load(&store.vault).unwrap().unwrap().region(), "de");
        assert!(
            !serde_json::to_string(&store.config())
                .unwrap()
                .contains("synthetic")
        );
        Session::forget(&store.vault).unwrap();
        assert!(Session::load(&store.vault).unwrap().is_none());
        assert_eq!(
            store.vault.get("device:77").unwrap().as_deref(),
            Some("device-credential")
        );
    }

    #[test]
    fn cloud_errors_distinguish_expired_logins_from_other_failures() {
        for (status, response) in [
            (200, json!({"code":3})),
            (200, json!({"code":42,"message":"ServiceToken_Expired"})),
            (200, json!({"code":0,"message":"SERVICETOKEN_EXPIRED"})),
            (426, json!({"code":0,"message":"Service token has expired"})),
            (426, json!({"code":0,"message":"expired"})),
            (200, json!({"code":0,"message":"invalid signature"})),
        ] {
            assert!(matches!(
                cloud_result(response, status),
                Err(Error::CloudSessionExpired)
            ));
        }
        assert!(matches!(
            cloud_result(json!({"code":42,"message":"maintenance"}), 200),
            Err(Error::Response(_))
        ));
        assert!(matches!(
            cloud_result(
                json!({"code":0,"message":"upgrade required","result":{"list":[]}}),
                426
            ),
            Err(Error::Response(message)) if message.contains("426")
        ));
    }
}
