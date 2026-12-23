import Foundation
import MijiaCore
import MijiaHomeKitBridge
import MijiaLAN
import MijiaSupport

extension DiagnosticReport {
    nonisolated static let reportCodeAlphabet = Set("23456789ABCDEFGHJKLMNPQRSTUVWXYZ")
    nonisolated static let savedRecordDefaultsKey = "diagnostics.saved_follow_up_record_v1"
    nonisolated static let defaultSavedRecordRetentionDays = 30

    enum FollowUpOutcome: String, Codable, Equatable, Sendable {
        case stillReproducing = "still_reproducing"
        case verifiedFixed = "verified_fixed"
    }

    struct FollowUpContext: Equatable, Sendable {
        var parentCode: String
        var outcome: FollowUpOutcome
        var previousAppVersion: String?
        var previousFindings: [String]
        var resolvedFindings: [String]

        nonisolated init(
            parentCode: String,
            outcome: FollowUpOutcome = .stillReproducing,
            previousAppVersion: String? = nil,
            previousFindings: [String] = [],
            resolvedFindings: [String] = []
        ) {
            self.parentCode = parentCode
            self.outcome = outcome
            self.previousAppVersion = previousAppVersion
            self.previousFindings = previousFindings
            self.resolvedFindings = resolvedFindings
        }
    }

    /// Zero-privacy technical baseline captured locally at submission time—never stores custom device names,
    /// room names, raw DIDs, tokens, or network addresses.
    struct BaselineSnapshot: Codable, Equatable, Sendable {
        var paired: Bool
        var deviceCount: Int
        var offlineCount: Int
        var offlineModels: [String]
        var tokenRejectedModels: [String]
        var protocolErrorModels: [String]
        var differentSubnetCount: Int
        var missingSpecCount: Int
        var missingSpecModels: [String]
        var homeFailureCount: Int
        var findingCodes: [String]

        nonisolated init(
            paired: Bool,
            deviceCount: Int,
            offlineCount: Int,
            offlineModels: [String],
            tokenRejectedModels: [String] = [],
            protocolErrorModels: [String] = [],
            differentSubnetCount: Int = 0,
            missingSpecCount: Int,
            missingSpecModels: [String],
            homeFailureCount: Int,
            findingCodes: [String]
        ) {
            self.paired = paired
            self.deviceCount = deviceCount
            self.offlineCount = offlineCount
            self.offlineModels = offlineModels
            self.tokenRejectedModels = tokenRejectedModels
            self.protocolErrorModels = protocolErrorModels
            self.differentSubnetCount = differentSubnetCount
            self.missingSpecCount = missingSpecCount
            self.missingSpecModels = missingSpecModels
            self.homeFailureCount = homeFailureCount
            self.findingCodes = findingCodes
        }

        enum CodingKeys: String, CodingKey {
            case paired, deviceCount, offlineCount, offlineModels
            case tokenRejectedModels, protocolErrorModels, differentSubnetCount
            case missingSpecCount, missingSpecModels, homeFailureCount, findingCodes
        }

        nonisolated init(from decoder: any Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            paired = try c.decode(Bool.self, forKey: .paired)
            deviceCount = try c.decode(Int.self, forKey: .deviceCount)
            offlineCount = try c.decode(Int.self, forKey: .offlineCount)
            offlineModels = try c.decodeIfPresent([String].self, forKey: .offlineModels) ?? []
            tokenRejectedModels = try c.decodeIfPresent([String].self, forKey: .tokenRejectedModels) ?? []
            protocolErrorModels = try c.decodeIfPresent([String].self, forKey: .protocolErrorModels) ?? []
            differentSubnetCount = try c.decodeIfPresent(Int.self, forKey: .differentSubnetCount) ?? 0
            missingSpecCount = try c.decode(Int.self, forKey: .missingSpecCount)
            missingSpecModels = try c.decodeIfPresent([String].self, forKey: .missingSpecModels) ?? []
            homeFailureCount = try c.decode(Int.self, forKey: .homeFailureCount)
            findingCodes = try c.decodeIfPresent([String].self, forKey: .findingCodes) ?? []
        }
    }

