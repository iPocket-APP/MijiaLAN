import AppKit
import Darwin
import MijiaSupport
import Foundation
import MijiaCore
import MijiaHomeKitBridge
import MijiaLAN

/// The file a user attaches to a problem report: each device's health and readings, and the characteristics Home
/// currently reads as failed, which are what put a warning on an accessory tile.
///
/// Explicit allow-list: never serialize LocalDevice, tokens, IP or hardware MAC addresses, pairing keys or setup
/// codes. The generated HomeKit accessory ID is public in Bonjour and identifies only this bridge.
@MainActor
enum DiagnosticReport {
    struct Bridge {
        var status: String
        var paired: Bool
        var accessories: Int
        var keepsMacAwake: Bool
    }

    enum FeedbackCategory: String, CaseIterable, Equatable, Sendable {
        case pairing
        case offline
        case control
        case status
        case other

        var title: String {
            switch self {
            case .pairing: L10n.tr("家庭配对", "Home Pairing")
            case .offline: L10n.tr("设备离线", "Device Offline")
            case .control: L10n.tr("控制无响应", "Control Failed")
            case .status: L10n.tr("状态显示异常", "Status Display")
            case .other: L10n.tr("其他", "Other")
            }
        }
    }

    struct Feedback: Equatable, Sendable {
        nonisolated static let maxMessageCharacters = 500
        var category: FeedbackCategory?
        var message: String

        nonisolated init(category: FeedbackCategory? = nil, message: String = "") {
            self.category = category
            self.message = message
        }

        nonisolated var sanitizedMessage: String {
            DiagnosticReport.sanitizeFeedbackMessage(message)
        }

        nonisolated var isEmpty: Bool {
            category == nil && sanitizedMessage.isEmpty
        }
    }

    struct UploadReceipt: Equatable, Sendable {
        let code: String
        let expiresAt: String?
        let retentionDays: Int?
        let parentCode: String?

        nonisolated init(
            code: String,
            expiresAt: String? = nil,
            retentionDays: Int? = nil,
            parentCode: String? = nil
        ) {
            self.code = code
            self.expiresAt = expiresAt
            self.retentionDays = retentionDays
            self.parentCode = parentCode
        }
    }

    enum UploadError: LocalizedError, Equatable {
        case invalidPayload
        case invalidParentCode
        case insecureEndpoint
        case payloadTooLarge
        case rateLimited(retryAfterSeconds: Int?)
        case rejected(statusCode: Int, message: String?)
        case invalidResponse

        var errorDescription: String? {
            switch self {
            case .invalidPayload:
                L10n.tr("无法生成诊断报告", "Could not build the diagnostic report.")
            case .invalidParentCode:
                L10n.tr("关联诊断码格式不正确（应为 MJ-XXXX-XXXX）", "Invalid parent diagnostic code format (expected MJ-XXXX-XXXX).")
            case .insecureEndpoint:
                L10n.tr("诊断服务地址必须使用 HTTPS", "The diagnostics endpoint must use HTTPS.")
            case .payloadTooLarge:
                L10n.tr("诊断报告体积过大，请改用导出文件", "The diagnostic report is too large to send directly. Please export it as a file instead.")
            case .rateLimited(let seconds):
                if let seconds, seconds > 0 {
                    L10n.tr("发送过于频繁，请 \(seconds) 秒后再试", "Too many reports sent recently. Please try again in \(seconds) s.")
                } else {
                    L10n.tr("发送过于频繁，请稍后再试", "Too many reports sent recently. Please try again later.")
                }
            case .rejected(let code, let message):
                if let message, !message.isEmpty {
                    L10n.tr("服务暂时拒绝接收（\(code)）：\(message)", "Server rejected the report (\(code)): \(message)")
                } else {
                    L10n.tr("服务返回错误（HTTP \(code)）", "Server returned HTTP \(code).")
                }
            case .invalidResponse:
                L10n.tr("诊断服务返回了无法识别的响应", "Received an unexpected response from the diagnostics service.")
            }
        }
    }

    struct LocalIPv4Interface: Equatable, Sendable {
        var name: String
        var address: UInt32
        var netmask: UInt32
        var isTunnel: Bool
        var isVirtual: Bool = false
    }

    enum SubnetRelation: String, Equatable, Sendable {
        case sameSubnet
        case differentSubnet
        case noIPv4Interface
    }

    struct NetworkEnvironmentSummary: Equatable, Sendable {
        var ipv4Interfaces: Int
        var utunActive: Bool
        var multipleDeviceSubnets: Bool
        var duplicateHostCount: Int
        var subnetByDeviceID: [String: SubnetRelation]

        nonisolated var differentSubnetCount: Int {
            subnetByDeviceID.values.filter { $0 == .differentSubnet }.count
        }
    }

    nonisolated static let uploadSchemaVersion = 2
    nonisolated static let maxUploadBytes = 256 * 1024
    nonisolated static let endpointEnvKey = "MIJIALAN_DIAGNOSTICS_ENDPOINT"
    nonisolated static let endpointInfoPlistKey = "MijiaLANDiagnosticsEndpoint"
    nonisolated static let defaultUploadEndpoint = URL(string: "https://diagnostics.ipocket.xyz/api/v1/diagnostics")!

