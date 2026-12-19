### 0.5.5 的变化（对齐原生 macOS 0.5.5）

- **Windows UDP 广播与多网卡发现修复**：
  - 在 Windows 下通过 `WSAIoctl` 关闭 `SIO_UDP_CONNRESET` 并忽略接收阶段瞬时的端口不可达错误（`ConnectionReset`/`ConnectionRefused`/`Interrupted`），防止单台设备未监听 UDP 54321 导致整轮局域网发现中止；
  - 广播发送改为按活动的物理 IPv4 网卡独立绑定（过滤 `Meta`/`sing-box`/`FlClash`/`WireGuard`/`ZeroTier` 等代理隧道与 `vEthernet`/`WSL`/`VMware`/`VirtualBox`/`Hyper-V`/`docker` 等虚拟网卡，全虚拟环境安全回退）；
  - 冷启动若首批出现大量离线/超时设备，加速触发首次局域网广播发现，不再固定等待 30 秒。
- **诊断报告与本地自检升级**：
  - 修复 Windows 平台诊断报告系统版本号读取（通过注册表读取真实 `Windows 10.0.xxxxx` 版本，不再显示 `0.0`）；
  - 细化探针失败分类（区分 `portRefused` 与 `permissionDenied`），网络环境统计排除虚拟网卡干扰；
  - 新增 `lanDiscoveryBlocked` 与 `importedOfflineInCloud` 诊断线索（100% 兼容零隐私 `schema: 2` 服务端白名单），并在 `?` 反馈面板的本地自检中提供 Windows 专用网络/防火墙引导及「重新扫描」快捷按钮。
- **云端导入过滤与多家庭选择**：
  - 自动跳过非局域网直连品类（路由器、音箱、电视、机顶盒、摄像头、可视门铃、中控屏、门锁等，保留网关），HomeKit 桥接排除中控屏（`control-panel`）；
  - 多家庭且包含可导入设备时暂停并提示选择当前局域网所在家庭，选定家庭时自动清理历史导入的其他家庭云端设备（保留手动添加设备）；
  - 记录导入时的云端在线状态（`cloud_online`），离线卡片在排查更明确错误（缺规格、Token 失效、检测中、权限受限、54321 端口拒绝）之后对从未连上且导入时云端离线的设备给出明确提示。

直接升级会沿用已有的 Rust 设备与 Apple「家庭」配对。

### Changes in 0.5.5 (Aligned with Native macOS 0.5.5)

- **Windows UDP Broadcast & Multi-Interface Discovery Fixes**:
  - Disabled `SIO_UDP_CONNRESET` via `WSAIoctl` on Windows and ignored transient `ConnectionReset`/`ConnectionRefused`/`Interrupted` receive errors so a single ICMP Port Unreachable response never aborts LAN discovery;
  - Bound broadcast sockets independently per active physical IPv4 interface (filtering proxy tunnels such as `Meta`, `sing-box`, `FlClash`, `WireGuard`, and `ZeroTier`, plus virtual adapters such as `vEthernet`, `WSL`, `VMware`, `VirtualBox`, `Hyper-V`, and `docker`, with fallback when only virtual interfaces exist);
  - Accelerated the initial LAN broadcast round when cold-start probes encounter widespread timeouts instead of waiting the full 30 seconds.
- **Diagnostics & Local Self-Check Improvements**:
  - Fixed Windows OS version reporting in diagnostics by reading the registry (`Windows 10.0.xxxxx`) instead of emitting `0.0`;
  - Refined probe failure classification (`portRefused` and `permissionDenied`) and excluded virtual interfaces from subnet analysis;
  - Added `lanDiscoveryBlocked` and `importedOfflineInCloud` findings (100% compatible with the zero-privacy `schema: 2` allow-list) and added Windows Private network / Defender Firewall guidance with a **Rescan** button inside the local self-check card.
- **Cloud Import Filtering & Multi-Home Selection**:
  - Skipped non-LAN categories during cloud import (routers, speakers, TVs, set-top boxes, cameras, video doorbells, control panels, and locks; gateways remain importable) and excluded `control-panel` from HomeKit bridging;
  - Prompted to pick the household on this LAN when multiple homes contain importable devices, automatically removing previously imported cloud devices from other homes while preserving manually added devices;
  - Persisted `cloud_online` from Xiaomi Home import and surfaced clear "Offline in Cloud" guidance after checking higher-priority errors (missing spec, rejected token, checking, permission denied, or port 54321 refused).

Existing Rust devices and pairings carry over on upgrade.