    struct SavedRecord: Codable, Equatable, Sendable, Identifiable {
        var id: String { code }
        var code: String
        var submittedAt: Date
        var expiresAt: String?
        var appVersion: String
        var appBuild: String
        var categoryRawValue: String?
        var baseline: BaselineSnapshot

        nonisolated init(
            code: String,
            submittedAt: Date,
            expiresAt: String? = nil,
            appVersion: String,
            appBuild: String,
            categoryRawValue: String? = nil,
            baseline: BaselineSnapshot
        ) {
            self.code = code
            self.submittedAt = submittedAt
            self.expiresAt = expiresAt
            self.appVersion = appVersion
            self.appBuild = appBuild
            self.categoryRawValue = categoryRawValue
            self.baseline = baseline
        }

        nonisolated var category: FeedbackCategory? {
            categoryRawValue.flatMap(FeedbackCategory.init(rawValue:))
        }

        nonisolated var formattedSubmittedVersion: String {
            switch (appVersion.isEmpty, appBuild.isEmpty) {
            case (false, false): "\(appVersion) (\(appBuild))"
            case (false, true): appVersion
            case (true, false): appBuild
            case (true, true): "—"
            }
        }

        nonisolated func isExpired(at now: Date = Date()) -> Bool {
            if let expiresAt, !expiresAt.isEmpty {
                let formatter = ISO8601DateFormatter()
                if let date = formatter.date(from: expiresAt) {
                    return date <= now
                }
                formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
                if let date = formatter.date(from: expiresAt) {
                    return date <= now
                }
            }
            let fallbackExpiry = submittedAt.addingTimeInterval(TimeInterval(defaultSavedRecordRetentionDays * 86_400))
            return fallbackExpiry <= now
        }
    }

    enum VerificationVerdict: Equatable, Sendable {
        case looksResolved
        case improved
        case issuesPersist
        case noTechnicalAnomalyRecorded
    }

    struct LocalVerification: Equatable, Sendable {
        var verdict: VerificationVerdict
        var previous: BaselineSnapshot
        var current: BaselineSnapshot
        var resolvedFindings: [String]
        var persistingFindings: [String]
        var newFindings: [String]
        var resolvedProtocolModels: [String]
        var persistingProtocolModels: [String]
        var checkedAt: Date

        nonisolated init(
            verdict: VerificationVerdict,
            previous: BaselineSnapshot,
            current: BaselineSnapshot,
            resolvedFindings: [String],
            persistingFindings: [String],
            newFindings: [String],
            resolvedProtocolModels: [String] = [],
            persistingProtocolModels: [String] = [],
            checkedAt: Date
        ) {
            self.verdict = verdict
            self.previous = previous
            self.current = current
            self.resolvedFindings = resolvedFindings
            self.persistingFindings = persistingFindings
            self.newFindings = newFindings
            self.resolvedProtocolModels = resolvedProtocolModels
            self.persistingProtocolModels = persistingProtocolModels
            self.checkedAt = checkedAt
        }

