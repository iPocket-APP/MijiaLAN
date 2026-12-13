import Foundation
import MijiaCore
import MijiaHomeKitBridge
import MijiaLAN
import MijiaSupport
import Testing
@testable import MijiaLANApp

@MainActor
struct DiagnosticReportTests {
    @Test("An iPhone alert without a server request is preserved as client-side evidence in the same export")
    func homeResultWithoutTraffic() async throws {
        let suite = "test.mijialan.report.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let bridge = HomeKitBridgeController(vault: .init(load: { .missing }, save: { _ in false }), defaults: defaults, loopbackOnly: true)
        bridge.beginSetupDiagnostics()
        bridge.recordSetupResult(.alreadyInAnotherHome)
        let pairing = await bridge.pairingDiagnostics()
        let data = try #require(DiagnosticReport.json(
            snapshots: [], retryStates: [:], hidden: [], failures: [],
            bridge: .init(status: "stopped", paired: false, accessories: 0, keepsMacAwake: false),
            revisions: (structure: 0, values: 0), pairing: pairing))
        let report = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let findings = try #require(report["findings"] as? [[String: Any]])
        let attempt = try #require(findings.first { $0["kind"] as? String == "homeKitPairingAttempt" })
        #expect(attempt["homeResult"] as? String == "alreadyInAnotherHome")
        #expect(attempt["stage"] as? String == "noSetupOrNewTCPObserved")
        #expect(attempt["newTCPConnectionsSeen"] as? Int == 0)
        #expect(!findings.contains { $0["kind"] as? String == "homeKitHandshakeRejected" })
    }

    @Test("A report names the Home characteristics that fail to read and never carries a token or address")
    func allowList() throws {
        let token = "00112233445566778899aabbccddeeff"
        let schema = try #require(DeviceSchema.bundled(model: "dmaker.fan.p28"))
        let device = LocalDevice(did: "123", name: "落地扇", model: "dmaker.fan.p28", host: "192.168.31.57", token: token,
                                 mac: "AA:BB:CC:DD:EE:FF", specType: schema.type)
        var s = DeviceSnapshot(device: device, schema: schema, capabilities: DeviceCapabilityCatalog.capabilities(schema: schema, model: device.model),
                               health: LANDeviceHealth(state: .online, lastError: "timeout"))
        s.readings["p:2:3"] = DeviceReading(value: .number(9), code: 0)
        s.readings["p:2:1"] = DeviceReading(code: -4001, error: "rejected")
        let failure = HomeKitBridgeController.ReadFailure(deviceID: "123", service: "49", characteristic: "25", source: "p:2:1 direct", status: -70402)
        let data = try #require(DiagnosticReport.json(
            snapshots: [s], retryStates: [:], hidden: [], failures: [failure],
            bridge: .init(status: "running(port: 51826)", paired: true, accessories: 1, keepsMacAwake: false),
            revisions: (structure: 1, values: 2),
            discovery: .init(at: Date(), outcome: "completed", respondingDevices: 1, matchingDeviceIDs: ["123"],
                             addressChangedDeviceIDs: ["123"], addressChangesSaved: true),
            configuredDevices: [device, .init(did: "987", name: "no spec", model: "test.unknown.1",
                                                host: "192.168.31.58", token: token)]))

        let text = String(decoding: data, as: UTF8.self)
        for secret in [token, "192.168.31.57", "192.168.31.58", "AA:BB:CC:DD:EE:FF"] { #expect(!text.contains(secret)) }
        let json = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(json["paired"] as? Bool == true)
        #expect(json["schemaVersion"] as? Int == 3)
        #expect((json["lanDiscovery"] as? [String: Any])?["addressChangedDeviceIDs"] as? [String] == ["123"])
        #expect((json["configuredDevicesWithoutSnapshot"] as? [[String: Any]])?.first?["did"] as? String == "987")
        let row = try #require((json["devices"] as? [[String: Any]])?.first)
        #expect(row["specType"] as? String == schema.type)
        #expect(row["homeKitSupported"] as? Bool == true)
        #expect(row["lastError"] as? String == "timeout")
        let failures = try #require(row["homeKitReadFailures"] as? [[String: Any]])
        #expect(failures.count == 1)
        #expect(failures.first?["source"] as? String == "p:2:1 direct")
        #expect(failures.first?["status"] as? Int == -70402)
        let readings = try #require(row["readings"] as? [[String: Any]])
        #expect(readings.first { $0["id"] as? String == "p:2:1" }?["code"] as? Int == -4001)
        #expect(readings.first { $0["id"] as? String == "p:2:3" }?["value"] as? String == "9")
    }

    @Test("A report shows commands as sent, Home's view and held settings, and flags an ignored command and a tile without a main service")
    func commandsAndHome() throws {
        let model = "chunmi.health_pot.a1"
        let schema = try #require(DeviceSchema.bundled(model: model))
        let device = LocalDevice(did: "433", name: "养生壶", model: model, host: "192.168.1.199", token: "00112233445566778899aabbccddeeff")
        var s = DeviceSnapshot(device: device, schema: schema, capabilities: DeviceCapabilityCatalog.capabilities(schema: schema, model: model),
                               health: LANDeviceHealth(state: .online))
        s.readings["p:2:1"] = DeviceReading(value: .number(1), code: 0)
        s.prepared["p:2:3"] = .number(5)
        // The 2026-11-12 case: the start went out with a bare argument, got no reply, and reads went on working.
        var ignored = DeviceCommandRecord(at: Date(), source: .mac, capabilityID: "a:2:1",
                                          request: #"action {"aiid":1,"did":"433","in":[5],"siid":2}"#, statusBefore: 1)
        ignored.outcome = .failed; ignored.errorCode = "unanswered"; ignored.statusAfter = 1; ignored.onlineAfter = true
        var held = DeviceCommandRecord(at: Date(), source: .appleHome, capabilityID: "p:2:3", request: nil)
        held.outcome = .prepared; held.onlineAfter = true
        var link = LANLinkStats(since: Date())
        link.reads = 60; link.recentMilliseconds = [25, 118, 240, 307]
        let sensor = HomeKitBridgeController.PublishedService(key: "sensor:p:5:4", type: "Temperature Sensor", isPrimary: false, name: "温度", characteristics: [
            .init(type: "Current Temperature", source: "p:5:4 direct", value: .number(44), status: 0),
        ])
        let menu = HomeKitBridgeController.PublishedService(key: "control:p:2:3=5", type: "Switch", isPrimary: false, name: "下次菜单·保温", characteristics: [
            .init(type: "On", source: "p:2:3=5", value: .bool(true), status: 0),
        ])
        let data = try #require(DiagnosticReport.json(
            snapshots: [s], retryStates: [:], hidden: [], failures: [],
            bridge: .init(status: "running(port: 51826)", paired: true, accessories: 1, keepsMacAwake: false),
            revisions: (structure: 1, values: 2), commands: ["433": [held, ignored]],
            lan: ["433": LANDeviceDiagnostics(firmware: "2.1.8_0006", link: link)],
            home: ["433": [sensor, menu]], excludedServices: ["433": ["control:p:2:3=7"]]))

        let text = String(decoding: data, as: UTF8.self)
        for secret in ["00112233445566778899aabbccddeeff", "192.168.1.199"] { #expect(!text.contains(secret)) }
        let json = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let findings = try #require(json["findings"] as? [[String: Any]])
        #expect(findings.map { $0["kind"] as? String } == ["commandUnansweredWhileOnline", "noPrimaryHomeService"])
        #expect(findings[0]["request"] as? String == ignored.request)
        #expect(findings[1]["firstService"] as? String == "Temperature Sensor")
        #expect(findings[1]["switchesOn"] as? [String] == ["下次菜单·保温"])

        let row = try #require((json["devices"] as? [[String: Any]])?.first)
        #expect(row["firmware"] as? String == "2.1.8_0006")
        #expect(row["prepared"] as? [String: String] == ["p:2:3": "5"])
        let commands = try #require(row["commands"] as? [[String: Any]])
        #expect(commands.map { $0["source"] as? String } == ["appleHome", "mac"])
        #expect(commands[0]["request"] == nil)
        #expect(commands[1]["errorCode"] as? String == "unanswered")
        let linkRow = try #require(row["link"] as? [String: Any])
        #expect(linkRow["reads"] as? Int == 60)
        #expect(linkRow["p95Milliseconds"] as? Int == 307)
        let homeRow = try #require(row["home"] as? [String: Any])
        #expect(homeRow["excluded"] as? [String] == ["control:p:2:3=7"])
        let services = try #require(homeRow["services"] as? [[String: Any]])
        #expect(services.map { $0["primary"] as? Bool } == [false, false])
        #expect((services[1]["characteristics"] as? [[String: Any]])?.first?["value"] as? String == "true")
    }

    @Test("Without a mail app that takes attachments, the fallback link still addresses support with the subject and body")
    func mailtoFallback() throws {
        let body = "请描述遇到的问题：\n\n诊断文件 & 附件"
        let url = try #require(DiagnosticReport.mailtoURL(subject: "MijiaLAN 诊断信息 · 0.1.5 (6)", body: body))
        let components = try #require(URLComponents(url: url, resolvingAgainstBaseURL: false))
        #expect(components.scheme == "mailto")
        #expect(components.path == "contact@ipocket.xyz")
        #expect(components.queryItems?.first { $0.name == "subject" }?.value == "MijiaLAN 诊断信息 · 0.1.5 (6)")
        #expect(components.queryItems?.first { $0.name == "body" }?.value == body)
        #expect(!url.absoluteString.contains(" "))
    }

    @Test("Upload payload strips custom device names, live reading values, timestamps, ports, cloud DIDs, IPs, MACs, and tokens")
    func uploadPayloadRedaction() throws {
        let token = "00112233445566778899aabbccddeeff"
        let schema = try #require(DeviceSchema.bundled(model: "dmaker.fan.p28"))
        let device = LocalDevice(did: "109823741", name: "客厅-张三的卧室风扇", model: "dmaker.fan.p28",
                                 host: "192.168.31.57", token: token, mac: "AA:BB:CC:DD:EE:FF", specType: schema.type)
        var snapshot = DeviceSnapshot(
            device: device, schema: schema,
            capabilities: DeviceCapabilityCatalog.capabilities(schema: schema, model: device.model),
            health: LANDeviceHealth(
                state: .offline,
                lastError: "UDP timeout talking to 192.168.31.57 / fe80::1a2b:3c4d%en0 mac AA:BB:CC:DD:EE:FF key \(token) uri X-HM://0023ISYWY1A2B",
                lastSeen: ISO8601DateFormatter().date(from: "2026-12-13T01:00:00Z")
            )
        )
        snapshot.readings["p:2:1"] = DeviceReading(
            value: .bool(true),
            updatedAt: ISO8601DateFormatter().date(from: "2026-12-13T02:05:00Z"),
            code: -4001,
            error: "peer 192.168.31.57 rejected"
        )
        snapshot.readings["p:9:1"] = DeviceReading(
            value: .number(23.7),
            updatedAt: ISO8601DateFormatter().date(from: "2026-12-13T02:05:00Z"),
            code: 0
        )
        let missing = LocalDevice(did: "998877665", name: "主卧私密台灯", model: "vendor.light.unbundled",
                                  host: "192.168.31.58", token: token, mac: "AA:BB:CC:DD:EE:01",
                                  specType: "urn:miot-spec-v2:device:light:0000A001:vendor-unbundled:1")

        let data = try #require(DiagnosticReport.uploadJSON(
            snapshots: [snapshot], retryStates: [:], hidden: [], failures: [],
            bridge: .init(status: "running(port: 60973)", paired: true, accessories: 1, keepsMacAwake: false),
            withoutSpecs: [missing]
        ))

        let text = String(decoding: data, as: UTF8.self)
        for forbidden in [
            "客厅-张三的卧室风扇", "主卧私密台灯",
            "23.7", "60973", "2026-12-13T01:00:00Z", "2026-12-13T02:05:00Z",
            "109823741", "998877665", token, "Build ",
            "192.168.31.57", "192.168.31.58",
            "fe80::1a2b:3c4d", "AA:BB:CC:DD:EE:FF", "X-HM://0023ISYWY1A2B",
        ] {
            #expect(!text.contains(forbidden), "Leaked private fragment: \(forbidden)")
        }
        #expect(text.contains("urn:miot-spec-v2:device:light:0000A001:vendor-unbundled:1"))

        let json = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(json["schema"] as? Int == 2)
        #expect(json["recordedAt"] == nil)
        #expect(json["language"] == nil)
        #expect(json["bridge"] as? String == "running")
        let row = try #require((json["devices"] as? [[String: Any]])?.first)
        #expect(row["id"] as? String == "device-1")
        #expect(row["name"] == nil)
        #expect(row["did"] == nil)
        #expect(row["lastSeen"] == nil)
        let readings = try #require(row["readings"] as? [[String: Any]])
        let tempReading = try #require(readings.first { $0["id"] as? String == "p:9:1" })
        #expect(tempReading["value"] == nil)
        #expect(tempReading["valueKind"] as? String == "number")
        let missingRow = try #require((json["devicesWithoutSpecs"] as? [[String: Any]])?.first)
        #expect(missingRow["id"] as? String == "device-2")
        #expect(missingRow["name"] == nil)
    }

    @Test("Upload endpoint validation requires HTTPS outside localhost and parses receipt or rate-limit responses")
    func uploadTransportAndEndpointSecurity() async throws {
        #expect(throws: DiagnosticReport.UploadError.insecureEndpoint) {
            try DiagnosticReport.validateUploadEndpoint(try #require(URL(string: "http://diagnostics.ipocket.xyz/api/v1/diagnostics")))
        }
        try DiagnosticReport.validateUploadEndpoint(try #require(URL(string: "https://diagnostics.ipocket.xyz/api/v1/diagnostics")))
        try DiagnosticReport.validateUploadEndpoint(try #require(URL(string: "http://127.0.0.1:8787/api/v1/diagnostics")))

        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [StubDiagnosticsURLProtocol.self]
        let session = URLSession(configuration: config)
        defer { session.finishTasksAndInvalidate() }

        let endpoint = try #require(URL(string: "https://diagnostics.ipocket.xyz/api/v1/diagnostics?case=transport"))
        StubDiagnosticsURLProtocol.setHandler(for: endpoint) { request in
            #expect(request.httpMethod == "POST")
            #expect(request.value(forHTTPHeaderField: "Content-Type")?.contains("application/json") == true)
            let response = try #require(HTTPURLResponse(
                url: endpoint, statusCode: 201, httpVersion: nil,
                headerFields: ["Content-Type": "application/json"]
            ))
            let body = Data(#"{"code":"MJ-7K4P-9X2A","expiresAt":"2027-01-12T00:00:00Z","retentionDays":30}"#.utf8)
            return (response, body)
        }
        defer { StubDiagnosticsURLProtocol.removeHandler(for: endpoint) }

        let receipt = try await DiagnosticReport.sendUploadPayload(Data(#"{"schema":2}"#.utf8), to: endpoint, session: session)
        #expect(receipt == .init(code: "MJ-7K4P-9X2A", expiresAt: "2027-01-12T00:00:00Z", retentionDays: 30))

        StubDiagnosticsURLProtocol.setHandler(for: endpoint) { _ in
            let response = try #require(HTTPURLResponse(
                url: endpoint, statusCode: 429, httpVersion: nil,
                headerFields: ["Retry-After": "45"]
            ))
            return (response, Data(#"{"error":"rate limit exceeded"}"#.utf8))
        }
        await #expect(throws: DiagnosticReport.UploadError.rateLimited(retryAfterSeconds: 45)) {
            _ = try await DiagnosticReport.sendUploadPayload(Data(#"{"schema":2}"#.utf8), to: endpoint, session: session)
        }
    }

    @Test("AppModel enforces a 60-second cooldown after sending a diagnostic report")
    func clientOneMinuteCooldown() async throws {
        let suiteName = "com.mijialan.tests.cooldown.\(UUID().uuidString)"
        defer { UserDefaults.standard.removePersistentDomain(forName: suiteName) }
        let model = AppModel(
            environment: ["MIJIALAN_EPHEMERAL": "1", "MIJIALAN_SNAPSHOT": "1"],
            secretStorage: .memory(),
            ephemeralDefaultsSuite: suiteName
        )
        defer { model.shutdown() }

        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [StubDiagnosticsURLProtocol.self]
        let session = URLSession(configuration: config)
        defer { session.finishTasksAndInvalidate() }

        let endpoint = try #require(URL(string: "https://diagnostics.ipocket.xyz/api/v1/diagnostics?case=cooldown"))
        let counter = LockedCounter()
        StubDiagnosticsURLProtocol.setHandler(for: endpoint) { _ in
            counter.increment()
            let response = try #require(HTTPURLResponse(
                url: endpoint, statusCode: 201, httpVersion: nil,
                headerFields: ["Content-Type": "application/json"]
            ))
            let body = Data(#"{"code":"MJ-7K4P-9X2A","expiresAt":"2027-01-12T00:00:00Z","retentionDays":30}"#.utf8)
            return (response, body)
        }
        defer { StubDiagnosticsURLProtocol.removeHandler(for: endpoint) }

        model.sendDiagnostics(endpoint: endpoint, session: session)
        for _ in 0..<80 where model.diagnosticsUpload == .sending {
            try await Task.sleep(nanoseconds: 25_000_000)
        }
        #expect(counter.value == 1)
        #expect(model.diagnosticsUpload == .sent(.init(code: "MJ-7K4P-9X2A", expiresAt: "2027-01-12T00:00:00Z", retentionDays: 30)))
        #expect(model.remainingDiagnosticsCooldownSeconds() > 0)
        #expect(model.remainingDiagnosticsCooldownSeconds() <= 60)

        // Immediate second attempt within the 1-minute window is blocked locally without firing HTTP.
        model.sendDiagnostics(endpoint: endpoint, session: session)
        try await Task.sleep(nanoseconds: 80_000_000)
        #expect(counter.value == 1)
    }

    @Test("Issue feedback payload sanitizes PII/secrets in free text, omits empty feedback, and shares the 60s cooldown")
    func issueFeedbackRedactionAndSharedCooldown() async throws {
        // 1. Empty feedback is omitted cleanly
        let emptyData = try #require(DiagnosticReport.uploadJSON(
            snapshots: [], retryStates: [:], hidden: [], failures: [],
            bridge: .init(status: "running", paired: true, accessories: 0, keepsMacAwake: false),
            feedback: .init(category: nil, message: "   \n\t  ")
        ))
        let emptyJson = try #require(JSONSerialization.jsonObject(with: emptyData) as? [String: Any])
        #expect(emptyJson["feedback"] == nil)

        // 2. Free-text PII & secret scrubbing
        let rawMessage = """
        扫码 X-HM://0023ISYWY1A2B 或输入 123-45-678 连不上 192.168.31.57，\
        token 是 00112233445566778899aabbccddeeff，邮箱 alice@example.com，\
        手机 138-1234-5678 / 13987654321，设备 ID 109823741
        """
        let data = try #require(DiagnosticReport.uploadJSON(
            snapshots: [], retryStates: [:], hidden: [], failures: [],
            bridge: .init(status: "running", paired: false, accessories: 1, keepsMacAwake: false),
            feedback: .init(category: .pairing, message: rawMessage)
        ))
        let text = String(decoding: data, as: UTF8.self)
        for forbidden in [
            "X-HM://0023ISYWY1A2B", "123-45-678", "192.168.31.57",
            "00112233445566778899aabbccddeeff", "alice@example.com",
            "138-1234-5678", "13987654321", "109823741",
        ] {
            #expect(!text.contains(forbidden), "Leaked PII/secret in feedback: \(forbidden)")
        }
        let json = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let fb = try #require(json["feedback"] as? [String: Any])
        #expect(fb["category"] as? String == "pairing")
        let scrubbed = try #require(fb["message"] as? String)
        #expect(scrubbed.contains("[redacted-ip]"))
        #expect(scrubbed.contains("[redacted-email]"))
        #expect(scrubbed.contains("[redacted-setup-code]"))

        // 3. Shared 60-second cooldown across feedback and Settings diagnostic send
        let suiteName = "com.mijialan.tests.feedback.\(UUID().uuidString)"
        defer { UserDefaults.standard.removePersistentDomain(forName: suiteName) }
        let model = AppModel(
            environment: ["MIJIALAN_EPHEMERAL": "1", "MIJIALAN_SNAPSHOT": "1"],
            secretStorage: .memory(),
            ephemeralDefaultsSuite: suiteName
        )
        defer { model.shutdown() }

        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [StubDiagnosticsURLProtocol.self]
        let session = URLSession(configuration: config)
        defer { session.finishTasksAndInvalidate() }

        let endpoint = try #require(URL(string: "https://diagnostics.ipocket.xyz/api/v1/diagnostics?case=feedback"))
        let counter = LockedCounter()
        StubDiagnosticsURLProtocol.setHandler(for: endpoint) { _ in
            counter.increment()
            let response = try #require(HTTPURLResponse(
                url: endpoint, statusCode: 201, httpVersion: nil,
                headerFields: ["Content-Type": "application/json"]
            ))
            let body = Data(#"{"code":"MJ-8Q3W-4Z9M","expiresAt":"2027-01-12T00:00:00Z","retentionDays":30}"#.utf8)
            return (response, body)
        }
        defer { StubDiagnosticsURLProtocol.removeHandler(for: endpoint) }

        // Blank feedback must never fire a network request
        model.sendIssueFeedback(.init(), endpoint: endpoint, session: session)
        try await Task.sleep(nanoseconds: 50_000_000)
        #expect(counter.value == 0)
        #expect(model.feedbackUpload == .idle)

        // Valid feedback sends once and arms the shared cooldown
        model.sendIssueFeedback(.init(category: .control, message: "台灯在家庭 App 无响应"), endpoint: endpoint, session: session)
        for _ in 0..<80 where model.feedbackUpload == .sending {
            try await Task.sleep(nanoseconds: 25_000_000)
        }
        #expect(counter.value == 1)
        #expect(model.feedbackUpload == .sent(.init(code: "MJ-8Q3W-4Z9M", expiresAt: "2027-01-12T00:00:00Z", retentionDays: 30)))
        #expect(model.diagnosticsUpload == .idle)
        #expect(model.remainingDiagnosticsCooldownSeconds() > 0)

        // Neither feedback nor Settings sendDiagnostics can bypass the shared 60-second cooldown
        model.sendIssueFeedback(.init(category: .other, message: "第二次"), endpoint: endpoint, session: session)
        model.sendDiagnostics(endpoint: endpoint, session: session)
        try await Task.sleep(nanoseconds: 80_000_000)
        #expect(counter.value == 1)
    }

    @Test("Upload payload includes zero-privacy LAN, Home topology, command outcome, and finding codes while stripping service names, command payloads, and DIDs")
    func uploadEnrichedTechnicalDiagnosticsPrivacy() async throws {
        let token = "00112233445566778899aabbccddeeff"
        let tokenData = try #require(MiioToken.parse(token))
        let schema = try #require(DeviceSchema.bundled(model: "chunmi.health_pot.a1"))
        let device = LocalDevice(did: "306981113", name: "书房私密养生壶", model: "chunmi.health_pot.a1",
                                 host: "192.0.2.18", token: token, mac: "AA:BB:CC:DD:EE:99", specType: schema.type)
        let config = LocalHomeConfig(devices: [device])
        let transport = OverRangeMiioTransport(deviceID: 306_981_113, token: tokenData)
        let api = LANMiotAPI(config: { config }, transport: transport)
        let controller = DeviceController(api: api, config: { config })
        defer { controller.shutdown() }
        await controller.retry(did: "306981113")
        await controller.refreshForDiagnostics()
        let snapshot = try #require(controller.snapshots["306981113"])

        var failedCmd = DeviceCommandRecord(
            at: Date(), source: .appleHome, capabilityID: "a:2:1",
            request: #"action {"aiid":1,"did":"306981113","in":[{"piid":3,"value":5}],"siid":2}"#
        )
        failedCmd.outcome = .failed
        failedCmd.errorCode = "deviceError(code: -4004, host: 192.0.2.18, did: 306981113)"
        failedCmd.onlineAfter = true

        var link = LANLinkStats(since: Date())
        link.reads = 25; link.failures = 2; link.timeouts = 1
        let lanDiag = LANDeviceDiagnostics(
            firmware: "2.1.8_0006",
            link: link,
            readMethod: "get_properties",
            lastProbe: .init(at: Date(), trigger: "discovery", failure: LANFailureEvidence(MiioError.noEncryptedReply)),
            endpoint: .init(lastHelloAt: Date(), lastAuthenticatedReplyAt: Date(), batchLimit: 8, suppressedProperties: 2, backoffSeconds: 60, lastFallback: nil)
        )
        let published = [
            HomeKitBridgeController.PublishedService(
                key: "control:a:2:1=4", type: "Switch", isPrimary: false, name: "用户的私密烧水开关名",
                characteristics: [.init(type: "On", source: "kettleMenu(4)", value: .bool(true), status: 0)]
            ),
        ]

        let data = try #require(DiagnosticReport.uploadJSON(
            snapshots: [snapshot], retryStates: [:], hidden: [], failures: [],
            bridge: .init(status: "running(port: 51826)", paired: true, accessories: 1, keepsMacAwake: true),
            commands: ["306981113": [failedCmd]],
            lan: ["306981113": lanDiag],
            home: ["306981113": published],
            excludedServices: ["306981113": ["control:a:2:1=5"]],
            omittedServiceCounts: ["306981113": 3],
            discovery: .init(at: Date(), outcome: "completed", respondingDevices: 1, matchingDeviceIDs: ["306981113"], addressChangedDeviceIDs: ["306981113"], addressChangesSaved: true)
        ))

        let text = String(decoding: data, as: UTF8.self)
        for forbidden in [
            "书房私密养生壶", "用户的私密烧水开关名", "306981113", "192.0.2.18",
            "AA:BB:CC:DD:EE:99", token, "999999", #""value":5"#, "51826",
        ] {
            #expect(!text.contains(forbidden), "Leaked private fragment: \(forbidden)")
        }

        let json = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let findings = try #require(json["findings"] as? [String])
        #expect(findings.contains("noPrimaryHomeService"))
        #expect(findings.contains("deviceFoundAtDifferentAddress"))

        let row = try #require((json["devices"] as? [[String: Any]])?.first)
        let lanRow = try #require(row["lan"] as? [String: Any])
        #expect(lanRow["readMethod"] as? String == "get_properties")
        #expect(lanRow["firmware"] as? String == "2.1.8_0006")
        #expect(lanRow["probeFailure"] as? String == "helloWithoutEncryptedReply")
        #expect(lanRow["discoveryMatched"] as? Bool == true)
        #expect(lanRow["batchLimit"] as? Int == 8)
        #expect(lanRow["suppressedProperties"] as? Int == 2)

        let homeRow = try #require(row["home"] as? [String: Any])
        #expect(homeRow["excludedCount"] as? Int == 1)
        #expect(homeRow["omittedCount"] as? Int == 3)
        let firstService = try #require((homeRow["services"] as? [[String: Any]])?.first)
        #expect(firstService["name"] == nil)
        #expect(firstService["type"] as? String == "Switch")
        #expect(firstService["sources"] as? [String] == ["kettleMenu(4)"])

        let cmds = try #require(row["recentCommands"] as? [[String: Any]])
        #expect(cmds.count == 1)
        #expect(cmds[0]["request"] == nil)
        #expect(cmds[0]["source"] as? String == "appleHome")
        #expect(cmds[0]["capability"] as? String == "a:2:1")
        #expect(cmds[0]["outcome"] as? String == "failed")
        #expect((cmds[0]["errorCode"] as? String)?.contains("[redacted-ip]") == true)

        let readings = try #require(row["readings"] as? [[String: Any]])
        let badRow = try #require(readings.first { $0["id"] as? String == "p:5:33" })
        #expect(badRow["validationReason"] as? String == "aboveMaximum")
    }
}

