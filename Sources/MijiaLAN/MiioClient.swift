import Foundation
import MijiaSupport
import MijiaCore

/// One miIO device on the LAN. Calls are serialized per device (the actor), which is also what the firmware expects.
///
/// The device drops packets whose stamp is older than its clock, so the client learns the clock from a hello and
/// advances it locally; it hellos again after a timeout or when the last contact is old.
public actor MiioClient {
    public nonisolated let host: String
    public nonisolated let port: UInt16
    private let token: Data
    private let transport: any MiioTransport
    private let timeout: TimeSpan
    private let retries: Int
    private let expectedDeviceID: UInt32?

    private var deviceID: UInt32?
    private var clock: (stamp: UInt32, at: MonotonicClock.Instant)?
    private var nextRequestID = Int.random(in: 1...9_000)
    private var lastHelloAt: Date?
    private var lastAuthenticatedReplyAt: Date?
    private var lastAuthenticatedAt: MonotonicClock.Instant?
    private var batchLimit = MiioClient.propertiesPerRequest
    private var unanswered: [MiotPropKey: MonotonicClock.Instant] = [:]
    private var propertyRetryAt: MonotonicClock.Instant?
    private var consecutivePropertyBackoffs = 0
    private var lastReadFallback: LANPropertyReadFallback?
    private var calling = false
    private var waiters: [CheckedContinuation<Void, Never>] = []

    private func acquire() async {
        if !calling { calling = true; return }
        await withCheckedContinuation { waiters.append($0) }
    }
    private func release() {
        if waiters.isEmpty { calling = false } else { waiters.removeFirst().resume() }
    }

    /// Re-hello after this much silence; some firmware resets its clock when it reconnects to Wi-Fi.
    static let clockMaxAge: TimeSpan = .seconds(120)
    /// "User ack timeout": a request ID the device already used, or (pre-MIoT firmware) a method it does not know.
    static let userAckTimeoutCode = -9999
    /// A shorter per-attempt wait for calls someone is waiting on, such as a write from Apple Home, which shows
    /// "Updating" until it is answered: a lost packet is then retried sooner. Never lengthens the client's wait.
    @TaskLocal public static var attemptTimeout: TimeSpan?
    private static let traceSink = LockedState<(@Sendable (String) -> Void)?>(initialState: nil)

    /// Installs an opt-in sink for LAN call timings and payloads. Nil disables tracing.
    public nonisolated static func setTrace(_ sink: (@Sendable (String) -> Void)?) {
        traceSink.withLock { $0 = sink }
    }

    public init(
        host: String,
        token: Data,
        port: UInt16 = MiioPacket.port,
        transport: any MiioTransport = UDPMiioTransport(),
        timeout: TimeSpan = .seconds(2),
        retries: Int = 2,
        expectedDeviceID: UInt32? = nil
    ) {
        self.host = host
        self.port = port
        self.token = token
        self.transport = transport
        self.timeout = timeout
        self.retries = max(0, retries)
        self.expectedDeviceID = expectedDeviceID
    }

    /// The hello reply's header: device ID and clock. Does not prove the token is right.
    @discardableResult
    public func handshake(timeout: TimeSpan? = nil) async throws -> MiioPacket.Header {
        let reply = try await transport.exchange(MiioPacket.hello, host: host, port: port, timeout: timeout ?? self.timeout)
        let header = try MiioPacket.parseHeader(reply)
        lastHelloAt = Date()
        if let expectedDeviceID, header.deviceID != expectedDeviceID {
            deviceID = nil
            throw MiioError.unexpectedDevice
        }
        deviceID = header.deviceID
        clock = (header.stamp, .now)
        return header
    }

    /// Sends `{"id", "method", "params"}` and returns `result`.
    /// A device drops a packet it cannot verify instead of answering, so "hello answered, request never" is how a
    /// wrong token shows up; that case throws `MiioError.noEncryptedReply` rather than `.timeout`.
    /// `timeout` overrides the client's per-attempt wait for this call.
    public func call(_ method: String, params: JSONValue = .array([]), timeout: TimeSpan? = nil, retryCount: Int? = nil) async throws -> JSONValue {
        guard let trace = Self.traceSink.withLock({ $0 }) else {
            return try await attempt(method, params: params, timeout: timeout, retryCount: retryCount)
        }
        let started = MonotonicClock.now
        func record(_ outcome: String) {
            let line = "\(host) \(method) \(params.compactJSONString) -> \(outcome) after \(started.duration(to: .now))"
            let deviceToken = MiioToken.hex(token)
            trace(deviceToken.isEmpty ? line : line.replacingOccurrences(
                of: deviceToken, with: "<redacted>", options: .caseInsensitive))
        }
        do {
            let result = try await attempt(method, params: params, timeout: timeout, retryCount: retryCount)
            // miIO.info replies can include a device token and network information.
            record(method == "miIO.info" ? "<device info omitted>" : result.compactJSONString)
            return result
        } catch {
            record(String(describing: error))
            throw error
        }
    }

    private func attempt(_ method: String, params: JSONValue, timeout: TimeSpan?, retryCount: Int?) async throws -> JSONValue {
        let timeout = timeout ?? Self.attemptTimeout.map { min($0, self.timeout) }
        await acquire()
        defer { release() }
        try Task.checkCancellation()
        var lastError: any Error = MiioError.timeout
        var helloAnswered = false
        let attempts = method == "action" ? 0 : max(0, retryCount ?? retries)
        for _ in 0...attempts {
            try Task.checkCancellation()
            do {
                if needsHandshake {
                    try await handshake(timeout: timeout)
                    helloAnswered = true
                }
                try Task.checkCancellation()
                return try await send(method, params: params, timeout: timeout ?? self.timeout)
            } catch MiioError.timeout {
                lastError = MiioError.timeout
                deviceID = nil
            } catch MiioError.deviceError(let code, let message) where code == Self.userAckTimeoutCode {
                lastError = MiioError.deviceError(code: code, message: message)
                nextRequestID += 100
            }
        }
        if helloAnswered, case MiioError.timeout = lastError { throw MiioError.noEncryptedReply }
        throw lastError
    }

    private var needsHandshake: Bool {
        guard deviceID != nil, let clock else { return true }
        return MonotonicClock.now - clock.at > Self.clockMaxAge
    }

    private func send(_ method: String, params: JSONValue, timeout: TimeSpan) async throws -> JSONValue {
        guard let deviceID, let clock else { throw MiioError.timeout }
        let id = takeRequestID()
        let body = JSONValue.object(["id": .number(Double(id)), "method": .string(method), "params": params])
        let elapsed = UInt32(clamping: Int64((MonotonicClock.now - clock.at).timeInterval))
        let stamp = clock.stamp &+ elapsed &+ 1
        // NUL-terminated like python-miio, the implementation most firmware has been tested against.
        let request = Data(body.compactJSONString.utf8) + [0]
        let packet = try MiioPacket.encode(request, token: token, deviceID: deviceID, stamp: stamp)

        let reply = try await transport.exchange(packet, host: host, port: port, timeout: timeout)
        let (header, payload) = try MiioPacket.decode(reply, token: token)
        if header.deviceID != deviceID {
            self.deviceID = nil
            throw MiioError.unexpectedDevice
        }
        lastAuthenticatedReplyAt = Date()
        lastAuthenticatedAt = .now
        self.clock = (header.stamp, .now)
        guard let json = Self.parseJSON(payload) else { throw MiioError.badResponse(L10n.tr("无法解析 JSON", "Could not parse JSON.")) }
        if let error = json["error"] {
            throw MiioError.deviceError(code: error["code"]?.integer ?? 0, message: error["message"]?.stringValue ?? "")
        }
        return json["result"] ?? .null
    }

    private func takeRequestID() -> Int {
        nextRequestID = nextRequestID >= 9_999 ? 1 : nextRequestID + 1
        return nextRequestID
    }

    /// Replies end in a NUL, and some firmware sends malformed JSON; the fixes are python-miio's quirk list.
    static func parseJSON(_ payload: Data) -> JSONValue? {
        var bytes = [UInt8](payload)
        while let last = bytes.last, last == 0 || last == 0x20 || last == 0x0A || last == 0x0D { bytes.removeLast() }
        let text = String(decoding: bytes, as: UTF8.self)
        let candidates = [
            text,
            // Power strips offline from the cloud.
            text.replacingOccurrences(of: ",,\"otu_stat\"", with: ",\"otu_stat\""),
            // Junk after an embedded NUL.
            text.firstIndex(of: "\0").map { String(text[..<$0]) } ?? text,
            // Some curtain motors send `"value":00`.
            text.replacingOccurrences(of: "\"value\":00", with: "\"value\":0"),
        ]
        for candidate in candidates {
            if let json = try? JSONDecoder().decode(JSONValue.self, from: Data(candidate.utf8)), case .object = json { return json }
        }
        return nil
    }

    func resetPropertyReadBackoff() {
        propertyRetryAt = nil
        consecutivePropertyBackoffs = 0
        unanswered.removeAll()
        batchLimit = Self.propertiesPerRequest
    }

    func isBackingOffPropertyReads() -> Bool {
        guard let propertyRetryAt else { return false }
        return propertyRetryAt > .now
    }

    private func schedulePropertyRetryBackoff() {
        let delayIndex = min(consecutivePropertyBackoffs, Self.propertyRetryDelays.count - 1)
        consecutivePropertyBackoffs += 1
        propertyRetryAt = MonotonicClock.now + Self.propertyRetryDelays[delayIndex]
    }

    func diagnosticEvidence() -> LANClientEvidence {
        let now = MonotonicClock.now
        return .init(lastHelloAt: lastHelloAt, lastAuthenticatedReplyAt: lastAuthenticatedReplyAt,
                     batchLimit: batchLimit, suppressedProperties: unanswered.values.filter { $0 > now }.count,
                     backoffSeconds: propertyRetryAt.map { max(0, Int(($0 - now).timeInterval.rounded(.up))) } ?? 0,
                     lastFallback: lastReadFallback)
    }
}