        var summaryText: String {
            switch verdict {
            case .looksResolved:
                var details: [String] = []
                if !resolvedProtocolModels.isEmpty {
                    let list = resolvedProtocolModels.prefix(3).joined(separator: ", ")
                    details.append(L10n.tr("\(list) 协议与读数已恢复", "\(list) protocol & readings recovered"))
                }
                if previous.offlineCount > 0, current.offlineCount == 0 {
                    details.append(L10n.tr("离线设备已恢复在线", "offline devices are back online"))
                }
                if previous.missingSpecCount > 0, current.missingSpecCount == 0 {
                    details.append(L10n.tr("设备规格已就绪", "missing specs loaded"))
                }
                if previous.homeFailureCount > 0, current.homeFailureCount == 0 {
                    details.append(L10n.tr("家庭读取错误已消除", "Home read failures cleared"))
                }
                if !previous.paired, current.paired {
                    details.append(L10n.tr("家庭桥已完成配对", "Home bridge is paired"))
                }
                if details.isEmpty, !resolvedFindings.isEmpty {
                    details.append(L10n.tr("已消除 \(resolvedFindings.count) 项异常线索", "\(resolvedFindings.count) diagnostic finding(s) cleared"))
                }
                if details.isEmpty {
                    return L10n.tr("上次报告记录的异常指标均已恢复正常。", "All technical issues recorded in the previous report have cleared.")
                }
                let joined = details.joined(separator: L10n.tr("、", ", "))
                return L10n.tr("本地复检通过：\(joined)。", "Local check passed: \(joined).")

            case .improved:
                var fixedParts: [String] = []
                if !resolvedProtocolModels.isEmpty {
                    let list = resolvedProtocolModels.prefix(3).joined(separator: ", ")
                    fixedParts.append(L10n.tr("\(list) 协议异常已修复", "\(list) protocol errors fixed"))
                } else if previous.homeFailureCount > current.homeFailureCount, current.homeFailureCount == 0 {
                    fixedParts.append(L10n.tr("家庭读取错误已消除", "Home read failures cleared"))
                } else if !resolvedFindings.isEmpty {
                    fixedParts.append(L10n.tr("已消除 \(resolvedFindings.count) 项协议异常", "\(resolvedFindings.count) protocol finding(s) cleared"))
                }
                var envParts: [String] = []
                if !current.tokenRejectedModels.isEmpty {
                    envParts.append(L10n.tr("\(current.tokenRejectedModels.count) 台需重新导入 Token", "\(current.tokenRejectedModels.count) need token re-import"))
                }
                let pureOffline = max(0, current.offlineCount - current.tokenRejectedModels.count)
                if pureOffline > 0 {
                    envParts.append(L10n.tr("\(pureOffline) 台设备断电或离线", "\(pureOffline) device(s) powered off or offline"))
                } else if current.differentSubnetCount > 0 {
                    envParts.append(L10n.tr("\(current.differentSubnetCount) 台跨网段", "\(current.differentSubnetCount) on different subnet"))
                }
                let fixedSummary = fixedParts.isEmpty
                    ? L10n.tr("核心协议异常已改善", "Core protocol issues improved")
                    : fixedParts.joined(separator: L10n.tr("、", ", "))
                let envSummary = envParts.isEmpty
                    ? L10n.tr("仅剩本地离线环境项", "only local offline items remain")
                    : envParts.joined(separator: L10n.tr("、", ", "))
                return L10n.tr("部分改善：\(fixedSummary)；当前剩余 \(envSummary)。",
                               "Improved: \(fixedSummary); remaining: \(envSummary).")

            case .issuesPersist:
                var remaining: [String] = []
                if !persistingProtocolModels.isEmpty {
                    let list = persistingProtocolModels.prefix(2).joined(separator: ", ")
                    remaining.append(L10n.tr("\(list) 协议读数异常", "\(list) protocol error"))
                }
                if !current.tokenRejectedModels.isEmpty {
                    remaining.append(L10n.tr("\(current.tokenRejectedModels.count) 台 Token 失效", "\(current.tokenRejectedModels.count) token rejected"))
                }
                let pureOffline = max(0, current.offlineCount - current.tokenRejectedModels.count)
                if pureOffline > 0 {
                    remaining.append(L10n.tr("\(pureOffline) 台离线", "\(pureOffline) offline"))
                }
                if current.missingSpecCount > 0 {
                    remaining.append(L10n.tr("\(current.missingSpecCount) 台缺规格", "\(current.missingSpecCount) missing spec"))
                }
                if current.homeFailureCount > 0 {
                    remaining.append(L10n.tr("\(current.homeFailureCount) 项家庭读取失败", "\(current.homeFailureCount) Home read failure(s)"))
                }
                if remaining.isEmpty, !persistingFindings.isEmpty {
                    remaining.append(L10n.tr("\(persistingFindings.count) 项原线索仍存在", "\(persistingFindings.count) finding(s) still active"))
                }
                if remaining.isEmpty, !current.paired {
                    remaining.append(L10n.tr("家庭桥尚未完成配对", "Home bridge not yet paired"))
                }
                let detail = remaining.isEmpty
                    ? L10n.tr("部分异常仍未消除", "some issues remain")
                    : remaining.joined(separator: L10n.tr(" · ", " · "))
                return L10n.tr("本地复检：异常仍存在（\(detail)），可关联原诊断码继续发送复检报告。",
                               "Local check: issues persist (\(detail)). Send a linked follow-up report so versions can be compared.")

            case .noTechnicalAnomalyRecorded:
                return L10n.tr("当前未检出底层离线或协议错误码；若问题已消失可点「已解决 · 清除」，若现象仍在可关联此诊断码继续发送。",
                               "No underlying offline or protocol errors detected. Click Resolved · Clear if fixed, or send a linked follow-up if the symptom persists.")
            }
        }
    }

