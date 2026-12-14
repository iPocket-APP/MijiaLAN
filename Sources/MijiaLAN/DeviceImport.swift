import Foundation
import MijiaCore

public struct CloudImportResult: Equatable, Sendable {
    public var devices: [LocalDevice]
    public var skipped: [SkippedDevice]
    /// The server region the devices were found on.
    public var region: String

    public init(devices: [LocalDevice], skipped: [SkippedDevice], region: String) {
        self.devices = devices
        self.skipped = skipped
        self.region = region
    }
}

/// The only place the Xiaomi cloud is used: one device-list read for tokens and LAN IPs, plus the room names.
/// The caller supplies the Xiaomi Home session and manages its lifetime.
public enum CloudTokenImport {
    /// Server regions, most common first. A device list is per region, so an empty one means "try the next".
    public static let regions = ["cn", "de", "us", "sg", "ru", "i2"]

    public static func fetch(
        session: MiSession,
        transport: any MiHTTPTransport = URLSessionMiTransport(),
        tryOtherRegions: Bool = true
    ) async throws -> CloudImportResult {
        let order = [session.region] + (tryOtherRegions ? regions.filter { $0 != session.region } : [])
        var lastError: (any Error)?
        for region in order {
            try Task.checkCancellation()
            var scoped = session
            scoped.region = region
            let client = MiCloudClient(session: scoped, transport: transport)
            do {
                // `home/device_list` carries `token` and `localip`; the paged v2 list does not.
                let list = try await client.request("home/device_list", data: .object([
                    "getVirtualModel": .bool(false),
                    "getHuamiDevices": .number(0),
                    "get_split_device": .bool(false),
                    "support_smart_home": .bool(true),
                ]))
                guard let entries = list["list"]?.arrayValue else {
                    throw MiCloudError.badResponse(L10n.tr("缺少设备清单", "Missing device list"))
                }
                guard !entries.isEmpty else { continue }
                let rooms = (try? await client.homeRooms()) ?? []
                return parse(list, rooms: rooms, region: region)
            } catch MiCloudError.sessionExpired {
                throw MiCloudError.sessionExpired
            } catch {
                try Task.checkCancellation()
                lastError = error
            }
        }
        if let lastError { throw lastError }
        return CloudImportResult(devices: [], skipped: [], region: session.region)
    }

    /// Reasons that identify a protocol or virtual device that can never speak direct LAN miIO,
    /// distinct from a Wi-Fi device that is merely offline or missing a token right now.
    public static let unsupportedLANReasons: Set<String> = [
        "蓝牙设备，局域网协议够不到",
        "蓝牙 Mesh 设备（需通过网关，局域网直连协议不支持）",
        "红外虚拟设备（需通过红外遥控器，不支持局域网直连）",
        "虚拟设备组（不支持局域网直连）",
        "云端灯组",
        "网关子设备（Zigbee / 蓝牙 Mesh）",
    ]

    public static func isUnsupportedLANReason(_ reason: String) -> Bool {
        unsupportedLANReasons.contains(reason)
    }

    /// Maps a persisted human-readable skip reason to a stable zero-privacy enum token for diagnostic aggregation.
    public static func diagnosticReasonCode(for reason: String) -> String {
        switch reason {
        case "蓝牙设备，局域网协议够不到": "bluetooth"
        case "蓝牙 Mesh 设备（需通过网关，局域网直连协议不支持）": "bluetoothMesh"
        case "红外虚拟设备（需通过红外遥控器，不支持局域网直连）": "infraredVirtual"
        case "虚拟设备组（不支持局域网直连）": "virtualGroup"
        case "云端灯组": "cloudGroup"
        case "网关子设备（Zigbee / 蓝牙 Mesh）": "gatewaySubdevice"
        case "云端没有给出局域网 token": "missingToken"
        case "云端没有局域网 IP（设备可能离线）": "missingLocalIP"
        default: "other"
        }
    }

