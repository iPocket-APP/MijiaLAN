### 0.5.6 的变化（对齐原生 macOS 0.5.6 并扩展群晖多架构支持）

- **群晖 DSM 原生套件扩展（`x86_64` + `armv8` · DSM 7.0+）**：
  - 放开群晖 x86_64 套件平台限制：将 `INFO` 的 `arch` 从单一 `geminilake` 升级为通用 `x86_64` 架构族（`*-synology-x86_64.spk`），覆盖 Intel / AMD 64 位全系机型（DS920+、DS918+、DS923+、DS723+、DS1522+、DS1621+、SA6400、VirtualDSM 等），并将最低系统要求放宽至 DSM 7.0（`os_min_ver="7.0-40000"`），补齐 `extractsize` 空间校验元数据；
  - 新增 64 位 ARM 群晖套件（`*-synology-armv8.spk`，`aarch64-unknown-linux-musl` 纯静态链接）：原生支持无 Docker 的入门与家用 `armv8` 群晖机型（`rtd1619b`、`rtd1296`、`armada37xx`，如 DS223、DS223j、DS423、DS124、DS220j、DS218play、DS418 等）。
- **HomeKit 配对诊断有界保留与结果上报**：
  - HAP 连接诊断改为按五类有界保留桶（`completedPairSetup`、`pairSetup`、`linkedVerifyWithAccessories`、`linkedVerify`、`other`）分别保留活跃与已关闭连接，避免家居中枢（HomePod / Apple TV）日常重连或已配对后的重复 `/pair-setup` 请求冲刷掉首次 `Pair-Verify` 与 `GET /accessories` 证据而误报 `setupCompletedWithoutVerifiedSession`；
  - 在线诊断上报在记录服务端配对阶段的同时保留用户选择的 iPhone「家庭」配对结果（`homeKitPairingHomeResult`）。
- **空桥（零可桥接配件）与纯透传网关引导优化**：
  - 当暴露配件数为 `0` 且尚未配对时，「管理家庭设备」不再展示空桥配对二维码，而是按未导入设备、正在读取规格、支持设备已全部关闭或无支持品类给出明确提示；已配对但当前暴露 `0` 个配件时清晰说明桥接在 iOS「家庭设置 → 中枢与桥接」中的位置；
  - 新增网关专属图标，准确区分「公开规格仅含设备信息、无任何局域网读写项」的纯透传网关（如青萍蓝牙网关 `cgllc.gateway.s1`，明确说明其无法代理蓝牙 / Mesh / Zigbee 子设备）与「已声明规格功能但当前版本暂未适配」的设备，并在所有已导入设备均不支持加入「家庭」时于「`?` 遇到问题？」本地自检中给出即时说明。
- **净化更新后「本地复检」与关联复检对比**：
  - 自动忽略单次手动录制产生的会话瞬态配对与重置线索（`homeKitPairingAttempt`、`homeKitPairingHomeResult`、`homeKitResetOutcome` 等），避免应用重启后因内存录制清空而误判问题已解决。

直接升级会沿用已有的 Rust 设备与 Apple「家庭」配对。

### Changes in 0.5.6 (Aligned with Native macOS 0.5.6 + Multi-Arch Synology SPK)

- **Expanded Synology DSM Native Packages (`x86_64` + `armv8` · DSM 7.0+)**:
  - Broadened x86_64 Synology compatibility (`*-synology-x86_64.spk`): switched `INFO` `arch` from `geminilake` to the `x86_64` architecture family (covering Intel & AMD 64-bit models such as DS920+, DS918+, DS923+, DS723+, DS1522+, DS1621+, SA6400, and VirtualDSM), lowered `os_min_ver` to DSM 7.0 (`7.0-40000`), and added `extractsize` metadata;
  - Added 64-bit ARM Synology SPK (`*-synology-armv8.spk`, statically linked `aarch64-unknown-linux-musl`) for `armv8` DiskStation models (`rtd1619b`, `rtd1296`, and `armada37xx`, including DS223, DS223j, DS423, DS124, DS220j, DS218play, and DS418).
- **Bounded HomeKit Pairing Diagnostic Retention**:
  - Retained closed and active HAP connection traces across five bounded buckets (`completedPairSetup`, `pairSetup`, `linkedVerifyWithAccessories`, `linkedVerify`, and `other`) so routine home hub reconnects or rejected `alreadyPaired` `/pair-setup` retries cannot evict the initial `Pair-Verify` and `GET /accessories` evidence;
  - Preserved user-selected iPhone Home pairing outcomes (`homeKitPairingHomeResult`) in uploaded diagnostic findings.
- **Empty-Bridge & Passive Gateway Guidance**:
  - Hid empty-bridge pairing QR codes while 0 accessories are exposed and unpaired, explaining whether devices are not imported yet, specs are loading, supported devices are turned off, or none map to Apple Home, and added clear guidance when paired with 0 exposed accessories;
  - Added a dedicated gateway icon and distinguished empty-spec passive gateways (such as `cgllc.gateway.s1`, clarifying that they cannot proxy Bluetooth, Mesh, or Zigbee subdevices) from models with unadapted specification features, plus a local self-check note in **`?` Report an Issue** when no imported devices can join Home.
- **Cleaner Post-Update Local Check & Follow-Up Diffs**:
  - Excluded session-transient pairing and reset recordings (`homeKitPairingAttempt`, `homeKitPairingHomeResult`, `homeKitResetOutcome`) from local fix verdicts and follow-up diffs so app restarts never trigger false resolutions.

Existing Rust devices and pairings carry over on upgrade.