    /// Instant, zero-network local self-check hints surfaced directly inside the `?` feedback sheet so users can fix
    /// local environment issues (expired tokens, subnet/VPN mismatch) immediately without waiting on a report.
    struct LocalEnvironmentHint: Equatable, Sendable, Identifiable {
        enum Kind: Equatable, Sendable {
            case tokenRejected(count: Int, models: [String])
            case networkIsolation(differentSubnetCount: Int, utunActive: Bool)
            case lanDiscoveryBlocked(discoveryFailed: Bool, hasOnlineDevices: Bool)
            case protocolAdaptationNeeded(models: [String])
            case noBridgeableHomeKitDevices(passiveGatewayCount: Int, skippedBluetoothCount: Int)
        }

        let kind: Kind

        var id: String {
            switch kind {
            case .tokenRejected: "tokenRejected"
            case .networkIsolation: "networkIsolation"
            case .lanDiscoveryBlocked: "lanDiscoveryBlocked"
            case .protocolAdaptationNeeded: "protocolAdaptationNeeded"
            case .noBridgeableHomeKitDevices: "noBridgeableHomeKitDevices"
            }
        }

        var symbol: String {
            switch kind {
            case .tokenRejected: "key.slash.fill"
            case .networkIsolation: "network.badge.shield.half.filled"
            case .lanDiscoveryBlocked: "dot.radiowaves.left.and.right"
            case .protocolAdaptationNeeded: "wrench.and.screwdriver.fill"
            case .noBridgeableHomeKitDevices: "info.circle.fill"
            }
        }

        var isSelfServiceActionable: Bool {
            switch kind {
            case .tokenRejected, .networkIsolation, .lanDiscoveryBlocked: true
            case .protocolAdaptationNeeded, .noBridgeableHomeKitDevices: false
            }
        }

        var title: String {
            switch kind {
            case .tokenRejected(let count, _):
                L10n.tr("\(count) 台设备 Token 已失效（可自行恢复）", "\(count) device token(s) rejected (fixable locally)")
            case .networkIsolation(_, let utun):
                utun
                    ? L10n.tr("检测到跨网段或 VPN 代理隧道", "Subnet mismatch or active VPN tunnel")
                    : L10n.tr("部分离线设备与本机不在同一网段", "Offline devices on a different subnet")
            case .lanDiscoveryBlocked(let failed, _):
                failed
                    ? L10n.tr("局域网广播发现失败", "LAN broadcast discovery failed")
                    : L10n.tr("局域网广播发现无响应", "LAN broadcast discovery received no replies")
            case .protocolAdaptationNeeded(let models):
                L10n.tr("检测到 \(models.count) 款在线型号存在协议读数异常", "\(models.count) online model(s) reported protocol errors")
            case .noBridgeableHomeKitDevices(let passiveGatewayCount, _):
                passiveGatewayCount > 0
                    ? L10n.tr("当前仅有无控制项的纯网关，无法加入「家庭」", "Only passive gateway(s) imported; none can join Home")
                    : L10n.tr("当前已导入设备均不支持加入「家庭」", "No imported devices map to Apple Home")
            }
        }

