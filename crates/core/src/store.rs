use crate::{Error, Result, Token};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, aead::Aead};
use directories::ProjectDirs;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::Mutex,
};
use zeroize::Zeroizing;

#[cfg(feature = "system-vault")]
const SERVICE: &str = "xyz.ipocket.MijiaLAN.Rust";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub did: String,
    pub name: String,
    pub model: String,
    pub host: Ipv4Addr,
    #[serde(default)]
    pub room: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "yes")]
    pub bridged: bool,
}
fn default_port() -> u16 {
    crate::packet::PORT
}
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_via: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_online: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedDeviceRecord {
    pub model: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub devices: Vec<Device>,
    #[serde(default)]
    pub bridge_enabled: bool,
    #[serde(default = "yes")]
    pub keep_awake: bool,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub appearance: String,
    #[serde(default)]
    pub setup_guide_dismissed: bool,
    #[serde(default)]
    pub homekit_names: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub homekit_excluded_services: BTreeMap<String, BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub device_meta: BTreeMap<String, DeviceMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<SkippedDeviceRecord>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            devices: vec![],
            bridge_enabled: false,
            keep_awake: true,
            language: String::new(),
            appearance: String::new(),
            setup_guide_dismissed: false,
            homekit_names: BTreeMap::new(),
            homekit_excluded_services: BTreeMap::new(),
            device_meta: BTreeMap::new(),
            skipped: Vec::new(),
        }
    }
}

/// The OS vault stores only a 32-byte master key; authenticated ciphertext lives in the app directory.
/// Keeping the vault entry small also respects Windows Credential Manager's per-item size limit.
pub struct Vault {
    path: Option<PathBuf>,
    values: Mutex<Option<BTreeMap<String, String>>>,
    #[cfg(target_os = "linux")]
    service_key: Option<Zeroizing<[u8; 32]>>,
}

