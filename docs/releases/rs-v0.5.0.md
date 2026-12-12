### 0.5.0 的变化

- 设置与 NAS 配对向导新增手动「发送诊断」按钮：仅在主动点击时通过 HTTPS 发送一次零隐私技术快照（仅含公开型号、属性读取状态与家庭桥错误码，绝不含自定义设备名称、房间名、实时读数值、米家设备 ID、凭据或网络地址），返回短诊断码并带有 1 分钟发送冷却限制；本地「导出」与邮件反馈方式保持不变。
- 重新导入设备时，若已保存的米家登录过期，会自动显示二维码并在扫码确认后继续完成本次导入。
- 空气净化器详情页直接展示设备支持的 PM2.5、温度、湿度与滤芯剩余寿命，待机在线时也能查看。
- 电脑休眠唤醒后会自动重置离线探测退避并重新广播发现局域网设备；设备在局域网离线时也能保存已获取的型号规格。
- 接近 149 台桥接配件上限时，优先保留已分配配件编号的设备，且无可用家庭服务的设备不再占用配件槽位；同时加固了内置 HAP HTTP 请求帧头校验。

直接升级会沿用已有的 Rust 设备与 Apple「家庭」配对。

### Changes in 0.5.0

- Added a manual "Send Report" action in Settings and the NAS setup wizard: uploads a one-time zero-privacy technical snapshot over HTTPS (public device models, property read statuses, and Home error codes only—never custom device or room names, live sensor values, Xiaomi device IDs, credentials, or addresses), returns a short diagnostic code, and enforces a 1-minute send cooldown. Local Export and email options remain available.
- Re-importing devices automatically falls back to a login QR code when a saved Xiaomi Home session has expired, continuing the import after scan confirmation.
- Air purifier detail pages show supported PM2.5, temperature, humidity, and remaining filter life directly, including while online on standby.
- Waking from sleep resets offline polling backoff and triggers LAN rediscovery; downloaded device specifications are retained even when a device is currently unreachable on the LAN.
- Near the 149-accessory bridge limit, previously assigned accessory IDs are prioritized and devices without mappable Home services no longer consume accessory slots; built-in HAP HTTP request header framing validation has also been hardened.

Existing Rust devices and pairings carry over on upgrade.