        var detail: String {
            switch kind {
            case .tokenRejected(_, let models):
                let suffix = models.isEmpty ? "" : "（\(models.prefix(2).joined(separator: ", "))）"
                return L10n.tr("设备重新配网后局域网 Token 会变更\(suffix)，重新扫码导入一次即可恢复。",
                               "Re-configuring Wi-Fi rotates a device's LAN token\(suffix). Re-import from Xiaomi Home to restore control.")
            case .networkIsolation(let diffCount, let utun):
                if diffCount > 0, utun {
                    return L10n.tr("有 \(diffCount) 台离线设备处于不同 /24 子网且本机开启了 VPN/代理网卡，建议关闭全局代理并确认连在同一路由器。",
                                   "\(diffCount) offline device(s) are on another /24 subnet while a VPN tunnel is active. Disable global VPN and check router isolation.")
                } else if diffCount > 0 {
                    return L10n.tr("有 \(diffCount) 台离线设备的历史 IP 与当前 Mac 不在同一 /24 子网，请检查访客网络/AP 隔离或点击顶栏重扫。",
                                   "\(diffCount) offline device(s) have IPs outside this Mac's /24 subnet. Check guest Wi-Fi / AP isolation or rescan the LAN.")
                } else {
                    return L10n.tr("本机开启了 VPN/代理隧道（utun），部分代理规则会拦截局域网 UDP 54321 通信。",
                                   "A VPN/proxy tunnel (utun) is active and may intercept local UDP 54321 traffic to offline devices.")
                }
            case .lanDiscoveryBlocked(let failed, let hasOnline):
                if failed {
                    return L10n.tr("无法发送局域网广播，请检查系统「本地网络」权限/防火墙和 Wi-Fi 连接后重新扫描。",
                                   "Failed to broadcast on the LAN. Check Local Network / firewall permission and Wi-Fi connection, then rescan.")
                } else if hasOnline {
                    return L10n.tr("部分设备可单播直连，但局域网广播未收到响应。请检查系统「本地网络」权限、防火墙及路由器 AP/访客隔离。",
                                   "Some devices respond directly, yet LAN broadcast discovery received no replies. Check Local Network permission, firewall, and router AP isolation.")
                } else {
                    return L10n.tr("局域网广播未收到任何响应，请检查「本地网络」权限、防火墙设置及路由器 AP/访客隔离。",
                                   "No devices replied to LAN broadcast discovery. Check Local Network permission, firewall rules, and router AP isolation.")
                }
            case .protocolAdaptationNeeded(let models):
                let list = models.prefix(3).joined(separator: ", ")
                return L10n.tr("型号 \(list) 在线但返回了固件属性错误，建议发送下方匿名诊断供后续版本适配。",
                               "Online model(s) \(list) returned firmware property errors. Send an anonymous report below for model adaptation.")
            case .noBridgeableHomeKitDevices(let passiveGatewayCount, let skippedBluetoothCount):
                if passiveGatewayCount > 0, skippedBluetoothCount > 0 {
                    return L10n.tr("已导入的纯网关没有局域网控制项，且无法代理已跳过的 \(skippedBluetoothCount) 台蓝牙 / Mesh / 网关子设备，因此家庭桥接配件数为 0。",
                                   "Imported passive gateways expose no LAN controls and cannot proxy the \(skippedBluetoothCount) skipped Bluetooth, Mesh, or gateway subdevice(s), so the Home bridge exposes 0 accessories.")
                } else if passiveGatewayCount > 0 {
                    return L10n.tr("已导入的纯网关没有局域网控制项，也无法代理蓝牙或子设备，因此家庭桥接配件数为 0。",
                                   "Imported passive gateways expose no LAN controls and cannot proxy Bluetooth or subdevices, so the Home bridge exposes 0 accessories.")
                } else if skippedBluetoothCount > 0 {
                    return L10n.tr("已导入设备没有对应的「家庭」配件类型，且已跳过的 \(skippedBluetoothCount) 台蓝牙 / Mesh / 网关子设备不支持局域网直连，因此家庭桥接配件数为 0。",
                                   "Imported devices have no matching Apple Home accessory types, and the \(skippedBluetoothCount) skipped Bluetooth, Mesh, or gateway subdevice(s) do not support direct LAN control, leaving 0 accessories in the Home bridge.")
                } else {
                    return L10n.tr("当前已导入的设备都没有对应的 Apple「家庭」配件类型，因此家庭桥接配件数为 0。",
                                   "None of the currently imported devices map to Apple Home accessory types, so the Home bridge exposes 0 accessories.")
                }
            }
        }
    }

