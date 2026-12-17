### 0.5.4 的变化（对齐原生 macOS 0.5.2 – 0.5.4）

- **新风机局域网协议与原生 Apple「家庭」支持**：内置米家新风机 A1（`dmaker.airfresh.a1`）与米家新风机（`dmaker.airfresh.t2017`）旧款 miIO 映射，完整支持开关、模式、辅热、最爱风速 13 档线性映射、PM2.5/CO₂/滤芯传感读取及 Apple「家庭」原生 `Air Purifier` 服务；同步更新上游旧款映射表（新增 `philips.light.candle2`）。
- **HomeKit 映射升级与关机场景修复**：
  - 复合风扇灯与双区可调光灯拆分为独立的原生 `Fan v2`（含反向出风 `wind-reverse`）与 `Lightbulb` 服务；
  - 墙壁开关改用原生 `Switch` 服务并优先保留多键物理通道，排除 `flex-switch` 等配置项；
  - 将音箱、电视、机顶盒、摄像机、视频门铃、多模网关与门锁排除出 HomeKit 桥接，避免暴露无意义的内部设置开关；
  - 修复 Apple「家庭」关机场景或自动化同包下发 `Active=0`/`On=false` 与风速/模式/亮度时误重新开机或切换模式的问题。
- **局域网通信与云端导入增强**：
  - 按米家云端 `pid` 自动识别并跳过蓝牙、蓝牙 Mesh、红外虚拟设备、虚拟设备组及网关子设备，重新导入时自动清理历史误导入条目；离线设备卡片对纯蓝牙 GATT 设备给出明确提示；
  - 针对通过 `miIO.info` 认证但静默丢弃 `get_properties`（如 `isa.camera.hlzoom`）或全量返回负错误码的固件，采用 `[60s, 120s, 300s, 600s]` 有界递增退避，消除轮询死循环；兼容 `set_properties` 省略 `code` 但原样回显属性的确认格式；
  - 允许定时、亮度与风速等属性在关闭时合法读取 `0`；对 `enable-time-period` 打包时间段启用只读保护；修复中文注释含 `\t` 或空格被误截断的问题。
- **匿名诊断增强与纯本地环境自检 / 更新后复检**：
  - `schema: 2` 匿名诊断上限提升至 256 KB，新增跨平台子网/VPN 隧道汇总、发现结果、跳过设备计数、HomeKit 服务拓扑、命令结果与详细校验错误码，并折叠离线设备空读数与重复 `-70402`；
  - `?` 反馈面板新增按问题类型切换的描述引导、即时零联网「本地环境自检」（Token 失效一键跳重新导入、跨网段/VPN 一键重扫、协议异常提示）与纯本地「更新后复检」三态核验（`已恢复` / `部分改善` / `仍存在`），并支持关联上次诊断码对比更新前后状态。

直接升级会沿用已有的 Rust 设备与 Apple「家庭」配对。

### Changes in 0.5.4 (Aligned with Native macOS 0.5.2 – 0.5.4)

- **Fresh-Air Ventilators & Legacy Table Sync**: Added hand-checked legacy miIO profiles for Mi Fresh Air Ventilator A1 (`dmaker.airfresh.a1`) and T2017 (`dmaker.airfresh.t2017`) with native Apple Home `Air Purifier` mapping, rounded favorite-speed scaling, and updated bundled legacy mappings (`philips.light.candle2`).
- **HomeKit Mapping & Scene Power-Off Fixes**:
  - Exposed composite ceiling fan-lights and dual-zone dimmable lamps as native `Fan v2` (including `wind-reverse` rotation direction) and `Lightbulb` services;
  - Mapped wall switches to native `Switch` services prioritizing multi-gang physical keys while filtering out settings like `flex-switch`;
  - Excluded unsupported categories (`speaker`, `television`, `stb`, `tv-box`, `split-tv`, `camera`, `video-doorbell`, `gateway`, `lock`) from HomeKit bridging;
  - Suppressed companion operating writes bundled with `Active=0`/`On=false` in the same HAP PUT so "Turn Off" scenes never wake devices back up or switch modes.
- **LAN Protocol & Cloud Import Hardening**:
  - Filtered non-LAN devices by Xiaomi cloud `pid` (Bluetooth, BLE Mesh, IR virtual devices, virtual groups, gateway subdevices), cleaned up previously mis-imported entries on re-import, and surfaced clear Bluetooth Mesh hints on offline cards;
  - Added bounded progressive backoff (`60s → 120s → 300s → 600s`) for silent `get_properties` drops (such as `isa.camera.hlzoom`) and all-negative property tables, plus write-echo acknowledgement support;
  - Allowed inactive `0` readings for timers/brightness/speed, protected packed `enable-time-period` properties as read-only, and fixed stray tab/space truncation in Chinese vendor comments.
- **Enhanced Zero-Privacy Diagnostics & Pure-Local Self-Check / Post-Update Verification**:
  - Raised the `schema: 2` anonymous upload limit to 256 KB and added zero-privacy subnet/VPN summaries, discovery/skipped-device counts, HomeKit topology, recent command outcomes, validation reasons, and offline reading/`-70402` folding;
  - Added category-aware placeholders, zero-network local self-check hints (one-click re-import for rejected tokens, rescan for subnet/VPN mismatch), and purely local three-state post-update verification (`Looks Resolved` / `Improved` / `Issues Persist`) with optional parent diagnostic code linking.

Existing Rust devices and pairings carry over on upgrade.