impl Vault {
    pub fn memory() -> Self {
        Self {
            path: None,
            values: Mutex::new(Some(BTreeMap::new())),
            #[cfg(target_os = "linux")]
            service_key: None,
        }
    }
    fn system(root: &Path) -> Self {
        Self {
            path: Some(root.join("credentials.enc")),
            values: Mutex::new(None),
            #[cfg(target_os = "linux")]
            service_key: None,
        }
    }
    #[cfg(feature = "system-vault")]
    fn entry() -> Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, "master-key-v1")
            .map_err(|e| Error::Storage(format!("无法访问系统凭据存储：{e}")))
    }
    fn master_key(&self, create: bool) -> Result<Zeroizing<[u8; 32]>> {
        #[cfg(target_os = "linux")]
        if let Some(key) = &self.service_key {
            return Ok(key.clone());
        }
        Self::system_master_key(create)
    }
    #[cfg(not(feature = "system-vault"))]
    fn system_master_key(_: bool) -> Result<Zeroizing<[u8; 32]>> {
        Err(Error::Storage(
            "此构建需要使用 serve 及独立的服务密钥".into(),
        ))
    }
    #[cfg(feature = "system-vault")]
    fn system_master_key(create: bool) -> Result<Zeroizing<[u8; 32]>> {
        let entry = Self::entry()?;
        match entry.get_password() {
            Ok(text) => {
                let text = Zeroizing::new(text);
                let bytes = hex::decode(text.as_str())
                    .map_err(|_| Error::Storage("凭据主密钥无效，未覆盖原数据".into()))?;
                Ok(Zeroizing::new(bytes.try_into().map_err(|_| {
                    Error::Storage("凭据主密钥长度无效".into())
                })?))
            }
            Err(keyring::Error::NoEntry) if create => {
                let mut key = Zeroizing::new([0; 32]);
                rand::thread_rng().fill_bytes(&mut *key);
                let encoded = Zeroizing::new(hex::encode(*key));
                entry
                    .set_password(&encoded)
                    .map_err(|e| Error::Storage(format!("无法保存凭据主密钥：{e}")))?;
                Ok(key)
            }
            Err(error) => Err(Error::Storage(format!("系统凭据存储不可用：{error}"))),
        }
    }
    fn load(&self, values: &mut Option<BTreeMap<String, String>>) -> Result<()> {
        if values.is_some() {
            return Ok(());
        }
        let map = match fs::read(
            self.path
                .as_ref()
                .ok_or_else(|| Error::Storage("缺少凭据路径".into()))?,
        ) {
            Ok(data) => {
                if data.len() < 32 || &data[..4] != b"MLR1" {
                    return Err(Error::Storage("凭据文件损坏，未覆盖原数据".into()));
                }
                let key = self.master_key(false)?;
                let plain = Zeroizing::new(
                    ChaCha20Poly1305::new((&*key).into())
                        .decrypt((&data[4..16]).into(), &data[16..])
                        .map_err(|_| Error::Storage("凭据文件认证失败，未覆盖原数据".into()))?,
                );
                serde_json::from_slice(&plain)
                    .map_err(|_| Error::Storage("系统凭据数据损坏，未覆盖原数据".into()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        *values = Some(map);
        Ok(())
    }
    pub fn get(&self, key: &str) -> Result<Option<String>> {
        let mut values = self.values.lock().unwrap();
        self.load(&mut values)?;
        Ok(values.as_ref().unwrap().get(key).cloned())
    }
    #[cfg(target_os = "linux")]
    pub(crate) fn prepare_credentials(&self) -> Result<()> {
        if let Some(path) = &self.path {
            let mut values = self.values.lock().unwrap();
            self.load(&mut values)?;
            self.master_key(!path.try_exists()?)?;
        }
        Ok(())
    }
    pub fn set(&self, key: &str, value: Option<String>) -> Result<()> {
        let mut values = self.values.lock().unwrap();
        self.load(&mut values)?;
        let mut next = values.as_ref().unwrap().clone();
        if let Some(value) = value {
            next.insert(key.into(), value);
        } else {
            next.remove(key);
        }
        if let Some(path) = &self.path {
            let key = self.master_key(true)?;
            let encoded = Zeroizing::new(
                serde_json::to_vec(&next).map_err(|_| Error::Storage("无法编码凭据".into()))?,
            );
            let mut nonce = [0; 12];
            rand::thread_rng().fill_bytes(&mut nonce);
            let cipher = ChaCha20Poly1305::new((&*key).into())
                .encrypt((&nonce).into(), encoded.as_slice())
                .map_err(|_| Error::Storage("无法加密凭据".into()))?;
            let mut data = b"MLR1".to_vec();
            data.extend_from_slice(&nonce);
            data.extend_from_slice(&cipher);
            atomic_write(path, &data)?;
        }
        *values = Some(next);
        Ok(())
    }
}

pub struct Store {
    pub vault: Vault,
    root: Option<PathBuf>,
    config: Mutex<Config>,
    memory_specs: Mutex<BTreeMap<String, String>>,
    #[cfg(target_os = "linux")]
    _service_lock: Option<fs::File>,
}

impl Store {
    pub fn open() -> Result<Self> {
        let dirs = ProjectDirs::from("xyz", "iPocket", "MijiaLAN Rust")
            .ok_or_else(|| Error::Storage("无法定位应用数据目录".into()))?;
        Self::at(dirs.config_dir().to_path_buf())
    }
    fn at(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root)?;
        let path = root.join("devices.json");
        let config = match fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data)
                .map_err(|_| Error::Storage("设备清单损坏，未覆盖原数据".into()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            vault: Vault::system(&root),
            root: Some(root),
            config: Mutex::new(config),
            memory_specs: Mutex::new(BTreeMap::new()),
            #[cfg(target_os = "linux")]
            _service_lock: None,
        })
    }
    /// Open an explicitly provisioned Linux service store. Desktop callers keep using the OS vault.
    #[cfg(target_os = "linux")]
    pub fn open_service(root: PathBuf, key_path: &Path) -> Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;

        fs::create_dir_all(&root)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(root.join("service.lock"))?;
        lock.try_lock().map_err(|error| {
            Error::Storage(format!(
                "无法独占桥接数据目录，请确认没有另一个服务正在使用它：{error}"
            ))
        })?;
        let mut store = Self::at(root.clone())?;
        let config = store.config();
        let has_vault = root.join("credentials.enc").try_exists()?;
        if !has_vault && (!config.devices.is_empty() || config.bridge_enabled) {
            return Err(Error::Storage("桥接凭据文件缺失，请恢复数据卷备份".into()));
        }
        store.vault.service_key = Some(service_key(key_path, !has_vault)?);
        store.vault.prepare_credentials()?;
        store._service_lock = Some(lock);
        Ok(store)
    }
    pub fn memory() -> Self {
        Self {
            vault: Vault::memory(),
            root: None,
            config: Mutex::new(Config::default()),
            memory_specs: Mutex::new(BTreeMap::new()),
            #[cfg(target_os = "linux")]
            _service_lock: None,
        }
    }
    pub fn config(&self) -> Config {
        self.config.lock().unwrap().clone()
    }
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }
    pub fn token(&self, did: &str) -> Result<Token> {
        let text = Zeroizing::new(
            self.vault
                .get(&format!("token:{did}"))?
                .ok_or_else(|| Error::Storage("设备没有凭据，请重新导入".into()))?,
        );
        Token::parse(&text)
    }
    pub fn put(&self, device: Device, token: &Token) -> Result<()> {
        let mut config = self.config.lock().unwrap();
        let mut next = config.clone();
        if let Some(old) = next.devices.iter_mut().find(|d| d.did == device.did) {
            *old = device.clone();
        } else {
            next.devices.push(device.clone());
        }
        let key = format!("token:{}", device.did);
        let previous = self.vault.get(&key)?;
        self.vault.set(&key, Some(token.hex()))?;
        if let Err(e) = self.persist(&next) {
            let _ = self.vault.set(&key, previous);
            return Err(e);
        }
        *config = next;
        Ok(())
    }
    pub fn update(&self, change: impl FnOnce(&mut Config)) -> Result<()> {
        let mut config = self.config.lock().unwrap();
        let mut next = config.clone();
        change(&mut next);
        self.persist(&next)?;
        *config = next;
        Ok(())
    }
    pub fn remove(&self, did: &str) -> Result<()> {
        self.update(|c| {
            c.devices.retain(|d| d.did != did);
            c.device_meta.remove(did);
        })?;
        self.vault.set(&format!("token:{did}"), None)
    }
    pub fn device_meta(&self, did: &str) -> Option<DeviceMeta> {
        self.config.lock().unwrap().device_meta.get(did).cloned()
    }
    pub fn set_device_meta(&self, did: &str, meta: DeviceMeta) -> Result<()> {
        self.update(|c| {
            let entry = c.device_meta.entry(did.to_owned()).or_default();
            if meta.cloud_pid.is_some() {
                entry.cloud_pid = meta.cloud_pid;
            }
            if meta.added_via.is_some() {
                entry.added_via = meta.added_via;
            }
            if meta.spec_type.is_some() {
                entry.spec_type = meta.spec_type;
            }
            if meta.cloud_online.is_some() {
                entry.cloud_online = meta.cloud_online;
            }
        })
    }
    fn persist(&self, config: &Config) -> Result<()> {
        let Some(root) = &self.root else {
            return Ok(());
        };
        let data = serde_json::to_vec_pretty(config)
            .map_err(|_| Error::Storage("无法编码设备清单".into()))?;
        atomic_write(&root.join("devices.json"), &data)
    }
    pub fn cached_spec(&self, model: &str) -> Option<String> {
        let name = safe_model(model)?;
        match &self.root {
            Some(root) => fs::read_to_string(root.join("specs").join(name)).ok(),
            None => self.memory_specs.lock().unwrap().get(&name).cloned(),
        }
    }
    pub fn cache_spec(&self, model: &str, text: &str) -> Result<()> {
        let name = safe_model(model).ok_or_else(|| Error::Spec("无效型号".into()))?;
        let Some(root) = &self.root else {
            self.memory_specs.lock().unwrap().insert(name, text.into());
            return Ok(());
        };
        let folder = root.join("specs");
        fs::create_dir_all(&folder)?;
        atomic_write(&folder.join(name), text.as_bytes())
    }
}