    @MainActor
    static func localEnvironmentHints(
        model: AppModel,
        interfaces: [LocalIPv4Interface]? = nil,
        discovery: AppModel.RediscoveryEvidence? = nil
    ) -> [LocalEnvironmentHint] {
        let snapshots = Array(model.devices.snapshots.values)
        guard !snapshots.isEmpty || !model.config.devices.isEmpty else { return [] }

        var hints: [LocalEnvironmentHint] = []

        // 1. Token rejected devices: directly fixable by re-importing from Xiaomi Home.
        let rejectedSnapshots = snapshots.filter { $0.health.state == .tokenRejected }
        if !rejectedSnapshots.isEmpty {
            let models = Array(Set(rejectedSnapshots.map { sanitizeModelIdentifier($0.device.model) })).sorted()
            hints.append(LocalEnvironmentHint(kind: .tokenRejected(count: rejectedSnapshots.count, models: models)))
        }

        // 2. Network / subnet / VPN isolation and LAN broadcast discovery block when at least one non-tokenRejected device is offline.
        let nonTokenOffline = snapshots.filter { !$0.isOnline && $0.health.state != .tokenRejected }
        if !nonTokenOffline.isEmpty {
            let resolvedInterfaces = interfaces ?? (model.usesPreviewDevices ? [] : activeIPv4Interfaces())
            if !resolvedInterfaces.isEmpty {
                let net = evaluateNetworkEnvironment(devices: nonTokenOffline.map(\.device), interfaces: resolvedInterfaces)
                if net.differentSubnetCount > 0 || net.utunActive {
                    hints.append(LocalEnvironmentHint(
                        kind: .networkIsolation(differentSubnetCount: net.differentSubnetCount, utunActive: net.utunActive)
                    ))
                }
            }
            if let disc = discovery ?? (model.usesPreviewDevices ? nil : model.rediscoveryEvidence) {
                let failed = disc.outcome == "failed"
                let zeroReplies = disc.outcome == "completed" && disc.respondingDevices == 0
                if failed || zeroReplies {
                    hints.append(LocalEnvironmentHint(
                        kind: .lanDiscoveryBlocked(discoveryFailed: failed, hasOnlineDevices: snapshots.contains(where: \.isOnline))
                    ))
                }
            }
        }

        // 3. Online devices whose readable properties all failed (e.g. -9999 / -4004) or have Home read failures.
        let onlineIDs = Set(snapshots.filter(\.isOnline).map(\.id))
        let homeFailureIDs = Set(model.bridge.readFailures.map(\.deviceID)).intersection(onlineIDs)
        let protocolSnapshots = snapshots.filter { s in
            guard s.isOnline else { return false }
            if homeFailureIDs.contains(s.id) { return true }
            let readable = s.capabilities.filter(\.readable)
            guard !readable.isEmpty, !s.readings.isEmpty else { return false }
            let hasAnyValid = readable.contains { s.readings[$0.id]?.isAvailable == true }
            let hasNegativeCode = readable.contains { (s.readings[$0.id]?.code ?? 0) < 0 }
            return !hasAnyValid && hasNegativeCode
        }
        if !protocolSnapshots.isEmpty {
            let models = Array(Set(protocolSnapshots.map { sanitizeModelIdentifier($0.device.model) })).sorted()
            hints.append(LocalEnvironmentHint(kind: .protocolAdaptationNeeded(models: models)))
        }

        // 4. All imported devices have loaded specs, yet none map to Apple Home (e.g. only a passive Bluetooth gateway).
        if !model.config.devices.isEmpty,
           !model.hasPendingDeviceSpecs,
           model.supportedHomeKitDeviceCount == 0 {
            let passiveGatewayCount = model.config.devices.filter {
                model.devices.snapshots[$0.did]?.isPassiveGateway == true
            }.count
            hints.append(LocalEnvironmentHint(
                kind: .noBridgeableHomeKitDevices(
                    passiveGatewayCount: passiveGatewayCount,
                    skippedBluetoothCount: model.skippedBluetoothOrSubdeviceCount
                )
            ))
        }

        return hints
    }