// MARK: - MIoT over miIO

/// What `miIO.info` reports; enough to add a device by IP and token.
public struct MiioInfo: Equatable, Sendable {
    public var model: String
    public var mac: String?
    public var firmware: String?

    public init(model: String, mac: String? = nil, firmware: String? = nil) {
        self.model = model
        self.mac = mac
        self.firmware = firmware
    }
}

extension MiioClient {
    /// Firmware rejects long property lists; 15 is what the Mi Home app sends.
    public static let propertiesPerRequest = 15
    private static let fallbackAttemptTimeout: TimeSpan = .milliseconds(300)
    private static let fallbackBudget: TimeSpan = .milliseconds(1500)
    private static let propertyRetryDelays: [TimeSpan] = [.seconds(60), .seconds(120), .seconds(300), .seconds(600)]
    private static let unansweredRetryDelay: TimeSpan = .seconds(600)
    private typealias Property = (siid: Int, piid: Int)

    public func info(timeout: TimeSpan? = nil, retryCount: Int? = nil) async throws -> MiioInfo {
        let result = try await call("miIO.info", timeout: timeout, retryCount: retryCount)
        guard let model = result["model"]?.stringValue, !model.isEmpty else { throw MiioError.badResponse(L10n.tr("miIO.info 没有 model", "miIO.info did not include a model.")) }
        return MiioInfo(model: model, mac: result["mac"]?.stringValue, firmware: result["fw_ver"]?.stringValue)
    }

