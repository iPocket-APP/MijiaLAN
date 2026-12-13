### 0.5.1 的变化

- 顶栏设置按钮旁新增 `?`（「遇到问题？」）快捷反馈入口：支持点选问题类型（家庭配对、设备离线、控制无响应、状态显示异常、其他）并填写最多 500 字的现象描述，点击后与当前零隐私技术快照一并通过 HTTPS 发送至诊断后台并返回短诊断码。
- 双重自动脱敏与共享冷却保护：不收集任何邮箱、手机号等个人联系方式；填写内容中的配对码、Token、IP/MAC 地址、邮箱、手机号及长数字串会在本地发送前与服务端入库前自动脱敏；设置页原有的「发送诊断」按钮保持不变，并与问题反馈共享每分钟最多 1 次的发送冷却限制。

直接升级会沿用已有的 Rust 设备与 Apple「家庭」配对。

### Changes in 0.5.1

- Added a `?` ("Report an Issue") shortcut next to Settings in the top bar: pick an issue category (Home Pairing, Device Offline, Control Failed, Status Display, Other) and describe what happened (up to 500 characters) to send your note together with a zero-privacy technical snapshot over HTTPS and receive a short diagnostic code.
- Dual-layer automatic redaction and shared cooldown: no email or contact fields are collected, and any pairing codes, tokens, IP/MAC addresses, email addresses, phone numbers, or long digit sequences in free-text descriptions are redacted both before upload and on the server. "Send Report" in Settings remains available and shares the 1-minute send cooldown.

Existing Rust devices and pairings carry over on upgrade.