    nonisolated static func normalizeReportCode(_ raw: String) -> String? {
        let cleaned = raw
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .uppercased()
            .replacingOccurrences(of: "-", with: "")
            .replacingOccurrences(of: " ", with: "")
        let body = cleaned.hasPrefix("MJ") ? String(cleaned.dropFirst(2)) : cleaned
        guard body.count == 8, body.allSatisfy({ reportCodeAlphabet.contains($0) }) else {
            return nil
        }
        let splitIndex = body.index(body.startIndex, offsetBy: 4)
        return "MJ-\(body[..<splitIndex])-\(body[splitIndex...])"
    }

    nonisolated static func isSafeVersionTag(_ raw: String) -> Bool {
        guard !raw.isEmpty, raw.count <= 32 else { return false }
        return raw.unicodeScalars.allSatisfy { scalar in
            switch scalar.value {
            case 48...57, 65...90, 97...122, 43, 45, 46, 95: true
            default: false
            }
        }
    }

    /// Compares dotted numeric components (`0.5.4` > `0.5.2`), falling back to build comparison when equal.
    nonisolated static func compareVersions(
        current: (version: String, build: String),
        recorded: (version: String, build: String)
    ) -> ComparisonResult {
        let lhsParts = current.version.split(separator: ".").map { Int($0) ?? 0 }
        let rhsParts = recorded.version.split(separator: ".").map { Int($0) ?? 0 }
        let count = max(lhsParts.count, rhsParts.count)
        for idx in 0..<count {
            let l = idx < lhsParts.count ? lhsParts[idx] : 0
            let r = idx < rhsParts.count ? rhsParts[idx] : 0
            if l != r { return l > r ? .orderedDescending : .orderedAscending }
        }
        if current.version != recorded.version, !current.version.isEmpty, !recorded.version.isEmpty {
            return current.version.compare(recorded.version, options: .numeric)
        }
        if let lb = Int(current.build), let rb = Int(recorded.build), lb != rb {
            return lb > rb ? .orderedDescending : .orderedAscending
        }
        if current.build != recorded.build, !current.build.isEmpty, !recorded.build.isEmpty {
            return current.build.compare(recorded.build, options: .numeric)
        }
        return .orderedSame
    }

    /// Distinguishes purely local environment/power findings from protocol/HomeKit adaptation findings.
    private nonisolated static let environmentOnlyFindings: Set<String> = [
        "tokenRejected",
        "deviceOffline",
        "deviceOnDifferentSubnet",
        "vpnOrTunnelInterfaceActive",
        "vpnTunnelActive",
        "lanBroadcastZeroResponses",
        "lanDiscoveryBlocked",
        "importedOfflineInCloud",
        "noConfiguredDevices",
    ]

    /// Pairing-attempt and reset findings come from in-memory user-triggered recordings that clear on app restart,
    /// so their absence in a later session must never be treated as a verified fix.
    nonisolated static func isSessionTransientFinding(_ code: String) -> Bool {
        code == "homeKitPairingAttempt"
            || code.hasPrefix("homeKitPairingAttempt:")
            || code.hasPrefix("homeKitPairingHomeResult:")
            || code == "homeKitResetOutcome"
            || code.hasPrefix("homeKitResetOutcome:")
            || code == "homeKitResetFailed"
    }