    /// Values keyed by `did` (as passed in), siid and piid. Properties the device reports as failed are left out.
    /// Results are matched to the request by siid/piid: some firmware echoes its own did instead of ours.
    public func getProperties(did: String, _ props: [(siid: Int, piid: Int)]) async throws -> [MiotPropKey: JSONValue] {
        try await readProperties(did: did, props).compactMapValues { $0.isAvailable ? $0.value : nil }
    }

    /// Every requested property has a result, including omissions and negative return codes.
    public func readProperties(did: String, _ props: [(siid: Int, piid: Int)]) async throws -> [MiotPropKey: DeviceReading] {
        guard !props.isEmpty else { return [:] }
        try Task.checkCancellation()
        let now = MonotonicClock.now
        if let propertyRetryAt, propertyRetryAt > now {
            throw MiioError.propertyReadBackoff
        }
        propertyRetryAt = nil
        unanswered = unanswered.filter { $0.value > now }

        let rejected = DeviceReading(code: Self.userAckTimeoutCode, error: Self.propertyError(Self.userAckTimeoutCode))
        let key: @Sendable (Property) -> MiotPropKey = { .init(did: did, siid: $0.siid, piid: $0.piid) }
        let asked = props.filter { unanswered[key($0)] == nil }
        guard !asked.isEmpty else { throw MiioError.propertyReadBackoff }
        var values: [MiotPropKey: DeviceReading] = [:]
        for property in props where unanswered[key(property)] != nil { values[key(property)] = rejected }
        var answered = false
        var failedSingles: [MiotPropKey] = []
        var fallback: LANPropertyReadFallback?
        var fallbackDeadline: MonotonicClock.Instant?
        var ackError: MiioError?
        var silentDropError: MiioError?
        var start = 0
        while start < asked.count {
            try Task.checkCancellation()
            let chunk = asked[start..<min(start + batchLimit, asked.count)]
            start += chunk.count
            do {
                let batchRetries = consecutivePropertyBackoffs > 0 ? 0 : nil
                values.merge(try await readChunk(did: did, chunk, retryCount: batchRetries)) { _, new in new }
                answered = true
            } catch MiioError.noEncryptedReply {
                // Firmware such as isa.camera.hlzoom answers hello and miIO.info with the configured token, then
                // silently drops every get_properties packet instead of returning -9999. Back off when the token was
                // recently authenticated so health probes and property reads do not ping-pong in a tight loop.
                if let authAt = lastAuthenticatedAt, MonotonicClock.now - authAt <= Self.clockMaxAge {
                    silentDropError = .noEncryptedReply
                    break
                }
                throw MiioError.noEncryptedReply
            } catch MiioError.deviceError(let code, let message) where code == Self.userAckTimeoutCode {
                ackError = .deviceError(code: code, message: message)
                if fallback == nil {
                    fallback = .init(at: Date(), requested: props.count, rejectedBatchSize: chunk.count)
                    fallbackDeadline = MonotonicClock.now + Self.fallbackBudget
                }
                for property in chunk { values[key(property)] = rejected }
                if chunk.count == 1, let property = chunk.first {
                    failedSingles.append(key(property))
                    continue
                }
                var individuallyAnswered = 0
                for index in chunk.indices {
                    try Task.checkCancellation()
                    let remaining = (fallbackDeadline ?? .now) - MonotonicClock.now
                    guard remaining > .zero, (fallback?.singleAttempts ?? 0) < Self.propertiesPerRequest else {
                        fallback?.stoppedEarly = true
                        break
                    }
                    fallback?.singleAttempts += 1
                    do {
                        let wait = min(remaining, Self.fallbackAttemptTimeout, Self.attemptTimeout ?? timeout, timeout)
                        let reading = try await readChunk(did: did, chunk[index...index], fallbackTimeout: wait)
                        values.merge(reading) { _, new in new }
                        individuallyAnswered += 1
                        fallback?.singleReplies += 1
                        answered = true
                    } catch MiioError.deviceError(let code, _) where code == Self.userAckTimeoutCode {
                        failedSingles.append(key(asked[index]))
                        fallback?.singleAckTimeouts += 1
                    } catch {
                        if error is CancellationError { throw error }
                        fallback?.stoppedEarly = true
                        fallback?.lastSingleFailure = LANFailureEvidence(error)
                        // Keep any values recovered before the short compatibility probe ran out.
                        break
                    }
                }
                if individuallyAnswered == chunk.count || (individuallyAnswered > 0 && fallback?.stoppedEarly == true) {
                    batchLimit = min(batchLimit, max(1, chunk.count / 2))
                }
            }
        }
        if var fallback {
            fallback.availableProperties = values.values.filter(\.isAvailable).count
            lastReadFallback = fallback
        }
        if answered {
            if !values.isEmpty, !values.values.contains(where: \.isAvailable) {
                // Every requested property returned a negative error code (e.g. -4003 / -4004 across the whole spec):
                // back off background polling instead of hammering an unsupported LAN table every few seconds.
                schedulePropertyRetryBackoff()
            } else {
                consecutivePropertyBackoffs = 0
                for property in failedSingles { unanswered[property] = MonotonicClock.now + Self.unansweredRetryDelay }
            }
        } else if let rejected = ackError ?? silentDropError {
            schedulePropertyRetryBackoff()
            throw rejected
        }
        return values
    }