    public static func parse(_ result: JSONValue, rooms: [MiRoom], region: String) -> CloudImportResult {
        var roomByDid: [String: String] = [:]
        for room in rooms where !room.name.isEmpty {
            for did in room.dids { roomByDid[did] = room.name }
        }
        var devices: [LocalDevice] = []
        var skipped: [SkippedDevice] = []
        for item in result["list"]?.arrayValue ?? [] {
            guard let did = item["did"]?.idString, let model = item["model"]?.stringValue else { continue }
            let name = item["name"]?.stringValue ?? model
            let token = item["token"]?.stringValue ?? ""
            let host = item["localip"]?.stringValue ?? ""
            let parent = item["parent_id"]?.idString ?? ""
            let pid = item["pid"]?.idString.flatMap { Int($0.trimmingCharacters(in: .whitespaces)) }

            let reason: String?
            if did.hasPrefix("blt.") || pid == 6 {
                reason = "蓝牙设备，局域网协议够不到"
            } else if did.hasPrefix("group.") {
                reason = "云端灯组"
            } else if pid == 16 {
                reason = "蓝牙 Mesh 设备（需通过网关，局域网直连协议不支持）"
            } else if pid == 15 {
                reason = "红外虚拟设备（需通过红外遥控器，不支持局域网直连）"
            } else if pid == 17 {
                reason = "虚拟设备组（不支持局域网直连）"
            } else if !parent.isEmpty || pid == 3 {
                reason = "网关子设备（Zigbee / 蓝牙 Mesh）"
            } else if !MiioToken.isValid(token) {
                reason = "云端没有给出局域网 token"
            } else if !isIPv4(host) {
                reason = "云端没有局域网 IP（设备可能离线）"
            } else {
                reason = nil
            }
            if let reason {
                skipped.append(SkippedDevice(did: did, name: name, model: model, reason: reason))
                continue
            }
            devices.append(LocalDevice(
                did: did, name: name, model: model, host: host,
                token: token.lowercased(),
                mac: item["mac"]?.stringValue,
                specType: item["spec_type"]?.stringValue,
                roomName: roomByDid[did],
                cloudPid: pid,
                addedVia: "cloud"
            ))
        }
        return CloudImportResult(devices: devices, skipped: skipped, region: region)
    }

    static func isIPv4(_ text: String) -> Bool {
        let parts = text.split(separator: ".", omittingEmptySubsequences: false)
        return parts.count == 4 && parts.allSatisfy { UInt8($0) != nil } && text != "0.0.0.0"
    }
}

/// Adds a device from its IP and a token the user already has (another tool, an old backup), with no cloud at all.
public enum ManualDeviceProbe {
    /// `miIO.info` both names the model and proves the token: a wrong token fails the checksum.
    /// `specSource` resolves the MIoT spec once (miot-spec.org, no account) so later starts are fully offline.
    public static func probe(
        host: String,
        token: String,
        name: String? = nil,
        specSource: (any MiotSpecSource)? = nil,
        transport: any MiioTransport = UDPMiioTransport(),
        port: UInt16 = MiioPacket.port
    ) async throws -> LocalDevice {
        let host = host.trimmingCharacters(in: .whitespacesAndNewlines)
        guard CloudTokenImport.isIPv4(host) else { throw MiioError.socket(L10n.tr("不是有效的 IPv4 地址：\(host)", "Invalid IPv4 address: \(host)")) }
        guard let tokenData = MiioToken.parse(token) else { throw MiioError.invalidToken }
        let client = MiioClient(host: host, token: tokenData, port: port, transport: transport, timeout: .seconds(2), retries: 1)
        let header = try await client.handshake()
        let info = try await client.info()
        let spec = try? await specSource?.spec(model: info.model, specType: nil)
        let trimmedName = name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return LocalDevice(
            did: String(header.deviceID),
            name: trimmedName.isEmpty ? info.model : trimmedName,
            model: info.model,
            host: host,
            token: MiioToken.hex(tokenData),
            mac: info.mac,
            specType: spec?.type,
            addedVia: "manual"
        )
    }
}

extension LocalHomeConfig {
    /// DHCP can move a device; a broadcast hello finds it again by device ID. Returns true when an IP changed.
    @discardableResult
    public mutating func updateHosts(from discovered: [MiioDiscoveredDevice]) -> Bool {
        var changed = false
        for found in discovered {
            guard let index = devices.firstIndex(where: { $0.did == found.did }), devices[index].host != found.host else { continue }
            devices[index].host = found.host
            changed = true
        }
        return changed
    }
}