    nonisolated static func evaluateLocalFix(
        against previous: BaselineSnapshot,
        category: FeedbackCategory?,
        current: BaselineSnapshot,
        now: Date = Date()
    ) -> LocalVerification {
        let prevComparable = previous.findingCodes.filter { !isSessionTransientFinding($0) }
        let currComparable = current.findingCodes.filter { !isSessionTransientFinding($0) }
        let prevSet = Set(prevComparable)
        let currSet = Set(currComparable)
        let resolved = prevComparable.filter { !currSet.contains($0) }
        let persisting = prevComparable.filter { currSet.contains($0) }
        let added = currComparable.filter { !prevSet.contains($0) }

        let prevProtocolModels = Set(previous.protocolErrorModels)
        let currProtocolModels = Set(current.protocolErrorModels)
        let resolvedModels = previous.protocolErrorModels.filter { !currProtocolModels.contains($0) }
        let persistingModels = previous.protocolErrorModels.filter { currProtocolModels.contains($0) }
        let addedModels = current.protocolErrorModels.filter { !prevProtocolModels.contains($0) }

        let pairingWasIssue = (!previous.paired && (category == .pairing
            || previous.findingCodes.contains { $0.hasPrefix("homeKit") || $0.contains("Bonjour") }))
            || prevComparable.contains { $0.hasPrefix("homeKit") || $0.contains("Bonjour") }
        let hadDetectableIssue = !prevComparable.isEmpty
            || previous.offlineCount > 0
            || !previous.tokenRejectedModels.isEmpty
            || !previous.protocolErrorModels.isEmpty
            || previous.missingSpecCount > 0
            || previous.homeFailureCount > 0
            || pairingWasIssue

        let pairingStillBroken = pairingWasIssue && !current.paired
        let currentHasAnyFailures = !persisting.isEmpty
            || !added.isEmpty
            || current.offlineCount > 0
            || !current.tokenRejectedModels.isEmpty
            || !current.protocolErrorModels.isEmpty
            || current.missingSpecCount > 0
            || current.homeFailureCount > 0
            || pairingStillBroken

        let resolvedProtocolFindings = resolved.filter { !environmentOnlyFindings.contains($0) }
        let persistingProtocolFindings = persisting.filter { !environmentOnlyFindings.contains($0) }
        let addedProtocolFindings = added.filter { !environmentOnlyFindings.contains($0) }

        let protocolCompletelyCleared = (!resolvedModels.isEmpty || !resolvedProtocolFindings.isEmpty || (previous.homeFailureCount > 0 && current.homeFailureCount == 0))
            && persistingModels.isEmpty
            && addedModels.isEmpty
            && persistingProtocolFindings.isEmpty
            && addedProtocolFindings.isEmpty
            && current.missingSpecCount == 0
            && !pairingStillBroken

        let verdict: VerificationVerdict
        if !currentHasAnyFailures {
            verdict = hadDetectableIssue ? .looksResolved : .noTechnicalAnomalyRecorded
        } else if protocolCompletelyCleared {
            verdict = .improved
        } else {
            verdict = .issuesPersist
        }

        return LocalVerification(
            verdict: verdict,
            previous: previous,
            current: current,
            resolvedFindings: resolved,
            persistingFindings: persisting,
            newFindings: added,
            resolvedProtocolModels: resolvedModels,
            persistingProtocolModels: persistingModels,
            checkedAt: now
        )
    }

    nonisolated static func loadSavedRecord(from defaults: UserDefaults, now: Date = Date()) -> SavedRecord? {
        guard let data = defaults.data(forKey: savedRecordDefaultsKey) else { return nil }
        guard let record = try? JSONDecoder().decode(SavedRecord.self, from: data) else {
            defaults.removeObject(forKey: savedRecordDefaultsKey)
            return nil
        }
        if record.isExpired(at: now) {
            defaults.removeObject(forKey: savedRecordDefaultsKey)
            return nil
        }
        return record
    }

    nonisolated static func saveRecord(_ record: SavedRecord?, to defaults: UserDefaults) {
        if let record, let data = try? JSONEncoder().encode(record) {
            defaults.set(data, forKey: savedRecordDefaultsKey)
        } else {
            defaults.removeObject(forKey: savedRecordDefaultsKey)
        }
    }
}