#[cfg(target_os = "linux")]
fn service_key(path: &Path, create: bool) -> Result<Zeroizing<[u8; 32]>> {
    use std::{io::Read, os::unix::fs::PermissionsExt};

    let invalid = || Error::Storage("桥接主密钥缺失或损坏，请恢复密钥卷备份".into());
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .ok_or_else(invalid)?;
            let mut key = Zeroizing::new([0; 32]);
            rand::rngs::OsRng.fill_bytes(&mut *key);
            let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
            temporary.write_all(&*key)?;
            temporary.as_file().sync_all()?;
            temporary
                .persist_noclobber(path)
                .map_err(|error| error.error)?;
            fs::File::open(parent)?.sync_all()?;
            return Ok(key);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(invalid()),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != 32 || metadata.permissions().mode() & 0o077 != 0 {
        return Err(invalid());
    }
    let mut key = Zeroizing::new([0; 32]);
    (&file).read_exact(&mut *key)?;
    Ok(key)
}

fn safe_model(model: &str) -> Option<String> {
    (!model.is_empty()
        && model.len() < 180
        && !model.starts_with('.')
        && model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-'))
    .then(|| format!("{model}.json"))
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let mut temporary = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    temporary.write_all(data)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(path)
        .map_err(|e| Error::Storage(format!("无法保存文件：{}", e.error)))?;
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn service_vault_reopens_and_fails_closed_on_missing_or_wrong_key() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let key_dir = temp.path().join("keys");
        fs::create_dir(&key_dir).unwrap();
        let key_path = key_dir.join("master.key");

        let store = Store::open_service(root.clone(), &key_path).unwrap();
        store.vault.set("fixture", Some("example".into())).unwrap();
        assert!(Store::open_service(root.clone(), &key_path).is_err());
        drop(store);

        let ciphertext = fs::read(root.join("credentials.enc")).unwrap();
        let key = fs::read(&key_path).unwrap();
        let original = key_path.with_extension("bak");
        fs::rename(&key_path, &original).unwrap();
        assert!(Store::open_service(root.clone(), &key_path).is_err());
        assert!(!key_path.exists());

        fs::rename(original, &key_path).unwrap();
        fs::write(&key_path, [0; 32]).unwrap();
        assert!(Store::open_service(root.clone(), &key_path).is_err());
        assert_eq!(fs::read(root.join("credentials.enc")).unwrap(), ciphertext);

        fs::write(&key_path, key).unwrap();
        let restored = Store::open_service(root, &key_path).unwrap();
        assert_eq!(
            restored.vault.get("fixture").unwrap().as_deref(),
            Some("example")
        );
    }
}