    private func readChunk(did: String, _ chunk: ArraySlice<Property>, fallbackTimeout: TimeSpan? = nil, retryCount: Int? = nil) async throws -> [MiotPropKey: DeviceReading] {
        let params = JSONValue.array(chunk.map {
            .object(["did": .string(did), "siid": .number(Double($0.siid)), "piid": .number(Double($0.piid))])
        })
        let result = try await call("get_properties", params: params, timeout: fallbackTimeout, retryCount: fallbackTimeout.map { _ in 0 } ?? retryCount)
        var values: [MiotPropKey: DeviceReading] = [:]
        for property in chunk {
            values[.init(did: did, siid: property.siid, piid: property.piid)] =
                DeviceReading(error: L10n.tr("设备未返回此属性", "The device did not return this property."))
        }
        for item in result.arrayValue ?? [] {
            guard let siid = item["siid"]?.integer, let piid = item["piid"]?.integer else { continue }
            let key = MiotPropKey(did: did, siid: siid, piid: piid)
            guard values[key] != nil else { continue }
            let code = item["code"]?.integer
            let value = item["value"]
            values[key] = DeviceReading(
                value: code == 0 ? value : nil, updatedAt: Date(), code: code,
                error: code == 0 && value != nil ? nil : Self.propertyError(code))
        }
        return values
    }

