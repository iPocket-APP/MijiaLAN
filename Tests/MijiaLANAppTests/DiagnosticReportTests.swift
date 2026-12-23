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

    @Test("Previously imported all-GATT Bluetooth Mesh devices show an explicit UI issue and emit bluetoothMeshUnsupported in diagnostics")
    func bluetoothMeshDiagnosticsAndConnectionIssue() throws {
        let meshSpec = #"""
        {"type": "urn:miot-spec-v2:device:switch:0000A003:scc-bln24:1:0000D010", "services": [
          {"iid": 1, "type": "urn:miot-spec-v2:service:device-information:00007801:scc-bln24:1", "properties": [
            {"iid": 1, "type": "urn:miot-spec-v2:property:manufacturer:00000001:scc-bln24:1", "format": "string", "access": ["read"], "gatt-access": []}
          ]},
          {"iid": 2, "type": "urn:miot-spec-v2:service:switch:0000780C:scc-bln24:1", "description": "First Switch Service", "properties": [
            {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:scc-bln24:1", "format": "bool",
             "access": ["read", "write", "notify"], "gatt-access": ["read", "write", "notify"]}
          ]}
        ]}
        """#
        let schema = try JSONDecoder().decode(DeviceSchema.self, from: Data(meshSpec.utf8))
        let device = LocalDevice(did: "8801", name: "四键开关", model: "scc.switch.bln24",
                                 host: "192.0.2.88", token: String(repeating: "a", count: 32), specType: schema.type)
        var snapshot = DeviceSnapshot(
            device: device, schema: schema,
            capabilities: DeviceCapabilityCatalog.capabilities(schema: schema, model: device.model),
            health: LANDeviceHealth(state: .offline, lastError: "timeout")
        )
        #expect(snapshot.isUnsupportedBluetoothMesh)

        let zhIssue = L10n.$overrideLanguage.withValue(.zhHans) { ConnectionIssue(snapshot: snapshot) }
        #expect(zhIssue.title == "蓝牙 Mesh")
        #expect(zhIssue.needsAttention)
        #expect(zhIssue.message.contains("蓝牙网关"))

        let enIssue = L10n.$overrideLanguage.withValue(.en) { ConnectionIssue(snapshot: snapshot) }
        #expect(enIssue.title == "Bluetooth Mesh")
        #expect(enIssue.needsAttention)

        let localData = try #require(DiagnosticReport.json(
            snapshots: [snapshot], retryStates: [:], hidden: [], failures: [],
            bridge: .init(status: "running", paired: true, accessories: 1, keepsMacAwake: true),
            revisions: (structure: 1, values: 1)
        ))
        let localJson = try #require(JSONSerialization.jsonObject(with: localData) as? [String: Any])
        let localFindings = try #require(localJson["findings"] as? [[String: Any]])
        #expect(localFindings.contains { $0["kind"] as? String == "bluetoothMeshUnsupported" && $0["did"] as? String == "8801" })
        let localRow = try #require((localJson["devices"] as? [[String: Any]])?.first)
        #expect(localRow["bluetoothGattOnly"] as? Bool == true)

        let uploadData = try #require(DiagnosticReport.uploadJSON(
            snapshots: [snapshot], retryStates: [:], hidden: [], failures: [],
            bridge: .init(status: "running", paired: true, accessories: 1, keepsMacAwake: true)
        ))
        let uploadJson = try #require(JSONSerialization.jsonObject(with: uploadData) as? [String: Any])
        let uploadFindings = try #require(uploadJson["findings"] as? [String])
        #expect(uploadFindings.contains("bluetoothMeshUnsupported"))
        let uploadRow = try #require((uploadJson["devices"] as? [[String: Any]])?.first)
        #expect(uploadRow["bluetoothGattOnly"] == nil)

        // If a device actually comes online over LAN, is still probing (.unknown), replied with tokenRejected,
        // or was added via manual LAN handshake / explicit Wi-Fi pid, it is never misclassified as Bluetooth Mesh.
        snapshot.health = LANDeviceHealth(state: .online, lastSeen: Date())
        #expect(!snapshot.isUnsupportedBluetoothMesh)

        snapshot.health = LANDeviceHealth(state: .unknown)
        #expect(!snapshot.isUnsupportedBluetoothMesh)

        snapshot.health = LANDeviceHealth(state: .tokenRejected, lastError: "checksum")
        #expect(!snapshot.isUnsupportedBluetoothMesh)

        var manualMeshLike = snapshot
        manualMeshLike.health = LANDeviceHealth(state: .offline, lastError: "timeout")
        manualMeshLike.device.addedVia = "manual"
        #expect(!manualMeshLike.isUnsupportedBluetoothMesh)

        var comboWifi = snapshot
        comboWifi.health = LANDeviceHealth(state: .offline, lastError: "timeout")
        comboWifi.device.cloudPid = 8
        #expect(!comboWifi.isUnsupportedBluetoothMesh)
    }

    @Test("Upload payload folds unread offline slots and -70402 noise, emits zero-privacy subnet/VPN/protocol/skipped summaries, and supports up to 256 KiB")
    func zeroPrivacyNetworkProtocolFoldingAnd256KiBLimit() async throws {
        #expect(DiagnosticReport.maxUploadBytes == 256 * 1024)

        let fanSchema = try #require(DeviceSchema.bundled(model: "dmaker.fan.p28"))
        let token = "00112233445566778899aabbccddeeff"
        let offlineCrossSubnet = LocalDevice(
            did: "550011", name: "次卧风扇", model: "dmaker.fan.p28",
            host: "10.0.99.25", token: token, specType: fanSchema.type,
            cloudPid: 8, addedVia: "cloud"
        )
        let offlineDupHost = LocalDevice(
            did: "550012", name: "书房无规格插座", model: "cuco.plug.v3",
            host: "192.168.31.88", token: token, cloudPid: 0, addedVia: "manual"
        )
        let onlineSameSubnet = LocalDevice(
            did: "550013", name: "客厅风扇", model: "dmaker.fan.p28",
            host: "192.168.31.88", token: token, specType: fanSchema.type,
            cloudPid: 0, addedVia: "cloud"
        )

        let offlineSnapshot = DeviceSnapshot(
            device: offlineCrossSubnet, schema: fanSchema,
            capabilities: DeviceCapabilityCatalog.capabilities(schema: fanSchema, model: offlineCrossSubnet.model),
            health: LANDeviceHealth(state: .offline, lastError: "timeout")
        )
        var onlineSnapshot = DeviceSnapshot(
            device: onlineSameSubnet, schema: fanSchema,
            capabilities: DeviceCapabilityCatalog.capabilities(schema: fanSchema, model: onlineSameSubnet.model),
            health: LANDeviceHealth(state: .online, lastSeen: Date())
        )
        onlineSnapshot.readings["p:2:1"] = DeviceReading(value: .bool(true), code: 0)

        let failures: [HomeKitBridgeController.ReadFailure] = [
            // Offline device -70402 entries should fold into offlineReadFailureCount
            .init(deviceID: "550011", service: "B7", characteristic: "B0", source: "p:2:1 active", status: -70402),
            .init(deviceID: "550011", service: "49", characteristic: "25", source: "p:2:4 direct", status: -70402),
            // Online device -70402 entry is a genuine warning and must stay expanded
            .init(deviceID: "550013", service: "49", characteristic: "25", source: "p:2:5 direct", status: -70402),
        ]

        let skipped: [SkippedDevice] = [
            .init(did: "7701", name: "私密主卧四键开关", model: "scc.switch.bln24", reason: "蓝牙 Mesh 设备（需通过网关，局域网直连协议不支持）"),
            .init(did: "7702", name: "私密儿童房四键开关", model: "scc.switch.bln24", reason: "蓝牙 Mesh 设备（需通过网关，局域网直连协议不支持）"),
            .init(did: "7703", name: "私密红外空调", model: "miir.aircondition.ir01", reason: "红外虚拟设备（需通过红外遥控器，不支持局域网直连）"),
        ]

        let interfaces: [DiagnosticReport.LocalIPv4Interface] = [
            .init(
                name: "en0",
                address: try #require(DiagnosticReport.parseIPv4Address("192.168.31.10")),
                netmask: try #require(DiagnosticReport.parseIPv4Address("255.255.255.0")),
                isTunnel: false
            ),
            .init(
                name: "utun4",
                address: try #require(DiagnosticReport.parseIPv4Address("198.18.0.1")),
                netmask: try #require(DiagnosticReport.parseIPv4Address("255.254.0.0")),
                isTunnel: true
            ),
        ]

        let data = try #require(DiagnosticReport.uploadJSON(
            snapshots: [offlineSnapshot, onlineSnapshot],
            retryStates: [:],
            hidden: [],
            failures: failures,
            bridge: .init(status: "running", paired: true, accessories: 2, keepsMacAwake: true),
            withoutSpecs: [offlineDupHost],
            skipped: skipped,
            discovery: .init(at: Date(), outcome: "completed", respondingDevices: 4, matchingDeviceIDs: ["550013"], addressChangedDeviceIDs: []),
            interfaces: interfaces
        ))

        let rawText = String(decoding: data, as: UTF8.self)
        for secret in [
            "192.168.31.10", "192.168.31.88", "10.0.99.25", "198.18.0.1",
            "en0", "utun4", "私密主卧四键开关", "私密儿童房四键开关", "私密红外空调",
            "550011", "550012", "550013", "7701", "7702", "7703",
        ] {
            #expect(!rawText.contains(secret), "Leaked private value: \(secret)")
        }

        let json = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let net = try #require(json["network"] as? [String: Any])
        #expect(net["ipv4Interfaces"] as? Int == 1)
        #expect(net["utunActive"] as? Bool == true)
        #expect(net["multipleDeviceSubnets"] as? Bool == true)
        #expect(net["duplicateHostCount"] as? Int == 1)

        let disc = try #require(json["lanDiscovery"] as? [String: Any])
        #expect(disc["outcome"] as? String == "completed")
        #expect(disc["respondingCount"] as? Int == 4)
        #expect(disc["matchedCount"] as? Int == 1)

        let topFindings = try #require(json["findings"] as? [String])
        #expect(topFindings.contains("deviceOnDifferentSubnet"))
        #expect(topFindings.contains("vpnTunnelActive"))

        let skippedRows = try #require(json["skippedDevices"] as? [[String: Any]])
        #expect(skippedRows.count == 2)
        let meshSkip = try #require(skippedRows.first { $0["model"] as? String == "scc.switch.bln24" })
        #expect(meshSkip["reason"] as? String == "bluetoothMesh")
        #expect(meshSkip["count"] as? Int == 2)

        let devices = try #require(json["devices"] as? [[String: Any]])
        let offlineRow = try #require(devices.first { $0["health"] as? String == "offline" })
        #expect((offlineRow["readings"] as? [[String: Any]])?.isEmpty == true)
        #expect((offlineRow["readableCount"] as? Int ?? 0) > 5)
        #expect(offlineRow["unreadCount"] as? Int == offlineRow["readableCount"] as? Int)
        #expect(offlineRow["offlineReadFailureCount"] as? Int == 2)
        #expect((offlineRow["homeKitReadFailures"] as? [[String: Any]])?.isEmpty == true)
        #expect((offlineRow["lan"] as? [String: Any])?["subnetRelation"] as? String == "differentSubnet")
        #expect((offlineRow["findings"] as? [String])?.contains("deviceOnDifferentSubnet") == true)
        let proto = try #require(offlineRow["protocol"] as? [String: Any])
        #expect(proto["specAccess"] as? String == "miot")
        #expect(proto["cloudPid"] as? Int == 8)
        #expect(proto["addedVia"] as? String == "cloud")

        let onlineRow = try #require(devices.first { $0["health"] as? String == "online" })
        #expect((onlineRow["homeKitReadFailures"] as? [[String: Any]])?.count == 1)
        #expect(onlineRow["offlineReadFailureCount"] == nil)
        #expect((onlineRow["lan"] as? [String: Any])?["subnetRelation"] as? String == "sameSubnet")

        // Verify > 64 KiB payload succeeds locally while > 256 KiB throws payloadTooLarge
        let endpoint = try #require(URL(string: "https://diagnostics.ipocket.xyz/api/v1/diagnostics?case=size256"))
        let sessionConfig = URLSessionConfiguration.ephemeral
        sessionConfig.protocolClasses = [StubDiagnosticsURLProtocol.self]
        let session = URLSession(configuration: sessionConfig)
        defer { session.finishTasksAndInvalidate() }
        StubDiagnosticsURLProtocol.setHandler(for: endpoint) { _ in
            let response = try #require(HTTPURLResponse(url: endpoint, statusCode: 201, httpVersion: nil, headerFields: ["Content-Type": "application/json"]))
            return (response, Data(#"{"code":"MJ-256K-TEST","expiresAt":"2027-01-12T00:00:00Z","retentionDays":30}"#.utf8))
        }
        defer { StubDiagnosticsURLProtocol.removeHandler(for: endpoint) }

        let payload100K = Data(repeating: UInt8(ascii: " "), count: 100 * 1024)
        let receipt = try await DiagnosticReport.sendUploadPayload(payload100K, to: endpoint, session: session)
        #expect(receipt.code == "MJ-256K-TEST")

        let payload260K = Data(repeating: UInt8(ascii: " "), count: 260 * 1024)
        await #expect(throws: DiagnosticReport.UploadError.payloadTooLarge) {
            _ = try await DiagnosticReport.sendUploadPayload(payload260K, to: endpoint, session: session)
        }

        // Category-specific feedback placeholders cover every category in both languages
        for category in [nil] + DiagnosticReport.FeedbackCategory.allCases.map(Optional.some) {
            let zh = L10n.$overrideLanguage.withValue(.zhHans) { ControlCenterFeedback.placeholder(for: category) }
            let en = L10n.$overrideLanguage.withValue(.en) { ControlCenterFeedback.placeholder(for: category) }
            #expect(!zh.isEmpty)
            #expect(!en.isEmpty)
            #expect(zh != en)
        }
    }

    @Test("portRefused, importedOfflineInCloud, and lanDiscoveryBlocked surface clearly in diagnostics and local hints")
    @MainActor
    func portRefusedCloudOfflineAndDiscoveryBlocked() throws {
        #expect(LANFailureEvidence(MiioError.portRefused).kind == .portRefused)

        let dev = LocalDevice(
            did: "offline-1",
            name: "炸锅",
            model: "careli.fryer.maf07c",
            host: "192.168.31.20",
            token: "00112233445566778899aabbccddeeff",
            cloudOnlineAtImport: false
        )
        let schema = try #require(DeviceSchema.load(model: dev.model, specType: nil, archive: .standard))
        let snap = DeviceSnapshot(
            device: dev,
            schema: schema,
            capabilities: DeviceCapabilityCatalog.capabilities(schema: schema, model: dev.model),
            health: LANDeviceHealth(state: .offline, lastError: MiioError.timeout.localizedDescription)
        )
        let findings = DiagnosticReport.findings(snapshots: [snap], failures: [:], commands: [:], lan: [:], home: [:])
        #expect(findings.contains { $0["kind"] as? String == "importedOfflineInCloud" })

        let seed = LocalHomeConfig(devices: [dev]).encoded()!
        let storage = SecretVault.Storage.memory()
        let vault = SecretVault(storage: storage)
        _ = vault.set(seed, for: AppModel.configAccount)
        let suite = "com.mijialan.tests.ephem.disc.\(UUID().uuidString)"
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let model = AppModel(
            environment: ["MIJIALAN_EPHEMERAL": "1", "MIJIALAN_SNAPSHOT": "1"],
            secretStorage: storage,
            ephemeralDefaultsSuite: suite
        )
        defer { model.shutdown() }
        let disc = AppModel.RediscoveryEvidence(at: Date(), outcome: "completed", respondingDevices: 0)
        let hints = DiagnosticReport.localEnvironmentHints(model: model, interfaces: [], discovery: disc)
        #expect(hints.contains { $0.kind == .lanDiscoveryBlocked(discoveryFailed: false, hasOnlineDevices: false) })

        let data = try #require(DiagnosticReport.uploadJSON(
            snapshots: [snap],
            retryStates: [:],
            hidden: [],
            failures: [],
            bridge: .init(status: "running", paired: false, accessories: 0, keepsMacAwake: true),
            discovery: disc
        ))
        let json = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let codes = json["findings"] as? [String] ?? []
        #expect(codes.contains("importedOfflineInCloud"))
        #expect(codes.contains("lanDiscoveryBlocked"))
    }

    @Test("Virtual interfaces are excluded from LAN subnet checks unless none are physical")
    func virtualInterfacesExcludedFromSubnetEvaluation() throws {
        let phys = DiagnosticReport.LocalIPv4Interface(
            name: "en0",
            address: try #require(DiagnosticReport.parseIPv4Address("192.168.31.10")),
            netmask: try #require(DiagnosticReport.parseIPv4Address("255.255.255.0")),
            isTunnel: false,
            isVirtual: false
        )
        let vm = DiagnosticReport.LocalIPv4Interface(
            name: "bridge100",
            address: try #require(DiagnosticReport.parseIPv4Address("192.168.64.1")),
            netmask: try #require(DiagnosticReport.parseIPv4Address("255.255.255.0")),
            isTunnel: false,
            isVirtual: true
        )
        let dev = LocalDevice(
            did: "vm-dev",
            name: "设备",
            model: "yeelink.light.lamp4",
            host: "192.168.64.5",
            token: "00112233445566778899aabbccddeeff"
        )
        let withPhysical = DiagnosticReport.evaluateNetworkEnvironment(devices: [dev], interfaces: [phys, vm])
        #expect(withPhysical.ipv4Interfaces == 1)
        #expect(withPhysical.subnetByDeviceID["vm-dev"] == .differentSubnet)

        let virtualOnly = DiagnosticReport.evaluateNetworkEnvironment(devices: [dev], interfaces: [vm])
        #expect(virtualOnly.ipv4Interfaces == 1)
        #expect(virtualOnly.subnetByDeviceID["vm-dev"] == .sameSubnet)
    }

    @Test("ConnectionIssue prioritizes checking, tokenRejected, permissionDenied, and portRefused over cloudOffline")
    func connectionIssuePrecedence() throws {
        let dev = LocalDevice(
            did: "issue-1",
            name: "台灯",
            model: "yeelink.light.lamp4",
            host: "192.168.31.20",
            token: "00112233445566778899aabbccddeeff",
            cloudOnlineAtImport: false
        )
        let schema = try #require(DeviceSchema.load(model: dev.model, specType: nil, archive: .standard))
        let caps = DeviceCapabilityCatalog.capabilities(schema: schema, model: dev.model)
        func issue(state: LANDeviceHealth.State, error: String?) -> ConnectionIssue {
            ConnectionIssue(snapshot: DeviceSnapshot(
                device: dev, schema: schema, capabilities: caps,
                health: LANDeviceHealth(state: state, lastError: error)
            ))
        }
        L10n.$overrideLanguage.withValue(.zhHans) {
            #expect(issue(state: .unknown, error: nil).title == "检测中")
            #expect(issue(state: .tokenRejected, error: MiioError.checksumMismatch.localizedDescription).title == "需要重新导入")
            #expect(issue(state: .offline, error: MiioError.permissionDenied.localizedDescription).title == "本地网络受限")
            #expect(issue(state: .offline, error: MiioError.portRefused.localizedDescription).title == "端口拒绝连接")
            #expect(issue(state: .offline, error: MiioError.timeout.localizedDescription).title == "云端离线")
        }
    }

    @Test("confirmImportHome removes previously imported cloud devices from other homes while keeping manual devices")
    func confirmImportHomeRemovesOtherHomeCloudDevicesOnly() async throws {
        let suite = "com.mijialan.tests.multihome.\(UUID().uuidString)"
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let storage = SecretVault.Storage.memory()
        let vault = SecretVault(storage: storage)
        let token = "00112233445566778899aabbccddeeff"
        let seed = LocalHomeConfig(devices: [
            LocalDevice(did: "2", name: "老家云端灯", model: "yeelink.light.lamp4", host: "192.168.2.10", token: token, addedVia: "cloud"),
            LocalDevice(did: "3", name: "老家手动灯", model: "yeelink.light.lamp4", host: "192.168.2.11", token: token, addedVia: "manual"),
        ]).encoded()!
        let session = MiSession(userId: "123456789", cUserId: "fixture", ssecurity: "AAAAAAAAAAAAAAAAAAAAAA==",
                                serviceToken: "remembered-session", region: "cn")
        #expect(vault.set(seed, for: AppModel.configAccount))
        #expect(vault.set(try JSONEncoder().encode(session), for: AppModel.rememberedSessionAccount))

        let transport = MultiHomeStubTransport(token: token)
        let model = AppModel(
            environment: ["MIJIALAN_EPHEMERAL": "1", "MIJIALAN_SNAPSHOT": "1"],
            secretStorage: storage,
            cloudTransport: transport,
            ephemeralDefaultsSuite: suite
        )
        defer { model.shutdown() }

        let task = model.startCloudImport()
        await task.value
        guard case .selectingHome(let homes, let total) = model.importState else {
            Issue.record("Expected selectingHome, got \(model.importState)")
            return
        }
        #expect(homes.count == 2)
        #expect(total == 3)

        model.confirmImportHome(homeID: "home-a")
        let remaining = Set(model.config.devices.map(\.did))
        #expect(remaining == Set(["1", "3"]))
    }

    @Test("Local fix verification diffs baseline findings, protocol models, and three-state verdicts without network calls")
    func localFixEvaluationAndCodeNormalization() {
        #expect(DiagnosticReport.normalizeReportCode("  mj-7k4p 9x2a ") == "MJ-7K4P-9X2A")
        #expect(DiagnosticReport.normalizeReportCode("7k4p9x2a") == "MJ-7K4P-9X2A")
        #expect(DiagnosticReport.normalizeReportCode("MJ-0000-1111") == nil) // 0 and 1 excluded from alphabet

        #expect(DiagnosticReport.compareVersions(current: ("0.5.4", "55"), recorded: ("0.5.3", "54")) == .orderedDescending)
        #expect(DiagnosticReport.compareVersions(current: ("0.5.4", "55"), recorded: ("0.5.4", "54")) == .orderedDescending)
        #expect(DiagnosticReport.compareVersions(current: ("0.5.4", "55"), recorded: ("0.5.4", "55")) == .orderedSame)

        let brokenBaseline = DiagnosticReport.BaselineSnapshot(
            paired: true,
            deviceCount: 3,
            offlineCount: 1,
            offlineModels: ["yeelink.light.ceiling10"],
            tokenRejectedModels: ["yeelink.light.ceiling10"],
            protocolErrorModels: ["dmaker.airfresh.a1"],
            differentSubnetCount: 1,
            missingSpecCount: 0,
            missingSpecModels: [],
            homeFailureCount: 4,
            findingCodes: ["tokenRejected", "deviceOnDifferentSubnet", "propertyActionFailed", "homeKitReadFailures"]
        )

        // 1. Protocol issue still reproducing -> .issuesPersist
        let stillBrokenCurrent = DiagnosticReport.BaselineSnapshot(
            paired: true,
            deviceCount: 3,
            offlineCount: 0,
            offlineModels: [],
            protocolErrorModels: ["dmaker.airfresh.a1"],
            missingSpecCount: 0,
            missingSpecModels: [],
            homeFailureCount: 2,
            findingCodes: ["propertyActionFailed", "homeKitReadFailures"]
        )
        let persistingCheck = DiagnosticReport.evaluateLocalFix(
            against: brokenBaseline,
            category: .control,
            current: stillBrokenCurrent
        )
        #expect(persistingCheck.verdict == .issuesPersist)
        #expect(persistingCheck.resolvedFindings == ["tokenRejected", "deviceOnDifferentSubnet"])
        #expect(persistingCheck.persistingFindings == ["propertyActionFailed", "homeKitReadFailures"])

        // 2. Protocol & HomeKit failures completely fixed after update, only user's offline/tokenRejected light remains -> .improved
        let improvedCurrent = DiagnosticReport.BaselineSnapshot(
            paired: true,
            deviceCount: 3,
            offlineCount: 1,
            offlineModels: ["yeelink.light.ceiling10"],
            tokenRejectedModels: ["yeelink.light.ceiling10"],
            protocolErrorModels: [],
            differentSubnetCount: 0,
            missingSpecCount: 0,
            missingSpecModels: [],
            homeFailureCount: 0,
            findingCodes: ["tokenRejected"]
        )
        let improvedCheck = DiagnosticReport.evaluateLocalFix(
            against: brokenBaseline,
            category: .control,
            current: improvedCurrent
        )
        #expect(improvedCheck.verdict == .improved)
        #expect(improvedCheck.resolvedProtocolModels == ["dmaker.airfresh.a1"])

        // 3. Everything cleared -> .looksResolved
        let healedCurrent = DiagnosticReport.BaselineSnapshot(
            paired: true,
            deviceCount: 3,
            offlineCount: 0,
            offlineModels: [],
            missingSpecCount: 0,
            missingSpecModels: [],
            homeFailureCount: 0,
            findingCodes: []
        )
        let resolvedCheck = DiagnosticReport.evaluateLocalFix(
            against: brokenBaseline,
            category: .control,
            current: healedCurrent
        )
        #expect(resolvedCheck.verdict == .looksResolved)
        #expect(resolvedCheck.persistingFindings.isEmpty)
    }

    @Test("Post-update local follow-up workflow persists zero-token local baselines, never makes status queries, and clears resolved records offline")
    func postUpdateFollowUpWorkflow() async throws {
        let diagSuiteName = "com.mijialan.tests.diagpersist.\(UUID().uuidString)"
        let sharedDiagDefaults = try #require(UserDefaults(suiteName: diagSuiteName))
        defer { sharedDiagDefaults.removePersistentDomain(forName: diagSuiteName) }

        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [StubDiagnosticsURLProtocol.self]
        let session = URLSession(configuration: config)
        defer { session.finishTasksAndInvalidate() }

        let uploadURL = try #require(URL(string: "https://diagnostics.ipocket.xyz/api/v1/diagnostics?case=followup"))
        defer {
            StubDiagnosticsURLProtocol.removeHandler(for: uploadURL)
        }

        let httpCounter = LockedCounter()
        let capturedBodies = LockedBodies()

        StubDiagnosticsURLProtocol.setHandler(for: uploadURL) { request in
            httpCounter.increment()
            if let body = readURLRequestBody(request) {
                capturedBodies.append(body)
            }
            let callIndex = httpCounter.value
            let response = try #require(HTTPURLResponse(
                url: uploadURL, statusCode: 201, httpVersion: nil,
                headerFields: ["Content-Type": "application/json"]
            ))
            if callIndex == 1 {
                let json = #"{"code":"MJ-7K4P-9X2A","expiresAt":"2027-01-20T00:00:00Z","retentionDays":30}"#
                return (response, Data(json.utf8))
            } else {
                let json = #"{"code":"MJ-8M3Q-4W5E","expiresAt":"2027-01-22T00:00:00Z","retentionDays":30,"parentCode":"MJ-7K4P-9X2A"}"#
                return (response, Data(json.utf8))
            }
        }

        // 1. User submits an issue on v0.5.3 (54)
        let suiteV1 = "com.mijialan.tests.ephem1.\(UUID().uuidString)"
        defer { UserDefaults.standard.removePersistentDomain(forName: suiteV1) }
        do {
            let modelV1 = AppModel(
                environment: ["MIJIALAN_EPHEMERAL": "1", "MIJIALAN_SNAPSHOT": "1"],
                secretStorage: .memory(),
                ephemeralDefaultsSuite: suiteV1,
                diagnosticsDefaults: sharedDiagDefaults,
                appVersionOverride: ("0.5.3", "54")
            )
            defer { modelV1.shutdown() }

            modelV1.sendIssueFeedback(
                .init(category: .offline, message: "新风机在家庭显示无响应"),
                endpoint: uploadURL,
                session: session
            )
            for _ in 0..<80 where modelV1.feedbackUpload == .sending {
                try await Task.sleep(nanoseconds: 25_000_000)
            }
            #expect(modelV1.savedDiagnosticRecord?.code == "MJ-7K4P-9X2A")
            #expect(modelV1.savedDiagnosticRecord?.appVersion == "0.5.3")
            #expect(!modelV1.hasUpdatedSinceSavedDiagnostic)
        }

        #expect(httpCounter.value == 1)

        // 2. App updates to v0.5.4 (55) and relaunches: loads saved record locally with ZERO background HTTP calls
        let suiteV2 = "com.mijialan.tests.ephem2.\(UUID().uuidString)"
        defer { UserDefaults.standard.removePersistentDomain(forName: suiteV2) }
        let modelV2 = AppModel(
            environment: ["MIJIALAN_EPHEMERAL": "1", "MIJIALAN_SNAPSHOT": "1"],
            secretStorage: .memory(),
            ephemeralDefaultsSuite: suiteV2,
            diagnosticsDefaults: sharedDiagDefaults,
            appVersionOverride: ("0.5.4", "55")
        )
        defer { modelV2.shutdown() }

        try await Task.sleep(nanoseconds: 60_000_000)
        #expect(httpCounter.value == 1) // Zero background telemetry after update launch
        #expect(modelV2.savedDiagnosticRecord?.code == "MJ-7K4P-9X2A")
        #expect(modelV2.hasUpdatedSinceSavedDiagnostic)

        // 3. Explicit linked follow-up report sends one-way parentCode + previousAppVersion (zero followUpToken)
        modelV2.sendIssueFeedback(
            .init(category: nil, message: "更新到 0.5.4 后补充复检"),
            followUpParentCode: "MJ-7K4P-9X2A",
            endpoint: uploadURL,
            session: session
        )
        for _ in 0..<80 where modelV2.feedbackUpload == .sending {
            try await Task.sleep(nanoseconds: 25_000_000)
        }
        #expect(httpCounter.value == 2)
        let secondUploadBody = try #require(capturedBodies.items.last)
        let secondJson = try #require(JSONSerialization.jsonObject(with: secondUploadBody) as? [String: Any])
        let followUpJson = try #require(secondJson["followUp"] as? [String: Any])
        #expect(followUpJson["parentCode"] as? String == "MJ-7K4P-9X2A")
        #expect(followUpJson["followUpToken"] == nil)
        #expect(followUpJson["previousAppVersion"] as? String == "0.5.3")
        #expect(followUpJson["outcome"] as? String == "still_reproducing")
        // Inherits previous category (.offline) when user leaves category blank during follow-up
        #expect((secondJson["feedback"] as? [String: Any])?["category"] as? String == "offline")

        // New receipt becomes the active saved record
        #expect(modelV2.savedDiagnosticRecord?.code == "MJ-8M3Q-4W5E")

        // 4. Confirming resolved is 100% local: zero HTTP calls and wipes the SavedRecord from UserDefaults
        modelV2.confirmSavedDiagnosticResolved()
        #expect(httpCounter.value == 2)
        #expect(modelV2.savedDiagnosticRecord == nil)
        #expect(DiagnosticReport.loadSavedRecord(from: sharedDiagDefaults) == nil)
        #expect(modelV2.diagnosticFollowUpActivity == .confirmedResolved(code: "MJ-8M3Q-4W5E"))
    }

    @Test("Upload findings preserve user-recorded Home pairing results alongside the server-side pairing stage")
    func uploadFindingCodesPreserveHomeResult() async throws {
        for result in HomeKitBridgeController.SetupAttempt.HomeResult.allCases {
            let suite = "test.mijialan.homeresult.\(UUID().uuidString)"
            let defaults = try #require(UserDefaults(suiteName: suite))
            defer { defaults.removePersistentDomain(forName: suite) }
            let bridge = HomeKitBridgeController(
                vault: .init(load: { .missing }, save: { _ in false }),
                defaults: defaults,
                loopbackOnly: true
            )
            bridge.beginSetupDiagnostics()
            bridge.recordSetupResult(result)
            let pairing = await bridge.pairingDiagnostics(browseLocalBonjour: false)

            let uploadData = try #require(DiagnosticReport.uploadJSON(
                snapshots: [],
                retryStates: [:],
                hidden: [],
                failures: [],
                bridge: .init(status: "running", paired: false, accessories: 0, keepsMacAwake: true),
                pairing: pairing
            ))
            let json = try #require(JSONSerialization.jsonObject(with: uploadData) as? [String: Any])
            let codes = try #require(json["findings"] as? [String])
            #expect(codes.contains("homeKitPairingAttempt:noSetupOrNewTCPObserved"))
            #expect(codes.contains("homeKitPairingHomeResult:\(result.rawValue)"))
            #expect(codes.allSatisfy { $0.count <= 80 })
        }
    }

    @Test("Passive gateways with device-information-only specs report clear status and trigger the zero-bridgeable local hint")
    func passiveGatewayPresentationAndLocalHint() throws {
        let passiveGatewaySpec = #"""
        {
          "type": "urn:miot-spec-v2:device:gateway:0000A019:cgllc-s1:1",
          "description": "Gateway",
          "services": [
            {
              "iid": 1,
              "type": "urn:miot-spec-v2:service:device-information:00007801:cgllc-s1:1",
              "description": "Device Information",
              "properties": [
                {"iid": 1, "type": "urn:miot-spec-v2:property:manufacturer:00000001:cgllc-s1:1", "format": "string", "access": ["read"]},
                {"iid": 2, "type": "urn:miot-spec-v2:property:model:00000002:cgllc-s1:1", "format": "string", "access": ["read"]}
              ]
            }
          ]
        }
        """#
        let gatewayWithLightSpec = #"""
        {
          "type": "urn:miot-spec-v2:device:gateway:0000A019:test-lightgw:1",
          "description": "Gateway",
          "services": [
            {
              "iid": 1,
              "type": "urn:miot-spec-v2:service:device-information:00007801:test-lightgw:1",
              "description": "Device Information",
              "properties": []
            },
            {
              "iid": 2,
              "type": "urn:miot-spec-v2:service:light:00007802:test-lightgw:1",
              "description": "Light",
              "properties": [
                {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:test-lightgw:1", "format": "bool", "access": ["read", "write"]}
              ]
            }
          ]
        }
        """#

        let passiveSchema = try JSONDecoder().decode(DeviceSchema.self, from: Data(passiveGatewaySpec.utf8))
        let token = "00112233445566778899aabbccddeeff"
        let gateway = LocalDevice(
            did: "gw-1",
            name: "青萍蓝牙网关",
            model: "cgllc.gateway.s1",
            host: "192.168.31.15",
            token: token,
            specType: passiveSchema.type
        )
        let passiveSnapshot = DeviceSnapshot(
            device: gateway,
            schema: passiveSchema,
            capabilities: DeviceCapabilityCatalog.capabilities(schema: passiveSchema, model: gateway.model),
            health: LANDeviceHealth(state: .online, lastSeen: Date())
        )
        #expect(passiveSnapshot.hasEmptyCapabilitySpec)
        #expect(passiveSnapshot.hasNoUsableCapabilities)
        #expect(passiveSnapshot.isPassiveGateway)
        #expect(DevicePresentation.symbol(passiveSnapshot) == ControlCenterSymbol.gateway)
        L10n.$overrideLanguage.withValue(.zhHans) {
            #expect(DevicePresentation.summary(passiveSnapshot) == "无局域网控制项")
        }
        L10n.$overrideLanguage.withValue(.en) {
            #expect(DevicePresentation.summary(passiveSnapshot) == "No LAN Controls")
        }

        let lightGatewaySchema = try JSONDecoder().decode(DeviceSchema.self, from: Data(gatewayWithLightSpec.utf8))
        let lightGatewaySnapshot = DeviceSnapshot(
            device: gateway,
            schema: lightGatewaySchema,
            capabilities: DeviceCapabilityCatalog.capabilities(schema: lightGatewaySchema, model: "test.gateway.light1"),
            health: LANDeviceHealth(state: .online, lastSeen: Date())
        )
        #expect(!lightGatewaySnapshot.hasEmptyCapabilitySpec)
        #expect(!lightGatewaySnapshot.hasNoUsableCapabilities)
        #expect(!lightGatewaySnapshot.isPassiveGateway)

        // A gateway or device whose spec declares features that are currently unadapted (e.g. unmapped legacy miIO)
        // must NOT be misclassified as an empty-spec passive gateway.
        let unadaptedLegacyGateway = DeviceSnapshot(
            device: gateway,
            schema: lightGatewaySchema,
            capabilities: DeviceCapabilityCatalog.capabilities(schema: lightGatewaySchema, model: "lumi.gateway.v3"),
            health: LANDeviceHealth(state: .online, lastSeen: Date())
        )
        #expect(!unadaptedLegacyGateway.capabilities.isEmpty)
        #expect(!unadaptedLegacyGateway.hasEmptyCapabilitySpec)
        #expect(!unadaptedLegacyGateway.isPassiveGateway)
        #expect(unadaptedLegacyGateway.hasNoUsableCapabilities)
        L10n.$overrideLanguage.withValue(.zhHans) {
            #expect(DevicePresentation.summary(unadaptedLegacyGateway) == "功能暂未适配")
        }
        L10n.$overrideLanguage.withValue(.en) {
            #expect(DevicePresentation.summary(unadaptedLegacyGateway) == "Controls Not Adapted")
        }

        // End-to-end local self-check hint for a home with only cgllc.gateway.s1 + skipped BLE / Mesh / router devices
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("mijialan-gw-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let archive = DeviceSpecArchive(
            directory: root.appendingPathComponent("specs"),
            cacheDirectory: root.appendingPathComponent("cache")
        )
        try FileManager.default.createDirectory(at: archive.directory, withIntermediateDirectories: true)
        let specFileName = try #require(MiotSpecStore.instanceFileName(for: passiveSchema.type))
        try Data(passiveGatewaySpec.utf8).write(to: archive.directory.appendingPathComponent(specFileName))

        let config = LocalHomeConfig(
            devices: [gateway],
            skipped: [
                .init(did: "blt.1", name: "温湿度计1", model: "miaomiaoce.sensor_ht.t2", reason: "蓝牙设备，局域网协议够不到"),
                .init(did: "blt.2", name: "温湿度计2", model: "miaomiaoce.sensor_ht.t2", reason: "蓝牙设备，局域网协议够不到"),
                .init(did: "blt.3", name: "青萍温湿度计", model: "cleargrass.sensor_ht.dk1", reason: "蓝牙设备，局域网协议够不到"),
                .init(did: "mesh.1", name: "蓝牙灯", model: "ftd.light.ftdlmp", reason: "蓝牙 Mesh 设备（需通过网关，局域网直连协议不支持）"),
                .init(did: "router.1", name: "路由器", model: "xiaomi.router.r4a", reason: "该设备品类不支持局域网直连控制"),
            ]
        )
        let storage = SecretVault.Storage.memory()
        let vault = SecretVault(storage: storage)
        let encodedConfig = try #require(config.encoded())
        #expect(vault.set(encodedConfig, for: AppModel.configAccount))
        let suite = "com.mijialan.tests.passivegw.\(UUID().uuidString)"
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let model = AppModel(
            environment: ["MIJIALAN_EPHEMERAL": "1", "MIJIALAN_SNAPSHOT": "1"],
            secretStorage: storage,
            specs: archive,
            ephemeralDefaultsSuite: suite
        )
        defer { model.shutdown() }

        let hints = DiagnosticReport.localEnvironmentHints(model: model, interfaces: [], discovery: nil)
        let homeHint = try #require(hints.first {
            $0.kind == .noBridgeableHomeKitDevices(passiveGatewayCount: 1, skippedBluetoothCount: 4)
        })
        #expect(!homeHint.isSelfServiceActionable)
        L10n.$overrideLanguage.withValue(.zhHans) {
            #expect(homeHint.title.contains("纯网关"))
            #expect(homeHint.detail.contains("4"))
        }
        L10n.$overrideLanguage.withValue(.en) {
            #expect(!homeHint.title.unicodeScalars.contains { (0x4E00...0x9FFF).contains($0.value) })
            #expect(!homeHint.detail.unicodeScalars.contains { (0x4E00...0x9FFF).contains($0.value) })
            #expect(homeHint.detail.contains("4"))
        }
    }

    @Test("Session-transient pairing findings are excluded from local fix verdicts and follow-up resolved findings")
    func sessionTransientPairingFindingsDoNotTriggerFalseLocalResolution() throws {
        let transientCodes = [
            "homeKitResetOutcome:bridgeRunning",
            "homeKitPairingAttempt:setupCompletedWithoutVerifiedSession",
            "homeKitPairingHomeResult:otherError",
            "homeKitResetFailed",
        ]
        for code in transientCodes {
            #expect(DiagnosticReport.isSessionTransientFinding(code))
        }
        #expect(!DiagnosticReport.isSessionTransientFinding("bridgeNotFoundInLocalBonjour"))
        #expect(!DiagnosticReport.isSessionTransientFinding("deviceOnDifferentSubnet"))

        // 1. Paired empty-bridge case (MJ-5NFC-6FP7): after restart transient codes disappear,
        // so local check must report .noTechnicalAnomalyRecorded instead of falsely claiming .looksResolved.
        let pairedTransientBaseline = DiagnosticReport.BaselineSnapshot(
            paired: true, deviceCount: 1, offlineCount: 0, offlineModels: [],
            missingSpecCount: 0, missingSpecModels: [], homeFailureCount: 0,
            findingCodes: transientCodes
        )
        let cleanAfterRestart = DiagnosticReport.BaselineSnapshot(
            paired: true, deviceCount: 1, offlineCount: 0, offlineModels: [],
            missingSpecCount: 0, missingSpecModels: [], homeFailureCount: 0,
            findingCodes: []
        )
        let emptyBridgeCheck = DiagnosticReport.evaluateLocalFix(
            against: pairedTransientBaseline, category: nil, current: cleanAfterRestart
        )
        #expect(emptyBridgeCheck.verdict == .noTechnicalAnomalyRecorded)
        #expect(emptyBridgeCheck.resolvedFindings.isEmpty)

        // 2. Genuine unpaired pairing failure: stays .issuesPersist while still unpaired and becomes .looksResolved once paired.
        let unpairedBaseline = DiagnosticReport.BaselineSnapshot(
            paired: false, deviceCount: 1, offlineCount: 0, offlineModels: [],
            missingSpecCount: 0, missingSpecModels: [], homeFailureCount: 0,
            findingCodes: ["homeKitPairingAttempt:pairSetupDidNotComplete", "homeKitPairingHomeResult:otherError"]
        )
        let stillUnpaired = DiagnosticReport.BaselineSnapshot(
            paired: false, deviceCount: 1, offlineCount: 0, offlineModels: [],
            missingSpecCount: 0, missingSpecModels: [], homeFailureCount: 0,
            findingCodes: []
        )
        let stillBrokenCheck = DiagnosticReport.evaluateLocalFix(
            against: unpairedBaseline, category: nil, current: stillUnpaired
        )
        #expect(stillBrokenCheck.verdict == .issuesPersist)
        #expect(stillBrokenCheck.resolvedFindings.isEmpty)

        let nowPairedCheck = DiagnosticReport.evaluateLocalFix(
            against: unpairedBaseline, category: nil, current: cleanAfterRestart
        )
        #expect(nowPairedCheck.verdict == .looksResolved)
        #expect(nowPairedCheck.resolvedFindings.isEmpty)

        // 3. Mixed offline + transient pairing recording: disappearing transient codes must not trigger .improved.
        let mixedBaseline = DiagnosticReport.BaselineSnapshot(
            paired: true, deviceCount: 1, offlineCount: 1, offlineModels: ["yeelink.light.lamp4"],
            differentSubnetCount: 1, missingSpecCount: 0, missingSpecModels: [], homeFailureCount: 0,
            findingCodes: ["deviceOnDifferentSubnet", "homeKitPairingHomeResult:otherError"]
        )
        let stillOffline = DiagnosticReport.BaselineSnapshot(
            paired: true, deviceCount: 1, offlineCount: 1, offlineModels: ["yeelink.light.lamp4"],
            differentSubnetCount: 1, missingSpecCount: 0, missingSpecModels: [], homeFailureCount: 0,
            findingCodes: ["deviceOnDifferentSubnet"]
        )
        let mixedCheck = DiagnosticReport.evaluateLocalFix(
            against: mixedBaseline, category: .offline, current: stillOffline
        )
        #expect(mixedCheck.verdict == .issuesPersist)
        #expect(mixedCheck.resolvedFindings.isEmpty)

        // 4. Follow-up upload strips session-transient findings from previousFindings and resolvedFindings.
        let uploadData = try #require(DiagnosticReport.uploadJSON(
            snapshots: [], retryStates: [:], hidden: [], failures: [],
            bridge: .init(status: "running", paired: true, accessories: 0, keepsMacAwake: true),
            followUp: .init(
                parentCode: "MJ-5NFC-6FP7",
                outcome: .stillReproducing,
                previousAppVersion: "0.5.5",
                previousFindings: transientCodes + ["deviceOnDifferentSubnet"],
                resolvedFindings: transientCodes + ["deviceOnDifferentSubnet"]
            )
        ))
        let json = try #require(JSONSerialization.jsonObject(with: uploadData) as? [String: Any])
        let followUp = try #require(json["followUp"] as? [String: Any])
        #expect(followUp["previousFindings"] as? [String] == ["deviceOnDifferentSubnet"])
        #expect(followUp["resolvedFindings"] as? [String] == ["deviceOnDifferentSubnet"])
    }
}

private func readURLRequestBody(_ request: URLRequest) -> Data? {
    if let body = request.httpBody { return body }
    guard let stream = request.httpBodyStream else { return nil }
    stream.open()
    defer { stream.close() }
    var data = Data()
    var buffer = [UInt8](repeating: 0, count: 4096)
    while stream.hasBytesAvailable {
        let count = stream.read(&buffer, maxLength: buffer.count)
        if count > 0 {
            data.append(buffer, count: count)
        } else {
            break
        }
    }
    return data
}

private final class LockedBodies: @unchecked Sendable {
    private let lock = NSLock()
    private var storage: [Data] = []
    func append(_ data: Data) { lock.withLock { storage.append(data) } }
    var items: [Data] { lock.withLock { storage } }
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

private actor MultiHomeStubTransport: MiHTTPTransport {
    let token: String
    init(token: String) { self.token = token }

    func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse) {
        let url = try #require(request.url)
        let body: String
        switch url.path {
        case "/app/home/device_list":
            let list: [JSONValue] = [
                .object(["did": .string("1"), "name": .string("主家灯"), "model": .string("yeelink.light.lamp4"),
                         "token": .string(token), "localip": .string("192.168.1.10"), "isOnline": .bool(true)]),
                .object(["did": .string("2"), "name": .string("老家云端灯"), "model": .string("yeelink.light.lamp4"),
                         "token": .string(token), "localip": .string("192.168.2.10"), "isOnline": .bool(false)]),
                .object(["did": .string("3"), "name": .string("老家手动灯"), "model": .string("yeelink.light.lamp4"),
                         "token": .string(token), "localip": .string("192.168.2.11"), "isOnline": .bool(true)]),
            ]
            body = JSONValue.object(["code": .number(0), "result": .object(["list": .array(list)])]).compactJSONString
        default:
            body = #"{"code":0,"result":{"homelist":[{"id":"home-a","name":"主家","roomlist":[{"id":"r1","name":"客厅","dids":["1"]}]},{"id":"home-b","name":"老家","dids":["2","3"]}]}}"#
        }
        let response = try #require(HTTPURLResponse(url: url, statusCode: 200, httpVersion: nil, headerFields: [:]))
        return (Data(body.utf8), response)
    }
}