    private nonisolated static let redactionRules: [(NSRegularExpression, String)] = {
        let patterns: [(String, String)] = [
            (#"X-HM://[0-9A-Za-z]+"#, "[redacted-setup-uri]"),
            (#"(?<![0-9A-Fa-f])[0-9A-Fa-f]{32}(?![0-9A-Fa-f])"#, "[redacted-token]"),
            (#"(?<![0-9A-Fa-f:])(?:[0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}(?![0-9A-Fa-f:])"#, "[redacted-mac]"),
            (#"(?<![0-9A-Fa-f-])(?:[0-9A-Fa-f]{2}-){5}[0-9A-Fa-f]{2}(?![0-9A-Fa-f-])"#, "[redacted-mac]"),
            (#"(?<![0-9.])(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3}(?![0-9.])"#, "[redacted-ip]"),
            (#"\b(?:[0-9A-Fa-f]{1,4}:){7}[0-9A-Fa-f]{1,4}(?:%[0-9A-Za-z._-]+)?\b"#, "[redacted-ip]"),
            (#"(?<![0-9A-Fa-f:])(?:[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4}){0,5})?::[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4}){0,5}(?:%[0-9A-Za-z._-]+)?(?![0-9A-Fa-f:])"#, "[redacted-ip]"),
            (#"(?<![0-9A-Fa-f:])[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4}){0,6}::(?:%[0-9A-Za-z._-]+)?(?![0-9A-Fa-f:])"#, "[redacted-ip]"),
        ]
        return patterns.compactMap { pattern, replacement in
            (try? NSRegularExpression(pattern: pattern)).map { ($0, replacement) }
        }
    }()

    /// Strips accidental IPs, MACs, 32-hex tokens, or HomeKit setup URIs from free-form error strings.
    nonisolated static func redactSensitiveText(_ text: String) -> String {
        var current = text
        for (regex, replacement) in redactionRules {
            let range = NSRange(current.startIndex..<current.endIndex, in: current)
            current = regex.stringByReplacingMatches(in: current, options: [], range: range, withTemplate: replacement)
        }
        return current
    }

    private nonisolated static let feedbackPIIRedactionRules: [(NSRegularExpression, String)] = {
        let patterns: [(String, String)] = [
            (#"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}"#, "[redacted-email]"),
            (#"(?<!\d)\d{3}-\d{2}-\d{3}(?!\d)"#, "[redacted-setup-code]"),
            (#"(?<!\d)1[3-9]\d[\s-]\d{4}[\s-]\d{4}(?!\d)"#, "[redacted-number]"),
            (#"(?<!\d)\d{8,}(?!\d)"#, "[redacted-id]"),
        ]
        return patterns.compactMap { pattern, replacement in
            (try? NSRegularExpression(pattern: pattern)).map { ($0, replacement) }
        }
    }()

    /// Normalizes and scrubs user-typed problem descriptions so accidental IPs, tokens, setup codes,
    /// email addresses, phone numbers, or cloud account/device IDs never leave the Mac.
    nonisolated static func sanitizeFeedbackMessage(_ raw: String) -> String {
        let unifiedNewlines = raw
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
            .replacingOccurrences(of: "\t", with: " ")
        var filtered = String()
        filtered.reserveCapacity(unifiedNewlines.count)
        for scalar in unifiedNewlines.unicodeScalars {
            if scalar == "\n" || (scalar.value >= 32 && scalar.value != 127) {
                filtered.unicodeScalars.append(scalar)
            }
        }
        var collapsed = filtered
        while collapsed.contains("\n\n\n") {
            collapsed = collapsed.replacingOccurrences(of: "\n\n\n", with: "\n\n")
        }
        let trimmed = String(collapsed.trimmingCharacters(in: .whitespacesAndNewlines).prefix(Feedback.maxMessageCharacters))
        guard !trimmed.isEmpty else { return "" }

        var current = redactSensitiveText(trimmed)
        for (regex, replacement) in feedbackPIIRedactionRules {
            let range = NSRange(current.startIndex..<current.endIndex, in: current)
            current = regex.stringByReplacingMatches(in: current, options: [], range: range, withTemplate: replacement)
        }
        return current
    }

    static func json(model: AppModel, lan: [String: LANDeviceDiagnostics] = [:],
                     pairing: HomeKitBridgeController.PairingDiagnostics? = nil,
                     exportDiscovery: AppModel.RediscoveryEvidence? = nil) -> Data? {
        let snapshots = Array(model.devices.snapshots.values)
        return json(snapshots: snapshots, retryStates: model.devices.retryStates,
                    hidden: model.store.hiddenDeviceIds, failures: model.bridge.readFailures,
                    bridge: Bridge(status: String(describing: model.bridge.status), paired: model.bridge.isPaired,
                                   accessories: model.bridge.exposedDeviceCount, keepsMacAwake: model.bridge.keepsMacAwake),
                    revisions: (model.devices.structureRevision, model.devices.valuesRevision),
                    commands: model.devices.commandLog, lan: lan,
                    home: Dictionary(uniqueKeysWithValues: snapshots.compactMap { s in model.bridge.publishedServices(for: s.id).map { (s.id, $0) } }),
                    excludedServices: model.bridge.excludedServices, pairing: pairing,
                    discovery: model.rediscoveryEvidence, exportDiscovery: exportDiscovery,
                    configuredDevices: model.config.devices,
                    interfaces: model.usesPreviewDevices ? nil : activeIPv4Interfaces())
    }

    static func json(snapshots: [DeviceSnapshot], retryStates: [String: ProbeRetryState], hidden: Set<String>,
                     failures: [HomeKitBridgeController.ReadFailure], bridge: Bridge,
                     revisions: (structure: UInt64, values: UInt64), now: Date = Date(),
                     commands: [String: [DeviceCommandRecord]] = [:], lan: [String: LANDeviceDiagnostics] = [:],
                     home: [String: [HomeKitBridgeController.PublishedService]] = [:],
                     excludedServices: [String: Set<String>] = [:],
                     pairing: HomeKitBridgeController.PairingDiagnostics? = nil,
                     discovery: AppModel.RediscoveryEvidence? = nil,
                     exportDiscovery: AppModel.RediscoveryEvidence? = nil,
                     configuredDevices: [LocalDevice] = [],
                     interfaces: [LocalIPv4Interface]? = nil) -> Data? {
        let failuresByDevice = Dictionary(grouping: failures, by: \.deviceID)
        let exportMatches = exportDiscovery?.matchingDeviceIDs.map { Set($0) }
        let addressChanges = Set(exportDiscovery?.addressChangedDeviceIDs ?? [])
        let allDevices = configuredDevices.isEmpty ? snapshots.map(\.device) : configuredDevices
        let localNet = interfaces.map { evaluateNetworkEnvironment(devices: allDevices, interfaces: $0) }
        let rows: [[String: Any]] = snapshots.sorted { $0.id < $1.id }.map { s in
            var row: [String: Any] = [
                "did": s.id, "model": s.device.model, "name": s.device.name, "health": String(describing: s.health.state),
                "homeIncluded": !hidden.contains(s.id),
                // False: no control maps to a Home service, so the bridge leaves the device out whatever the switch says.
                "homeKitSupported": CapabilityHomeKitMapper.mapsToHome(s),
                "readings": s.capabilities.filter(\.readable).map { c -> [String: Any] in
                    var entry: [String: Any] = ["id": c.id, "name": c.title]
                    if let reading = s.readings[c.id] {
                        entry["value"] = reading.value?.compactJSONString
                        entry["code"] = reading.code
                        entry["error"] = reading.error
                        entry["updatedAt"] = reading.updatedAt?.ISO8601Format()
                        entry["validation"] = jsonObject(reading.validation)
                    }
                    return entry
                },
                "homeKitReadFailures": (failuresByDevice[s.id] ?? []).map {
                    ["service": $0.service, "characteristic": $0.characteristic, "source": $0.source, "status": $0.status]
                },
            ]
            // The spec's public identifier, enough to reproduce the Home mapping for this model.
            row["specType"] = s.schema.type
            if s.schema.isBluetoothGattOnly {
                row["bluetoothGattOnly"] = true
            }
            row["lastError"] = s.health.lastError
            row["lastSeen"] = s.health.lastSeen?.ISO8601Format()
            if let retry = retryStates[s.id] {
                row["retryFailures"] = retry.consecutiveFailures
                row["nextRetryAt"] = retry.nextRetryAt?.ISO8601Format()
                row["isProbing"] = retry.isProbing
            }
            // Settings selected on the Mac and not sent until an action runs, such as a kettle's next menu.
            row["prepared"] = Dictionary(uniqueKeysWithValues: s.prepared.map { ($0.key, $0.value.compactJSONString) })
            row["commands"] = (commands[s.id] ?? []).map(commandRow)
            if let device = lan[s.id] {
                addLANEvidence(device, to: &row)
            }
            row["exportDiscoveryMatched"] = exportMatches?.contains(s.id)
            if let services = home[s.id] {
                row["home"] = ["services": services.map(serviceRow), "excluded": (excludedServices[s.id] ?? []).sorted()]
            }
            return row
        }
        let snapshotIDs = Set(snapshots.map(\.id))
        let withoutSnapshot: [[String: Any]] = configuredDevices.filter { !snapshotIDs.contains($0.did) }
            .sorted { $0.did < $1.did }.map { device in
                var row: [String: Any] = ["did": device.did, "model": device.model, "name": device.name]
                row["specType"] = device.specType
                row["exportDiscoveryMatched"] = exportMatches?.contains(device.did)
                if let evidence = lan[device.did] { addLANEvidence(evidence, to: &row) }
                return row
            }
        let info = Bundle.main.infoDictionary
        var output: [String: Any] = [
            "schemaVersion": 3,
            "recordedAt": now.ISO8601Format(),
            "app": ["version": info?["CFBundleShortVersionString"] as? String ?? "", "build": info?["CFBundleVersion"] as? String ?? ""],
            "macOS": ProcessInfo.processInfo.operatingSystemVersionString,
            "language": L10n.isEnglish ? "en" : "zh-Hans",
            "bridge": bridge.status, "accessories": bridge.accessories, "paired": bridge.paired,
            "keepsMacAwake": bridge.keepsMacAwake,
            "structureRevision": revisions.structure, "valuesRevision": revisions.values,
            "findings": (pairing.map { homeKitFindings($0, paired: bridge.paired) } ?? [])
                + findings(snapshots: snapshots, failures: failuresByDevice, commands: commands, lan: lan, home: home,
                           discoveryMatched: exportMatches, addressesChanged: addressChanges,
                           subnetByDeviceID: localNet?.subnetByDeviceID ?? [:]),
            "devices": rows,
            "configuredDevicesWithoutSnapshot": withoutSnapshot,
        ]
        output["homeKitPairing"] = jsonObject(pairing)
        output["lanDiscovery"] = jsonObject(discovery)
        output["lanExportDiscovery"] = jsonObject(exportDiscovery)
        return try? JSONSerialization.data(withJSONObject: output, options: [.prettyPrinted, .sortedKeys])
    }

    static func uploadJSON(
        model: AppModel,
        lan: [String: LANDeviceDiagnostics] = [:],
        pairing: HomeKitBridgeController.PairingDiagnostics? = nil,
        discovery: AppModel.RediscoveryEvidence? = nil,
        interfaces: [LocalIPv4Interface]? = nil,
        feedback: Feedback? = nil,
        followUp: FollowUpContext? = nil
    ) -> Data? {
        let bridgeLabel: String = switch model.bridge.status {
        case .stopped: "stopped"
        case .waitingForDevices: "waitingForDevices"
        case .starting: "starting"
        case .running: "running"
        case .failed(let reason): "failed: \(redactSensitiveText(reason))"
        }
        let snapshots = Array(model.devices.snapshots.values)
        let snapshotIDs = Set(snapshots.map(\.id))
        let missing = model.config.devices.filter { !snapshotIDs.contains($0.did) }
        let home = Dictionary(uniqueKeysWithValues: snapshots.compactMap { s in
            model.bridge.publishedServices(for: s.id).map { (s.id, $0) }
        })
        let omitted = Dictionary(uniqueKeysWithValues: model.bridge.serviceLimitWarnings.map {
            ($0.id, $0.omittedServiceCount)
        })
        let activeInterfaces = interfaces ?? (model.usesPreviewDevices ? nil : activeIPv4Interfaces())
        return uploadJSON(
            snapshots: snapshots, retryStates: model.devices.retryStates,
            hidden: model.store.hiddenDeviceIds, failures: model.bridge.readFailures,
            bridge: Bridge(status: bridgeLabel, paired: model.bridge.isPaired,
                           accessories: model.bridge.exposedDeviceCount, keepsMacAwake: model.bridge.keepsMacAwake),
            withoutSpecs: missing,
            skipped: model.config.skipped,
            commands: model.devices.commandLog,
            lan: lan,
            home: home,
            excludedServices: model.bridge.excludedServices,
            omittedServiceCounts: omitted,
            pairing: pairing,
            discovery: discovery ?? model.rediscoveryEvidence,
            interfaces: activeInterfaces,
            feedback: feedback,
            followUp: followUp,
            appVersionOverride: model.currentAppVersionPair
        )
    }

    static func captureBaseline(
        model: AppModel,
        lan: [String: LANDeviceDiagnostics] = [:],
        pairing: HomeKitBridgeController.PairingDiagnostics? = nil,
        discovery: AppModel.RediscoveryEvidence? = nil,
        interfaces: [LocalIPv4Interface]? = nil
    ) -> BaselineSnapshot {
        let snapshots = Array(model.devices.snapshots.values)
        let snapshotIDs = Set(snapshots.map(\.id))
        let missing = model.config.devices.filter { !snapshotIDs.contains($0.did) }
        let home = Dictionary(uniqueKeysWithValues: snapshots.compactMap { s in
            model.bridge.publishedServices(for: s.id).map { (s.id, $0) }
        })
        let activeInterfaces = interfaces ?? (model.usesPreviewDevices ? nil : activeIPv4Interfaces())
        return captureBaseline(
            snapshots: snapshots,
            failures: model.bridge.readFailures,
            paired: model.bridge.isPaired,
            withoutSpecs: missing,
            commands: model.devices.commandLog,
            lan: lan,
            home: home,
            pairing: pairing,
            discovery: discovery ?? model.rediscoveryEvidence,
            interfaces: activeInterfaces
        )
    }

    static func captureBaseline(
        snapshots: [DeviceSnapshot],
        failures: [HomeKitBridgeController.ReadFailure],
        paired: Bool,
        withoutSpecs: [LocalDevice] = [],
        commands: [String: [DeviceCommandRecord]] = [:],
        lan: [String: LANDeviceDiagnostics] = [:],
        home: [String: [HomeKitBridgeController.PublishedService]] = [:],
        pairing: HomeKitBridgeController.PairingDiagnostics? = nil,
        discovery: AppModel.RediscoveryEvidence? = nil,
        interfaces: [LocalIPv4Interface]? = nil
    ) -> BaselineSnapshot {
        let sortedSnapshots = snapshots.sorted {
            ($0.device.model, $0.schema.type, $0.id) < ($1.device.model, $1.schema.type, $1.id)
        }
        let sortedMissing = withoutSpecs.sorted {
            ($0.model, $0.specType ?? "", $0.did) < ($1.model, $1.specType ?? "", $1.did)
        }
        let allConfiguredDevices = sortedSnapshots.map(\.device) + sortedMissing
        let networkSummary = interfaces.map { evaluateNetworkEnvironment(devices: allConfiguredDevices, interfaces: $0) }
        let failuresByDevice = Dictionary(grouping: failures, by: \.deviceID)
        let discoveryMatches = discovery?.matchingDeviceIDs.map(Set.init)
        let addressChanges = Set(discovery?.addressChangedDeviceIDs ?? [])
        let rawFindings = findings(
            snapshots: sortedSnapshots, failures: failuresByDevice, commands: commands,
            lan: lan, home: home, discoveryMatched: discoveryMatches, addressesChanged: addressChanges,
            subnetByDeviceID: networkSummary?.subnetByDeviceID ?? [:]
        )
        let offlineSnapshots = sortedSnapshots.filter { !$0.isOnline }
        let hasOfflineOrMissing = !offlineSnapshots.isEmpty || !sortedMissing.isEmpty
        let hasNonTokenOffline = offlineSnapshots.contains { $0.health.state != .tokenRejected }
        let codes = uploadFindingCodes(
            rawFindings: rawFindings,
            pairing: pairing,
            paired: paired,
            networkSummary: networkSummary,
            discovery: discovery,
            hasOfflineOrMissingDevices: hasOfflineOrMissing,
            hasNonTokenOfflineDevices: hasNonTokenOffline,
            hasAnyConfiguredDevices: !allConfiguredDevices.isEmpty
        )
        let offlineModels = Array(Set(offlineSnapshots.map { sanitizeModelIdentifier($0.device.model) })).sorted()
        let tokenRejectedModels = Array(Set(
            sortedSnapshots.filter { $0.health.state == .tokenRejected }.map { sanitizeModelIdentifier($0.device.model) }
        )).sorted()
        let onlineFailureIDs = Set(failures.map(\.deviceID))
        let protocolErrorModels = Array(Set(
            sortedSnapshots.filter { s in
                guard s.isOnline else { return false }
                if onlineFailureIDs.contains(s.id) { return true }
                let readable = s.capabilities.filter(\.readable)
                guard !readable.isEmpty, !s.readings.isEmpty else { return false }
                let hasValid = readable.contains { s.readings[$0.id]?.isAvailable == true }
                let hasNegative = readable.contains { (s.readings[$0.id]?.code ?? 0) < 0 }
                return !hasValid && hasNegative
            }.map { sanitizeModelIdentifier($0.device.model) }
        )).sorted()
        let missingModels = Array(Set(sortedMissing.map { sanitizeModelIdentifier($0.model) })).sorted()
        return BaselineSnapshot(
            paired: paired,
            deviceCount: sortedSnapshots.count + sortedMissing.count,
            offlineCount: offlineSnapshots.count,
            offlineModels: Array(offlineModels.prefix(32)),
            tokenRejectedModels: Array(tokenRejectedModels.prefix(32)),
            protocolErrorModels: Array(protocolErrorModels.prefix(32)),
            differentSubnetCount: networkSummary?.differentSubnetCount ?? 0,
            missingSpecCount: sortedMissing.count,
            missingSpecModels: Array(missingModels.prefix(32)),
            homeFailureCount: failures.count,
            findingCodes: codes
        )
    }

    nonisolated static func parseIPv4Address(_ host: String) -> UInt32? {
        let trimmed = host.trimmingCharacters(in: .whitespacesAndNewlines)
        let parts = trimmed.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return nil }
        var value: UInt32 = 0
        for part in parts {
            guard let octet = UInt8(part) else { return nil }
            value = (value << 8) | UInt32(octet)
        }
        return value == 0 ? nil : value
    }

    nonisolated private static func isRoutableLocalIPv4(_ address: UInt32) -> Bool {
        UDPMiioTransport.isRoutableLocalIPv4(address)
    }

    /// Reads active local IPv4 interface masks in memory to compute zero-privacy subnet relationships.
    /// Raw IP addresses and interface names are never serialized.
    nonisolated static func activeIPv4Interfaces() -> [LocalIPv4Interface] {
        var pointer: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&pointer) == 0, let first = pointer else { return [] }
        defer { freeifaddrs(first) }

        var result: [LocalIPv4Interface] = []
        var cursor: UnsafeMutablePointer<ifaddrs>? = first
        while let current = cursor {
            defer { cursor = current.pointee.ifa_next }
            let flags = Int32(current.pointee.ifa_flags)
            guard (flags & IFF_UP) != 0,
                  (flags & IFF_RUNNING) != 0,
                  (flags & IFF_LOOPBACK) == 0,
                  let addrPtr = current.pointee.ifa_addr,
                  addrPtr.pointee.sa_family == sa_family_t(AF_INET) else {
                continue
            }
            let addrIn = addrPtr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee }
            let ip = UInt32(bigEndian: addrIn.sin_addr.s_addr)
            guard isRoutableLocalIPv4(ip) else { continue }

            let mask: UInt32
            if let maskPtr = current.pointee.ifa_netmask, maskPtr.pointee.sa_family == sa_family_t(AF_INET) {
                let maskIn = maskPtr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee }
                let rawMask = UInt32(bigEndian: maskIn.sin_addr.s_addr)
                mask = rawMask == 0 ? 0xFFFF_FF00 : rawMask
            } else {
                mask = 0xFFFF_FF00
            }

            let name = String(cString: current.pointee.ifa_name)
            let isTunnel = UDPMiioTransport.isTunnelInterfaceName(name, flags: flags)
            let isVirtual = UDPMiioTransport.isVirtualInterfaceName(name)
            result.append(LocalIPv4Interface(name: name, address: ip, netmask: mask, isTunnel: isTunnel, isVirtual: isVirtual))
        }
        return result
    }

    nonisolated static func evaluateNetworkEnvironment(
        devices: [LocalDevice],
        interfaces: [LocalIPv4Interface]
    ) -> NetworkEnvironmentSummary {
        let nonTunnel = interfaces.filter { !$0.isTunnel }
        let physical = nonTunnel.filter { !$0.isVirtual }
        let lanInterfaces = physical.isEmpty ? nonTunnel : physical
        let utunActive = interfaces.contains { $0.isTunnel }
        var validHosts: [UInt32] = []
        var subnetByDeviceID: [String: SubnetRelation] = [:]

        for device in devices {
            guard let ip = parseIPv4Address(device.host) else { continue }
            validHosts.append(ip)
            if lanInterfaces.isEmpty {
                subnetByDeviceID[device.did] = .noIPv4Interface
            } else if lanInterfaces.contains(where: { (ip & $0.netmask) == ($0.address & $0.netmask) }) {
                subnetByDeviceID[device.did] = .sameSubnet
            } else {
                subnetByDeviceID[device.did] = .differentSubnet
            }
        }

        let slash24Prefixes = Set(validHosts.map { $0 & 0xFFFF_FF00 })
        let duplicateHostCount = max(0, validHosts.count - Set(validHosts).count)
        return NetworkEnvironmentSummary(
            ipv4Interfaces: Set(lanInterfaces.map(\.name)).count,
            utunActive: utunActive,
            multipleDeviceSubnets: slash24Prefixes.count > 1,
            duplicateHostCount: duplicateHostCount,
            subnetByDeviceID: subnetByDeviceID
        )
    }

    nonisolated private static func isSafeModelToken(_ text: String) -> Bool {
        guard !text.isEmpty, text.count <= 96 else { return false }
        return text.unicodeScalars.allSatisfy { scalar in
            switch scalar.value {
            case 48...57, 65...90, 97...122, 45, 46, 95: true
            default: false
            }
        }
    }

    nonisolated static func sanitizeModelIdentifier(_ raw: String) -> String {
        let scrubbed = redactSensitiveText(raw.trimmingCharacters(in: .whitespacesAndNewlines))
        var cleaned = ""
        cleaned.reserveCapacity(min(96, scrubbed.count))
        for scalar in scrubbed.unicodeScalars {
            switch scalar.value {
            case 48...57, 65...90, 97...122, 45, 46, 95:
                cleaned.unicodeScalars.append(scalar)
            default:
                cleaned.append("_")
            }
            if cleaned.count >= 96 { break }
        }
        if cleaned.isEmpty || containsUnredactedSecret(cleaned) {
            return "unknown_model"
        }
        return cleaned
    }

    nonisolated private static func sanitizeBridgeStatus(_ raw: String) -> String {
        if raw.hasPrefix("running(") { return "running" }
        return redactSensitiveText(raw)
    }

    nonisolated private static func isSafeEnumToken(_ text: String, allowColon: Bool = false) -> Bool {
        guard !text.isEmpty, text.count <= (allowColon ? 80 : 48) else { return false }
        return text.unicodeScalars.allSatisfy { scalar in
            switch scalar.value {
            case 48...57, 65...90, 97...122, 45, 46, 95: true
            case 58: allowColon
            default: false
            }
        }
    }

    nonisolated private static func sanitizeCommandErrorCode(_ raw: String) -> String? {
        var current = redactSensitiveText(raw)
            .replacingOccurrences(of: "\r", with: " ")
            .replacingOccurrences(of: "\n", with: " ")
            .replacingOccurrences(of: "\t", with: " ")
        for (regex, replacement) in feedbackPIIRedactionRules {
            let range = NSRange(current.startIndex..<current.endIndex, in: current)
            current = regex.stringByReplacingMatches(in: current, options: [], range: range, withTemplate: replacement)
        }
        let trimmed = String(current.trimmingCharacters(in: .whitespacesAndNewlines).prefix(128))
        return trimmed.isEmpty ? nil : trimmed
    }

    private static let genericFindingKinds: Set<String> = ["deviceNotOnline", "homeReadFailures", "readFailures"]

    private static func uploadFindingCodes(
        rawFindings: [[String: Any]],
        pairing: HomeKitBridgeController.PairingDiagnostics?,
        paired: Bool,
        networkSummary: NetworkEnvironmentSummary?,
        discovery: AppModel.RediscoveryEvidence? = nil,
        hasOfflineOrMissingDevices: Bool,
        hasNonTokenOfflineDevices: Bool = false,
        hasAnyConfiguredDevices: Bool
    ) -> [String] {
        var codes: [String] = []
        var seen: Set<String> = []
        func appendCode(_ raw: String) {
            guard isSafeEnumToken(raw, allowColon: true), !containsUnredactedSecret(raw), seen.insert(raw).inserted else { return }
            codes.append(raw)
        }

        if let pairing {
            for item in homeKitFindings(pairing, paired: paired) {
                guard let kind = item["kind"] as? String else { continue }
                let detail = (item["stage"] as? String)
                    ?? (item["reason"] as? String)
                    ?? (item["outcome"] as? String)
                    ?? (item["homeResult"] as? String)
                if let detail, isSafeEnumToken(detail) {
                    appendCode("\(kind):\(detail)")
                } else {
                    appendCode(kind)
                }
                // Preserve user-recorded Home app outcome alongside the server-side pairing stage.
                if kind == "homeKitPairingAttempt",
                   let homeResult = item["homeResult"] as? String,
                   isSafeEnumToken(homeResult) {
                    appendCode("homeKitPairingHomeResult:\(homeResult)")
                }
            }
        }

        if let networkSummary {
            if networkSummary.ipv4Interfaces == 0, hasAnyConfiguredDevices {
                appendCode("noLocalIPv4Interface")
            }
            if networkSummary.utunActive, hasOfflineOrMissingDevices {
                appendCode("vpnTunnelActive")
            }
        }
        if hasNonTokenOfflineDevices, let discovery,
           discovery.outcome == "failed" || (discovery.outcome == "completed" && discovery.respondingDevices == 0) {
            appendCode("lanDiscoveryBlocked")
        }

        for item in rawFindings {
            guard let kind = item["kind"] as? String, !genericFindingKinds.contains(kind) else { continue }
            appendCode(kind)
        }
        return Array(codes.prefix(32))
    }

    nonisolated private static func containsUnredactedSecret(_ text: String) -> Bool {
        let range = NSRange(text.startIndex..<text.endIndex, in: text)
        return redactionRules.contains { regex, _ in regex.firstMatch(in: text, options: [], range: range) != nil }
    }

    nonisolated private static func readingValueKind(_ value: JSONValue?) -> String {
        guard let value else { return "none" }
        return switch value {
        case .bool: "bool"
        case .number: "number"
        case .string: "string"
        case .array: "array"
        case .object: "object"
        case .null: "null"
        }
    }

    nonisolated private static func isUnreadBlankReading(_ reading: DeviceReading?) -> Bool {
        guard let reading else { return true }
        return reading.value == nil && reading.code == nil && reading.error == nil && reading.validation == nil
    }

    /// Zero-privacy network upload payload: strips custom device/room names, live sensor/state values,
    /// activity timestamps, local port numbers, OS build/language fingerprints, and cloud device IDs (`did`).
    static func uploadJSON(
        snapshots: [DeviceSnapshot], retryStates: [String: ProbeRetryState], hidden: Set<String>,
        failures: [HomeKitBridgeController.ReadFailure], bridge: Bridge,
        withoutSpecs: [LocalDevice] = [],
        skipped: [SkippedDevice] = [],
        commands: [String: [DeviceCommandRecord]] = [:],
        lan: [String: LANDeviceDiagnostics] = [:],
        home: [String: [HomeKitBridgeController.PublishedService]] = [:],
        excludedServices: [String: Set<String>] = [:],
        omittedServiceCounts: [String: Int] = [:],
        pairing: HomeKitBridgeController.PairingDiagnostics? = nil,
        discovery: AppModel.RediscoveryEvidence? = nil,
        interfaces: [LocalIPv4Interface]? = nil,
        feedback: Feedback? = nil,
        followUp: FollowUpContext? = nil,
        appVersionOverride: (version: String, build: String)? = nil
    ) -> Data? {
        let sortedSnapshots = snapshots.sorted {
            ($0.device.model, $0.schema.type, $0.id) < ($1.device.model, $1.schema.type, $1.id)
        }
        let sortedMissing = withoutSpecs.sorted {
            ($0.model, $0.specType ?? "", $0.did) < ($1.model, $1.specType ?? "", $1.did)
        }
        var anonymousIDs: [String: String] = [:]
        var nextOrdinal = 1
        for did in sortedSnapshots.map(\.id) + sortedMissing.map(\.did) where anonymousIDs[did] == nil {
            anonymousIDs[did] = "device-\(nextOrdinal)"
            nextOrdinal += 1
        }

        let allConfiguredDevices = sortedSnapshots.map(\.device) + sortedMissing
        let networkSummary = interfaces.map { evaluateNetworkEnvironment(devices: allConfiguredDevices, interfaces: $0) }

        let failuresByDevice = Dictionary(grouping: failures, by: \.deviceID)
        let discoveryMatches = discovery?.matchingDeviceIDs.map(Set.init)
        let addressChanges = Set(discovery?.addressChangedDeviceIDs ?? [])
        let rawFindings = findings(
            snapshots: sortedSnapshots, failures: failuresByDevice, commands: commands,
            lan: lan, home: home, discoveryMatched: discoveryMatches, addressesChanged: addressChanges,
            subnetByDeviceID: networkSummary?.subnetByDeviceID ?? [:]
        )
        let findingsByDid = Dictionary(grouping: rawFindings) { $0["did"] as? String ?? "" }

        let rows: [[String: Any]] = sortedSnapshots.map { s in
            let readableCaps = s.capabilities.filter(\.readable)
            let unreadCount = readableCaps.filter { isUnreadBlankReading(s.readings[$0.id]) }.count
            // Offline devices often carry dozens of unread `valueKind: "none"` slots; fold blank slots while
            // preserving any property that ever returned a value, error code, or validation failure.
            let reportedCaps = s.isOnline
                ? Array(readableCaps.prefix(120))
                : Array(readableCaps.filter { !isUnreadBlankReading(s.readings[$0.id]) }.prefix(120))

            let deviceFailures = failuresByDevice[s.id] ?? []
            let reportedFailures: [HomeKitBridgeController.ReadFailure]
            let foldedOfflineFailureCount: Int
            if s.isOnline {
                reportedFailures = Array(deviceFailures.prefix(60))
                foldedOfflineFailureCount = 0
            } else {
                foldedOfflineFailureCount = deviceFailures.filter { $0.status == -70402 }.count
                reportedFailures = Array(deviceFailures.filter { $0.status != -70402 }.prefix(60))
            }

            var row: [String: Any] = [
                "id": anonymousIDs[s.id] ?? "device-0",
                "model": sanitizeModelIdentifier(s.device.model),
                "health": redactSensitiveText(String(describing: s.health.state)),
                "homeIncluded": !hidden.contains(s.id),
                "homeKitSupported": CapabilityHomeKitMapper.mapsToHome(s),
                "readableCount": min(1000, readableCaps.count),
                "unreadCount": min(1000, unreadCount),
                "readings": reportedCaps.map { c -> [String: Any] in
                    let reading = s.readings[c.id]
                    var entry: [String: Any] = [
                        "id": String(redactSensitiveText(c.id).prefix(64)),
                        "name": String(redactSensitiveText(c.title).prefix(128)),
                        "valueKind": readingValueKind(reading?.value),
                    ]
                    if let reading {
                        entry["code"] = reading.code
                        if let error = reading.error {
                            entry["error"] = String(redactSensitiveText(error).prefix(512))
                        }
                        if let reason = reading.validation?.reason.rawValue {
                            entry["validationReason"] = reason
                        }
                    }
                    return entry
                },
                "homeKitReadFailures": reportedFailures.map {
                    [
                        "service": String(redactSensitiveText($0.service).prefix(64)),
                        "characteristic": String(redactSensitiveText($0.characteristic).prefix(64)),
                        "source": String(redactSensitiveText($0.source).prefix(128)),
                        "status": $0.status,
                    ]
                },
            ]
            if foldedOfflineFailureCount > 0 {
                row["offlineReadFailureCount"] = min(1000, foldedOfflineFailureCount)
            }
            row["specType"] = String(redactSensitiveText(s.schema.type).prefix(200))

            var protoDict: [String: Any] = [
                "specAccess": s.schema.diagnosticSpecAccess(model: s.device.model),
            ]
            if let pid = s.device.cloudPid, (0...65535).contains(pid) {
                protoDict["cloudPid"] = pid
            }
            if let via = s.device.addedVia, ["cloud", "manual"].contains(via) {
                protoDict["addedVia"] = via
            }
            row["protocol"] = protoDict

            var perDeviceSeen: Set<String> = []
            let perDeviceFindings: [String] = (findingsByDid[s.id] ?? []).compactMap { item in
                guard let kind = item["kind"] as? String,
                      !genericFindingKinds.contains(kind),
                      isSafeEnumToken(kind, allowColon: true),
                      !containsUnredactedSecret(kind),
                      perDeviceSeen.insert(kind).inserted else {
                    return nil
                }
                return kind
            }
            if !perDeviceFindings.isEmpty {
                row["findings"] = Array(perDeviceFindings.prefix(16))
            }

            if let lastError = s.health.lastError {
                row["lastError"] = String(redactSensitiveText(lastError).prefix(512))
            }
            if let retry = retryStates[s.id] {
                row["retryFailures"] = retry.consecutiveFailures
                row["isProbing"] = retry.isProbing
            }

            var lanDict: [String: Any] = [:]
            if let deviceLan = lan[s.id] {
                if let method = deviceLan.readMethod, ["get_properties", "legacyMiio"].contains(method) {
                    lanDict["readMethod"] = method
                }
                if let fw = deviceLan.firmware {
                    let cleanFw = String(redactSensitiveText(fw).trimmingCharacters(in: .whitespacesAndNewlines).prefix(64))
                    if !cleanFw.isEmpty { lanDict["firmware"] = cleanFw }
                }
                if let probeKind = (deviceLan.exportProbe ?? deviceLan.lastProbe)?.failure?.kind.rawValue,
                   isSafeEnumToken(probeKind) {
                    lanDict["probeFailure"] = probeKind
                }
                if let link = deviceLan.link {
                    lanDict["reads"] = min(10_000_000, max(0, link.reads))
                    lanDict["failures"] = min(10_000_000, max(0, link.failures))
                    lanDict["timeouts"] = min(10_000_000, max(0, link.timeouts))
                }
                if let ep = deviceLan.endpoint {
                    lanDict["batchLimit"] = min(64, max(1, ep.batchLimit))
                    lanDict["suppressedProperties"] = min(500, max(0, ep.suppressedProperties))
                    lanDict["backoffSeconds"] = min(86_400, max(0, ep.backoffSeconds))
                }
            }
            if let matched = discoveryMatches?.contains(s.id) {
                lanDict["discoveryMatched"] = matched
            }
            if let relation = networkSummary?.subnetByDeviceID[s.id] {
                lanDict["subnetRelation"] = relation.rawValue
            }
            if !lanDict.isEmpty {
                row["lan"] = lanDict
            }

            if let services = home[s.id] {
                var homeDict: [String: Any] = [
                    "services": services.prefix(100).map { svc -> [String: Any] in
                        let cleanType = String(redactSensitiveText(svc.type).trimmingCharacters(in: .whitespacesAndNewlines).prefix(48))
                        let sources = Array(svc.characteristics.map {
                            String(redactSensitiveText($0.source).trimmingCharacters(in: .whitespacesAndNewlines).prefix(96))
                        }.filter { !$0.isEmpty }.prefix(32))
                        return [
                            "type": cleanType.isEmpty ? "Unknown" : cleanType,
                            "primary": svc.isPrimary,
                            "sources": sources,
                        ]
                    },
                ]
                if let excludedCount = excludedServices[s.id]?.count, excludedCount > 0 {
                    homeDict["excludedCount"] = min(200, excludedCount)
                }
                if let omittedCount = omittedServiceCounts[s.id], omittedCount > 0 {
                    homeDict["omittedCount"] = min(500, omittedCount)
                }
                row["home"] = homeDict
            }

            if let deviceCommands = commands[s.id], !deviceCommands.isEmpty {
                let summarized: [[String: Any]] = deviceCommands.suffix(15).compactMap { cmd in
                    let cap = String(redactSensitiveText(cmd.capabilityID).trimmingCharacters(in: .whitespacesAndNewlines).prefix(64))
                    guard !cap.isEmpty else { return nil }
                    var entry: [String: Any] = [
                        "source": cmd.source.rawValue,
                        "capability": cap,
                        "outcome": cmd.outcome.rawValue,
                    ]
                    if let rawCode = cmd.errorCode, let cleanCode = sanitizeCommandErrorCode(rawCode) {
                        entry["errorCode"] = cleanCode
                    }
                    return entry
                }
                if !summarized.isEmpty {
                    row["recentCommands"] = summarized
                }
            }
            return row
        }

        let info = Bundle.main.infoDictionary
        let resolvedVersion = appVersionOverride?.version ?? (info?["CFBundleShortVersionString"] as? String ?? "")
        let resolvedBuild = appVersionOverride?.build ?? (info?["CFBundleVersion"] as? String ?? "")
        let os = ProcessInfo.processInfo.operatingSystemVersion
        let coarseMacOS = "\(os.majorVersion).\(os.minorVersion).\(os.patchVersion)"
        var output: [String: Any] = [
            "schema": uploadSchemaVersion,
            "app": [
                "version": resolvedVersion,
                "build": resolvedBuild,
            ],
            "macOS": coarseMacOS,
            "bridge": sanitizeBridgeStatus(bridge.status),
            "accessories": bridge.accessories,
            "paired": bridge.paired,
            "keepsMacAwake": bridge.keepsMacAwake,
            "devices": Array(rows.prefix(200)),
            "devicesWithoutSpecs": sortedMissing.prefix(200).map { d -> [String: Any] in
                var row: [String: Any] = [
                    "id": anonymousIDs[d.did] ?? "device-0",
                    "model": sanitizeModelIdentifier(d.model),
                ]
                if let rawSpec = d.specType {
                    row["specType"] = String(redactSensitiveText(rawSpec).prefix(200))
                }
                if let pid = d.cloudPid, (0...65535).contains(pid) {
                    row["cloudPid"] = pid
                }
                if let via = d.addedVia, ["cloud", "manual"].contains(via) {
                    row["addedVia"] = via
                }
                if let matched = discoveryMatches?.contains(d.did) {
                    row["discoveryMatched"] = matched
                }
                if let probeKind = (lan[d.did]?.exportProbe ?? lan[d.did]?.lastProbe)?.failure?.kind.rawValue,
                   isSafeEnumToken(probeKind) {
                    row["probeFailure"] = probeKind
                }
                if let relation = networkSummary?.subnetByDeviceID[d.did] {
                    row["subnetRelation"] = relation.rawValue
                }
                return row
            },
        ]

        if let networkSummary {
            output["network"] = [
                "ipv4Interfaces": min(64, max(0, networkSummary.ipv4Interfaces)),
                "utunActive": networkSummary.utunActive,
                "multipleDeviceSubnets": networkSummary.multipleDeviceSubnets,
                "duplicateHostCount": min(500, max(0, networkSummary.duplicateHostCount)),
            ]
        }

        if let discovery, ["completed", "failed", "preview"].contains(discovery.outcome) {
            var discDict: [String: Any] = ["outcome": discovery.outcome]
            if let responding = discovery.respondingDevices {
                discDict["respondingCount"] = min(5000, max(0, responding))
            }
            if let matching = discovery.matchingDeviceIDs {
                discDict["matchedCount"] = min(5000, matching.count)
            }
            if let changed = discovery.addressChangedDeviceIDs {
                discDict["addressChangedCount"] = min(5000, changed.count)
            }
            if let failKind = discovery.failure?.kind.rawValue, isSafeEnumToken(failKind) {
                discDict["failureKind"] = failKind
            }
            output["lanDiscovery"] = discDict
        }

        if let pairing {
            let failedRequests = pairing.recentConnections.reduce(0) { acc, item in
                acc + item.transport.requests.values.filter { req in
                    req.sendError != nil || (req.status ?? 0) >= 400 || req.characteristicFailures != nil
                }.count
            }
            var hkDict: [String: Any] = [
                "recentTCPConnections": min(10_000, max(0, pairing.recentConnections.count)),
                "failedRequests": min(10_000, max(0, failedRequests)),
            ]
            if let obs = pairing.localBonjourObservation {
                hkDict["bonjourSelfVisible"] = (obs.browserState == "ready" && obs.matchingInstances > 0)
            }
            if let controllers = pairing.pairedControllerCount {
                hkDict["controllerCount"] = min(200, max(0, controllers))
            }
            output["homeKit"] = hkDict
        }

        if !skipped.isEmpty {
            struct SkippedKey: Hashable {
                let model: String
                let reason: String
            }
            var grouped: [SkippedKey: Int] = [:]
            for entry in skipped {
                let cleanModel = entry.model.trimmingCharacters(in: .whitespacesAndNewlines)
                let code = CloudTokenImport.diagnosticReasonCode(for: entry.reason)
                guard isSafeModelToken(cleanModel), !containsUnredactedSecret(cleanModel), isSafeEnumToken(code) else {
                    continue
                }
                grouped[SkippedKey(model: cleanModel, reason: code), default: 0] += 1
            }
            let skippedRows: [[String: Any]] = grouped.keys
                .sorted { ($0.model, $0.reason) < ($1.model, $1.reason) }
                .prefix(100)
                .map { key in
                    [
                        "model": key.model,
                        "reason": key.reason,
                        "count": min(5000, max(1, grouped[key] ?? 1)),
                    ]
                }
            if !skippedRows.isEmpty {
                output["skippedDevices"] = skippedRows
            }
        }

        let hasOfflineOrMissing = sortedSnapshots.contains { !$0.isOnline } || !sortedMissing.isEmpty
        let hasNonTokenOffline = sortedSnapshots.contains { !$0.isOnline && $0.health.state != .tokenRejected }
        let findingCodes = uploadFindingCodes(
            rawFindings: rawFindings, pairing: pairing, paired: bridge.paired,
            networkSummary: networkSummary, discovery: discovery,
            hasOfflineOrMissingDevices: hasOfflineOrMissing,
            hasNonTokenOfflineDevices: hasNonTokenOffline,
            hasAnyConfiguredDevices: !allConfiguredDevices.isEmpty
        )
        if !findingCodes.isEmpty {
            output["findings"] = findingCodes
        }
        if let feedback {
            var feedbackDict: [String: Any] = [:]
            if let category = feedback.category {
                feedbackDict["category"] = category.rawValue
            }
            let message = feedback.sanitizedMessage
            if !message.isEmpty {
                feedbackDict["message"] = message
            }
            if !feedbackDict.isEmpty {
                output["feedback"] = feedbackDict
            }
        }
        if let followUp, let normalizedParent = normalizeReportCode(followUp.parentCode) {
            var followUpDict: [String: Any] = [
                "parentCode": normalizedParent,
                "outcome": followUp.outcome.rawValue,
            ]
            if let prevVer = followUp.previousAppVersion?.trimmingCharacters(in: .whitespacesAndNewlines),
               isSafeVersionTag(prevVer),
               !containsUnredactedSecret(prevVer) {
                followUpDict["previousAppVersion"] = prevVer
            }
            let cleanPrevFindings = followUp.previousFindings.filter {
                !isSessionTransientFinding($0) && isSafeEnumToken($0, allowColon: true) && !containsUnredactedSecret($0)
            }
            if !cleanPrevFindings.isEmpty {
                followUpDict["previousFindings"] = Array(cleanPrevFindings.prefix(32))
            }
            let cleanResolved = followUp.resolvedFindings.filter {
                !isSessionTransientFinding($0) && isSafeEnumToken($0, allowColon: true) && !containsUnredactedSecret($0)
            }
            if !cleanResolved.isEmpty {
                followUpDict["resolvedFindings"] = Array(cleanResolved.prefix(32))
            }
            output["followUp"] = followUpDict
        }
        return try? JSONSerialization.data(withJSONObject: output, options: [.sortedKeys])
    }

    nonisolated static func resolvedUploadEndpoint(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        infoDictionary: [String: Any]? = Bundle.main.infoDictionary
    ) throws -> URL {
        let configured = [
            environment[endpointEnvKey]?.trimmingCharacters(in: .whitespacesAndNewlines),
            (infoDictionary?[endpointInfoPlistKey] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
        ].compactMap { $0 }.first { !$0.isEmpty }

        let url: URL
        if let configured {
            guard let parsed = URL(string: configured) else { throw UploadError.insecureEndpoint }
            url = parsed
        } else {
            url = defaultUploadEndpoint
        }
        try validateUploadEndpoint(url)
        return url
    }

    nonisolated static func validateUploadEndpoint(_ url: URL) throws {
        guard let scheme = url.scheme?.lowercased(), let host = url.host?.lowercased(), !host.isEmpty else {
            throw UploadError.insecureEndpoint
        }
        if scheme == "https" { return }
        if scheme == "http", host == "127.0.0.1" || host == "localhost" || host == "::1" { return }
        throw UploadError.insecureEndpoint
    }

    static func sampleLiveTelemetry(
        model: AppModel,
        category: FeedbackCategory? = nil
    ) async -> (
        lan: [String: LANDeviceDiagnostics],
        pairing: HomeKitBridgeController.PairingDiagnostics,
        discovery: AppModel.RediscoveryEvidence?,
        baseline: BaselineSnapshot
    ) {
        let hasConfiguredDevices = !model.usesPreviewDevices && !model.config.devices.isEmpty
        let shouldProbeOffline = hasConfiguredDevices && (
            category == .offline
                || model.config.devices.contains { model.devices.snapshots[$0.did]?.isOnline != true }
        )
        let shouldRunLiveDiscovery = hasConfiguredDevices && (shouldProbeOffline || model.rediscoveryEvidence == nil)
        let shouldBrowseBonjour = !model.usesPreviewDevices
            && (!model.bridge.isPaired || category == .pairing)

        async let livePairing = model.bridge.pairingDiagnostics(browseLocalBonjour: shouldBrowseBonjour)
        async let liveDiscovery: AppModel.RediscoveryEvidence? = shouldRunLiveDiscovery
            ? await model.diagnosticDiscovery()
            : nil
        await model.devices.refreshForDiagnostics()
        if !model.usesPreviewDevices {
            try? await MonotonicClock.sleep(for: .milliseconds(250))
        }
        let lan = await model.devices.lan.diagnostics(probeOffline: shouldProbeOffline)
        let discovery = await liveDiscovery ?? model.rediscoveryEvidence
        let pairing = await livePairing
        let baseline = captureBaseline(model: model, lan: lan, pairing: pairing, discovery: discovery)
        return (lan, pairing, discovery, baseline)
    }

    /// Refreshes device readings, samples live LAN discovery & Bonjour/HAP transport state concurrently,
    /// and posts the zero-privacy technical snapshot when the user clicks Send.
    static func upload(
        model: AppModel,
        feedback: Feedback? = nil,
        followUp: FollowUpContext? = nil,
        endpoint: URL? = nil,
        session: URLSession? = nil
    ) async throws -> UploadReceipt {
        try await uploadCapturingBaseline(
            model: model,
            feedback: feedback,
            followUp: followUp,
            endpoint: endpoint,
            session: session
        ).receipt
    }

    static func uploadCapturingBaseline(
        model: AppModel,
        feedback: Feedback? = nil,
        followUp: FollowUpContext? = nil,
        endpoint: URL? = nil,
        session: URLSession? = nil
    ) async throws -> (receipt: UploadReceipt, baseline: BaselineSnapshot) {
        let targetURL = try endpoint.map {
            try validateUploadEndpoint($0)
            return $0
        } ?? resolvedUploadEndpoint()

        let sampled = await sampleLiveTelemetry(model: model, category: feedback?.category)
        var resolvedFollowUp = followUp
        if var ctx = resolvedFollowUp, !ctx.previousFindings.isEmpty, ctx.resolvedFindings.isEmpty {
            let currentSet = Set(sampled.baseline.findingCodes)
            ctx.resolvedFindings = ctx.previousFindings.filter { !currentSet.contains($0) }
            resolvedFollowUp = ctx
        }
        guard let payload = uploadJSON(
            model: model,
            lan: sampled.lan,
            pairing: sampled.pairing,
            discovery: sampled.discovery,
            feedback: feedback,
            followUp: resolvedFollowUp
        ) else {
            throw UploadError.invalidPayload
        }
        let receipt = try await sendUploadPayload(payload, to: targetURL, session: session)
        return (receipt, sampled.baseline)
    }

    nonisolated static func sendUploadPayload(_ payload: Data, to endpoint: URL, session: URLSession? = nil) async throws -> UploadReceipt {
        try validateUploadEndpoint(endpoint)
        guard payload.count <= maxUploadBytes else { throw UploadError.payloadTooLarge }

        let ownedSession: URLSession?
        let activeSession: URLSession
        if let session {
            ownedSession = nil
            activeSession = session
        } else {
            let configuration = URLSessionConfiguration.ephemeral
            configuration.httpShouldSetCookies = false
            configuration.httpCookieAcceptPolicy = .never
            configuration.httpShouldUsePipelining = false
            configuration.urlCache = nil
            configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
            configuration.httpAdditionalHeaders = [
                "User-Agent": "MijiaLAN",
                "Accept-Language": "en",
            ]
            configuration.timeoutIntervalForRequest = 15
            configuration.timeoutIntervalForResource = 20
            let created = URLSession(configuration: configuration)
            ownedSession = created
            activeSession = created
        }
        defer { ownedSession?.finishTasksAndInvalidate() }

        var request = URLRequest(url: endpoint)
        request.httpMethod = "POST"
        request.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("MijiaLAN", forHTTPHeaderField: "User-Agent")
        request.setValue("en", forHTTPHeaderField: "Accept-Language")
        request.httpBody = payload

        let (data, response) = try await activeSession.data(for: request)
        guard let http = response as? HTTPURLResponse else { throw UploadError.invalidResponse }

        switch http.statusCode {
        case 200, 201:
            guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let rawCode = object["code"] as? String else {
                throw UploadError.invalidResponse
            }
            let code = rawCode.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !code.isEmpty, code.count <= 32 else { throw UploadError.invalidResponse }
            let parentCode = (object["parentCode"] as? String).flatMap(normalizeReportCode)
            return UploadReceipt(
                code: code,
                expiresAt: object["expiresAt"] as? String,
                retentionDays: object["retentionDays"] as? Int,
                parentCode: parentCode
            )
        case 413:
            throw UploadError.payloadTooLarge
        case 429:
            let retryAfter = http.value(forHTTPHeaderField: "Retry-After").flatMap(Int.init)
            throw UploadError.rateLimited(retryAfterSeconds: retryAfter)
        default:
            let serverMessage = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["error"] as? String
            throw UploadError.rejected(statusCode: http.statusCode, message: serverMessage)
        }
    }

    private static func addLANEvidence(_ device: LANDeviceDiagnostics, to row: inout [String: Any]) {
        row["firmware"] = device.firmware
        if let link = device.link { row["link"] = linkRow(link) }
        row["lanReadMethod"] = device.readMethod
        row["lanProbe"] = jsonObject(device.lastProbe)
        row["lanExportProbe"] = jsonObject(device.exportProbe)
        row["lanEndpoint"] = jsonObject(device.endpoint)
    }

    private static func jsonObject(_ value: (some Encodable)?) -> Any? {
        guard let value else { return nil }
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .custom { date, encoder in
            var container = encoder.singleValueContainer()
            try container.encode(date.ISO8601Format(.init(includingFractionalSeconds: true)))
        }
        return (try? encoder.encode(value)).flatMap { try? JSONSerialization.jsonObject(with: $0) }
    }

    private static func commandRow(_ r: DeviceCommandRecord) -> [String: Any] {
        var row: [String: Any] = ["at": r.at.ISO8601Format(), "source": r.source.rawValue, "capability": r.capabilityID,
                                  "outcome": r.outcome.rawValue, "milliseconds": r.milliseconds, "onlineAfter": r.onlineAfter]
        row["request"] = r.request
        row["error"] = r.error
        row["errorCode"] = r.errorCode
        row["statusBefore"] = r.statusBefore
        row["statusAfter"] = r.statusAfter
        return row
    }

    private static func linkRow(_ link: LANLinkStats) -> [String: Any] {
        var row: [String: Any] = ["since": link.since.ISO8601Format(), "reads": link.reads, "failures": link.failures, "timeouts": link.timeouts]
        row["medianMilliseconds"] = link.medianMilliseconds
        row["p95Milliseconds"] = link.p95Milliseconds
        row["lastFailure"] = link.lastFailure
        row["lastFailureAt"] = link.lastFailureAt?.ISO8601Format()
        row["lastFailureEvidence"] = jsonObject(link.lastFailureEvidence)
        return row
    }

    private static func serviceRow(_ service: HomeKitBridgeController.PublishedService) -> [String: Any] {
        var row: [String: Any] = ["key": service.key, "type": service.type, "primary": service.isPrimary]
        row["name"] = service.name
        row["characteristics"] = service.characteristics.map { c -> [String: Any] in
            var entry: [String: Any] = ["type": c.type, "source": c.source]
            entry["value"] = c.value?.compactJSONString
            entry["status"] = c.status
            return entry
        }
        return row
    }

    /// Patterns worth a look before reading the rest, each traced to the field that shows it.
    static func findings(snapshots: [DeviceSnapshot], failures: [String: [HomeKitBridgeController.ReadFailure]],
                         commands: [String: [DeviceCommandRecord]], lan: [String: LANDeviceDiagnostics],
                         home: [String: [HomeKitBridgeController.PublishedService]],
                         discoveryMatched: Set<String>? = nil, addressesChanged: Set<String> = [],
                         subnetByDeviceID: [String: SubnetRelation] = [:]) -> [[String: Any]] {
        var found: [[String: Any]] = []
        for s in snapshots.sorted(by: { $0.id < $1.id }) {
            let base: [String: Any] = ["did": s.id, "model": s.device.model]
            if s.isUnsupportedBluetoothMesh {
                found.append(base.merging(["kind": "bluetoothMeshUnsupported",
                                           "specType": s.schema.type]) { $1 })
            }
            if !s.isOnline, s.health.lastSeen == nil, s.device.cloudOnlineAtImport == false {
                found.append(base.merging(["kind": "importedOfflineInCloud"]) { $1 })
            }
            if !s.isOnline, subnetByDeviceID[s.id] == .differentSubnet {
                found.append(base.merging(["kind": "deviceOnDifferentSubnet"]) { $1 })
            }
            if s.health.state != .online {
                var entry = base.merging(["kind": "deviceNotOnline", "health": String(describing: s.health.state),
                                          "detail": s.health.lastError ?? ""]) { $1 }
                let probe = lan[s.id]?.exportProbe ?? lan[s.id]?.lastProbe
                entry["probeFailure"] = probe?.failure?.kind.rawValue
                entry["probeAt"] = probe?.at.ISO8601Format()
                entry["probeTrigger"] = probe?.trigger
                entry["discoveryMatched"] = discoveryMatched?.contains(s.id)
                found.append(entry)
            }
            // Sent, unanswered, and the device still answered reads: it ignored this request, which points at the
            // request (its arguments, its method) rather than the network.
            for r in commands[s.id] ?? [] where r.outcome == .failed && r.request != nil && r.onlineAfter
                && ["unanswered", "timeout"].contains(r.errorCode) {
                var entry = base.merging(["kind": "commandUnansweredWhileOnline", "capability": r.capabilityID,
                                          "at": r.at.ISO8601Format()]) { $1 }
                entry["request"] = r.request
                found.append(entry)
            }
            if let link = lan[s.id]?.link, link.failures > 0 {
                found.append(base.merging(["kind": "readFailures", "reads": link.reads, "failures": link.failures,
                                           "timeouts": link.timeouts, "detail": link.lastFailure ?? ""]) { $1 })
            }
            let ackTimeoutProperties = s.readings.filter { $0.value.code == -9999 && !$0.value.isAvailable }.keys.sorted()
            let activeBackoff = (lan[s.id]?.endpoint?.backoffSeconds ?? 0) > 0
            if !ackTimeoutProperties.isEmpty || activeBackoff {
                found.append(base.merging(["kind": "propertyAckTimeout", "properties": ackTimeoutProperties,
                                           "backoffActive": activeBackoff]) { $1 })
            }
            let invalid = s.readings.compactMap { key, reading in
                reading.validation.map { ["property": key, "reason": $0.reason.rawValue] }
            }.sorted { ($0["property"] ?? "") < ($1["property"] ?? "") }
            if !invalid.isEmpty {
                found.append(base.merging(["kind": "deviceReadingValidationFailed", "properties": invalid]) { $1 })
            }
            if addressesChanged.contains(s.id) {
                found.append(base.merging(["kind": "deviceFoundAtDifferentAddress"]) { $1 })
            }
            if let probe = lan[s.id]?.exportProbe ?? (s.isOnline ? nil : lan[s.id]?.lastProbe) {
                let failure = probe.failure?.kind
                let kind: String? = switch failure {
                case .unexpectedDevice: "configuredAddressAnsweredByDifferentDevice"
                case .helloWithoutEncryptedReply: "deviceHelloAnsweredWithoutAuthenticatedReply"
                case .checksumMismatch: "deviceReplyFailedAuthentication"
                case .invalidToken: "deviceTokenInvalidFormat"
                case .timeout, .hostUnreachable:
                    discoveryMatched?.contains(s.id) == false ? "deviceSilentOnUnicastAndDiscovery" : nil
                case nil where probe.trigger == "export" && !s.isOnline: "deviceAnsweredExportProbe"
                default: nil
                }
                if let kind {
                    found.append(base.merging(["kind": kind, "at": probe.at.ISO8601Format(), "probeTrigger": probe.trigger]) { $1 })
                }
            }
            if let services = home[s.id], !services.isEmpty {
                // Without a main service Home builds the tile from the others: a switch that is on can read as the
                // device being on, such as a kettle's selected next menu.
                if !services.contains(where: \.isPrimary) {
                    let on = services.filter { $0.characteristics.contains { $0.type == "On" && $0.value == .bool(true) } }
                    found.append(base.merging(["kind": "noPrimaryHomeService", "firstService": services[0].type,
                                               "switchesOn": on.map { $0.name ?? $0.key }]) { $1 })
                }
                if let count = failures[s.id]?.count, count > 0 {
                    found.append(base.merging(["kind": "homeReadFailures", "count": count]) { $1 })
                }
            }
        }
        return found
    }

    static func collect(model: AppModel) async throws -> Data {
        async let discovery = model.diagnosticDiscovery()
        await model.devices.refreshForDiagnostics()
        let lan = await model.devices.lan.diagnostics(probeOffline: true)
        let pairing = await model.bridge.pairingDiagnostics()
        guard let data = json(model: model, lan: lan, pairing: pairing, exportDiscovery: await discovery) else {
            throw CocoaError(.fileWriteUnknown)
        }
        return data
    }

    /// Saves the report where the user can pick it up. `~/Library/Logs` needs no
    /// file-access prompt, unlike the Desktop or Downloads.
    static func export(model: AppModel) async throws -> URL {
        let data = try await collect(model: model)
        let directory = FileManager.default.urls(for: .libraryDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Logs/MijiaLAN", isDirectory: true)
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.dateFormat = "yyyyMMdd-HHmmss"
        let stamp = formatter.string(from: Date())
        let url = directory.appendingPathComponent("MijiaLAN-Diagnostics-\(stamp).json")
        // Blocking filesystem access stays off the main actor.
        try await Task.detached(priority: .utility) {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try data.write(to: url, options: .atomic)
        }.value
        return url
    }

    static func reveal(_ url: URL) {
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    static let supportAddress = "contact@ipocket.xyz"

    static var emailSubject: String {
        let info = Bundle.main.infoDictionary
        let version = [info?["CFBundleShortVersionString"] as? String, (info?["CFBundleVersion"] as? String).map { "(\($0))" }]
            .compactMap { $0 }.joined(separator: " ")
        return L10n.tr("MijiaLAN 诊断信息", "MijiaLAN Diagnostics") + (version.isEmpty ? "" : " · " + version)
    }

    static var emailBody: String {
        L10n.tr("请描述遇到的问题，例如哪台设备在「家庭」里显示感叹号：\n\n\n诊断文件已作为附件添加。",
                "Please describe the problem, such as which accessory shows a warning in Home:\n\n\nThe diagnostics file is attached.")
    }

    /// A plain mail link for when no mail app can take an attachment; the file is then attached by hand.
    static func mailtoURL(subject: String, body: String) -> URL? {
        var components = URLComponents()
        components.scheme = "mailto"
        components.path = supportAddress
        components.queryItems = [URLQueryItem(name: "subject", value: subject), URLQueryItem(name: "body", value: body)]
        return components.url
    }

    /// Opens a new message to support with the report attached. Nothing is sent until the user sends it.
    static func email(_ url: URL) {
        let body = emailBody
        if let service = NSSharingService(named: .composeEmail), service.canPerform(withItems: [body, url]) {
            service.recipients = [supportAddress]
            service.subject = emailSubject
            service.perform(withItems: [body, url])
            return
        }
        if let mailto = mailtoURL(subject: emailSubject, body: body) { NSWorkspace.shared.open(mailto) }
        reveal(url)
    }
}