    /// Throws `MiioError.deviceError` with the first negative per-item code.
    public func setProperties(_ writes: [MiotPropWrite]) async throws {
        let result = try await call("set_properties", params: Self.setParams(writes))
        guard let items = result.arrayValue, items.count == writes.count else { throw MiioError.badResponse(L10n.tr("写入结果数量不符", "The number of write results does not match.")) }
        try Self.checkWriteResults(items, for: writes)
    }

    /// `inputIDs` are the action's input piids from the spec, in order. On the LAN each argument goes out as
    /// `{"piid", "value"}`: firmware drops a bare `"in": [5]` without replying (chunmi.health_pot.a1 2.1.8_0006
    /// ignored start-cook for 30 s, then started within a second when given `[{"piid": 3, "value": 5}]`). The cloud
    /// API takes bare values, which is why `MiotActionCall` keeps them.
    public func action(_ call: MiotActionCall, inputIDs: [Int] = []) async throws {
        let result = try await self.call("action", params: Self.actionParams(call, inputIDs: inputIDs), retryCount: 0)
        try Self.checkCodes([result])
    }

    /// The `set_properties` params exactly as sent; diagnostics record the same text.
    static func setParams(_ writes: [MiotPropWrite]) -> JSONValue {
        .array(writes.map {
            .object(["did": .string($0.did), "siid": .number(Double($0.siid)), "piid": .number(Double($0.piid)), "value": $0.value])
        })
    }

    /// The `action` params exactly as sent; diagnostics record the same text.
    static func actionParams(_ call: MiotActionCall, inputIDs: [Int]) throws -> JSONValue {
        .object([
            "did": .string(call.did), "siid": .number(Double(call.siid)),
            "aiid": .number(Double(call.aiid)), "in": .array(try actionArguments(call.inputs, inputIDs: inputIDs)),
        ])
    }

    static func actionArguments(_ values: [JSONValue], inputIDs: [Int]) throws -> [JSONValue] {
        guard values.count == inputIDs.count else { throw DeviceControlError.argumentMismatch }
        return zip(inputIDs, values).map { .object(["piid": .number(Double($0)), "value": $1]) }
    }

    /// MIoT per-item codes: 0 done, 1 accepted; negatives are errors (e.g. -4004 invalid value, -4003 not writable).
    static func checkCodes(_ items: [JSONValue]) throws {
        for item in items {
            guard let code = item["code"]?.integer else { throw MiioError.badResponse(L10n.tr("响应缺少返回码", "The response is missing a result code.")) }
            if code != 0 && code != 1 { throw MiioError.deviceError(code: code, message: Self.propertyError(code)) }
        }
    }