private final class LockedCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    func increment() { lock.withLock { count += 1 } }
    var value: Int { lock.withLock { count } }
}

private final class StubDiagnosticsURLProtocol: URLProtocol, @unchecked Sendable {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var handlers: [URL: (URLRequest) throws -> (HTTPURLResponse, Data)] = [:]

    static func setHandler(for url: URL, _ handler: @escaping (URLRequest) throws -> (HTTPURLResponse, Data)) {
        lock.withLock { handlers[url] = handler }
    }

    static func removeHandler(for url: URL) {
        lock.withLock { handlers[url] = nil }
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        let handler = Self.lock.withLock { request.url.flatMap { Self.handlers[$0] } }
        guard let handler else {
            client?.urlProtocol(self, didFailWithError: URLError(.badServerResponse))
            return
        }
        do {
            let (response, data) = try handler(request)
            client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: data)
            client?.urlProtocolDidFinishLoading(self)
        } catch {
            client?.urlProtocol(self, didFailWithError: error)
        }
    }

    override func stopLoading() {}
}

private struct OverRangeMiioTransport: MiioTransport {
    let deviceID: UInt32
    let token: Data

    func exchange(_ packet: Data, host: String, port: UInt16, timeout: TimeSpan) async throws -> Data {
        if packet == MiioPacket.hello {
            var reply = [UInt8]([0x21, 0x31, 0x00, 0x20, 0, 0, 0, 0])
            reply += withUnsafeBytes(of: deviceID.bigEndian, Array.init)
            reply += withUnsafeBytes(of: UInt32(100).bigEndian, Array.init)
            reply += [UInt8](repeating: 0xFF, count: 16)
            return Data(reply)
        }
        let (_, payload) = try MiioPacket.decode(packet, token: token)
        let rawData = Data(payload.prefix { $0 != 0 })
        let req = (try? JSONSerialization.jsonObject(with: rawData) as? [String: Any]) ?? [:]
        let id = req["id"] as? Int ?? 1
        if req["method"] as? String == "miIO.info" {
            let infoData = try JSONSerialization.data(withJSONObject: ["id": id, "result": ["model": "chunmi.health_pot.a1", "fw_ver": "2.1.8_0006"]])
            return try MiioPacket.encode(infoData + [0], token: token, deviceID: deviceID, stamp: 101)
        }
        let params = req["params"] as? [[String: Any]] ?? []
        let items: [[String: Any]] = params.map { item in
            let siid = item["siid"] as? Int ?? 2
            let piid = item["piid"] as? Int ?? 1
            let val: Any = (siid == 5 && piid == 33) ? 999_999 : (piid == 1 && siid == 2 ? 1 : 1)
            return ["did": String(deviceID), "siid": siid, "piid": piid, "code": 0, "value": val]
        }
        let respData = try JSONSerialization.data(withJSONObject: ["id": id, "result": items])
        return try MiioPacket.encode(respData + [0], token: token, deviceID: deviceID, stamp: 101)
    }

    func broadcast(_ packet: Data, port: UInt16, duration: TimeSpan, rounds: Int) async throws -> [MiioDatagram] {
        []
    }
}