    /// Some LAN firmware acknowledges `set_properties` by echoing the written property without a `code` field.
    /// Accept such an entry only when it has no `code`/`error` and matches an unclaimed request in `writes`.
    static func checkWriteResults(_ items: [JSONValue], for writes: [MiotPropWrite]) throws {
        var remaining = Array(writes.indices)
        for item in items {
            guard case .object(let fields) = item, fields["code"] != nil,
                  let siid = fields["siid"]?.integer, let piid = fields["piid"]?.integer else { continue }
            if let index = remaining.firstIndex(where: {
                writes[$0].siid == siid && writes[$0].piid == piid
                    && (fields["did"] == nil || fields["did"] == .null || fields["did"]?.idString == writes[$0].did)
            }) {
                remaining.remove(at: index)
            }
        }
        for item in items {
            guard case .object(let fields) = item else {
                throw MiioError.badResponse(L10n.tr("响应缺少返回码", "The response is missing a result code."))
            }
            if let rawCode = fields["code"] {
                guard let code = rawCode.integer else {
                    throw MiioError.badResponse(L10n.tr("响应缺少返回码", "The response is missing a result code."))
                }
                if code != 0 && code != 1 { throw MiioError.deviceError(code: code, message: Self.propertyError(code)) }
                continue
            }
            guard let index = remaining.firstIndex(where: { isWriteAcknowledgement(fields, for: writes[$0]) }) else {
                throw MiioError.badResponse(L10n.tr("响应缺少返回码", "The response is missing a result code."))
            }
            remaining.remove(at: index)
        }
    }

    private static func isWriteAcknowledgement(_ fields: [String: JSONValue], for write: MiotPropWrite) -> Bool {
        if let error = fields["error"], error != .null { return false }
        guard fields["siid"]?.integer == write.siid, fields["piid"]?.integer == write.piid else { return false }
        if let did = fields["did"], did != .null, did.idString != write.did { return false }
        if let value = fields["value"], value != .null, !sameWriteValue(value, write.value) { return false }
        return true
    }

    private static func sameWriteValue(_ lhs: JSONValue, _ rhs: JSONValue) -> Bool {
        if lhs == rhs { return true }
        if case .number(let a) = lhs, case .number(let b) = rhs, a.isFinite, b.isFinite {
            return abs(a - b) < 0.00001
        }
        return false
    }

    static func propertyError(_ code: Int?) -> String {
        switch code {
        case -4003: return L10n.tr("不支持或没有访问权限（-4003）", "Unsupported or access denied (-4003).")
        case -4004: return L10n.tr("参数错误（-4004）", "Invalid arguments (-4004).")
        case userAckTimeoutCode: return L10n.tr("设备未应答此属性（-9999）", "The device did not answer this property (-9999).")
        case .some(let code): return L10n.tr("设备返回错误（\(code)）", "Device error (\(code)).")
        case nil: return L10n.tr("设备响应缺少返回码或读数", "The response is missing a result code or reading.")
        }
    }
}

// MARK: - JSONValue access

// MijiaCore keeps its accessors internal; the LAN layer needs the same three.
extension JSONValue {
    subscript(key: String) -> JSONValue? {
        if case .object(let object) = self { return object[key] }
        return nil
    }

    var arrayValue: [JSONValue]? {
        if case .array(let array) = self { return array }
        return nil
    }

    /// Mi APIs send ids as numbers or strings.
    var idString: String? {
        switch self {
        case .string(let s): return s
        case .number(let n): return Int64(exactly: n).map(String.init) ?? String(n)
        default: return nil
        }
    }

    /// The value as an integer, or nil when Int cannot hold it. MijiaCore's `intValue` traps on NaN, infinity or a
    /// number past Int's range, and a device reply can contain any of them, including as a string such as "nan".
    public var integer: Int? {
        guard let d = doubleValue?.rounded(), d.isFinite else { return nil }
        return Int(exactly: d)
    }
}
