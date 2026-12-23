import Foundation
import MijiaSupport
import HAPApple
import HAPCore
import MijiaCore
@testable import MijiaLAN
import Network
import Testing
@testable import MijiaHomeKitBridge

@MainActor
struct WireHomeKitIntegrationTests {
    @Test("Refreshing an unused Home code keeps the bridge identity and preserves any completed pairing")
    func refreshUnusedSetupCode() async throws {
        let fixture = try await Fixture.make()
        let bridge = fixture.bridge
        do {
            let original = try #require(fixture.storage.data.withLock { $0 }.flatMap(HomeKitBridgeSecrets.decode))
            let originalURI = try #require(bridge.setupURI)
            fixture.storage.rejectWrites.withLock { $0 = true }
            bridge.refreshSetupCode()
            await bridge.waitUntilIdle()
            #expect(bridge.setupCodeRefreshError != nil)
            #expect(bridge.status == .running(port: fixture.port))
            #expect(bridge.setupURI == originalURI)

            fixture.storage.rejectWrites.withLock { $0 = false }
            bridge.refreshSetupCode()
            await bridge.waitUntilIdle()
            #expect(bridge.setupCodeRefreshError == nil)
            guard case .running(let port) = bridge.status else { throw WireHAPController.Failure.closed }
            let refreshed = try #require(fixture.storage.data.withLock { $0 }.flatMap(HomeKitBridgeSecrets.decode))
            #expect(refreshed.setupCode != original.setupCode)
            #expect(bridge.setupCode == refreshed.setupCode)
            #expect(bridge.setupURI != originalURI)
            #expect(refreshed.deviceID == original.deviceID)
            #expect(refreshed.signingKey == original.signingKey)
            #expect(refreshed.setupID == original.setupID)

            let stale = WireHAPController(port: port)
            try await stale.connect()
            await #expect(throws: WireHAPController.Failure.self) { try await stale.pair(setupCode: original.setupCode) }
            await stale.close()
            #expect(!bridge.isPaired)

            let client = WireHAPController(port: port)
            try await client.connect()
            try await client.pair(setupCode: refreshed.setupCode)
            try await client.verify()
            #expect(bridge.isPaired)
            let pairedData = fixture.storage.data.withLock { $0 }
            bridge.refreshSetupCode()
            await bridge.waitUntilIdle()
            #expect(fixture.storage.data.withLock { $0 } == pairedData)
            #expect(bridge.setupCode == refreshed.setupCode)
            #expect(try await client.request("GET", "/accessories").status == 200)
            await client.close()
        } catch {
            await fixture.stop()
            throw error
        }
        await fixture.stop()
    }

    @Test("The local Bonjour browser sees sf change after pairing",
          .enabled(if: ProcessInfo.processInfo.environment["MIJIALAN_TEST_BONJOUR"] == "1"))
    func bonjourPairingStatus() async throws {
        let identity = HomeKitBridgeSecrets.generate()
        let info = AccessoryInfo(name: "MijiaLAN Test \(UUID().uuidString.prefix(8))", manufacturer: "MijiaLAN",
                                 model: "Test Bridge", serialNumber: identity.deviceID, firmwareRevision: "1")
        let service = AppleHAPService(info: info, setupCode: identity.setupCode, deviceID: identity.deviceID,
                                      setupID: identity.setupID)
        try await service.start()
        let controller = WireHAPController(port: service.port)
        do {
            let unpaired = try #require(await service.observeBonjour())
            #expect(unpaired.matchingInstances == 1)
            #expect(Set(unpaired.records.compactMap(\.sf)) == [1])
            #expect(!unpaired.records.isEmpty && unpaired.records.allSatisfy { $0.setupHashMatches == true && $0.resolvedPort == service.port })
            try await controller.connect()
            try await controller.pair(setupCode: identity.setupCode)
            // Pair-setup can finish before the local browser sees the updated TXT record.
            let deadline = MonotonicClock.now + .seconds(8)
            var paired = try #require(await service.observeBonjour())
            while Set(paired.records.compactMap(\.sf)) != [0], MonotonicClock.now < deadline {
                paired = try #require(await service.observeBonjour())
            }
            #expect(paired.matchingInstances == 1)
            #expect(Set(paired.records.compactMap(\.sf)) == [0])
            #expect(!paired.records.isEmpty && paired.records.allSatisfy { $0.setupHashMatches == true && $0.resolvedPort == service.port })
            #expect(await service.bonjourDiagnostics().lastPairingPublication?.sf == 0)
            try await controller.verify()
        } catch {
            await controller.close()
            await service.stop()
            throw error
        }
        await controller.close()
        await service.stop()
    }

    @Test("One pairing report keeps the interrupted TCP exchange and the verified accessory list")
    func connectionDiagnosticEvidence() async throws {
        let fixture = try await Fixture.make()
        let interrupted = WireHAPController(port: fixture.port)
        let completed = WireHAPController(port: fixture.port)
        var verifiedController: WireHAPController?
        do {
            try await interrupted.connect()
            fixture.bridge.beginSetupDiagnostics()
            let m1 = TLV8.encode([(6, Data([1])), (0, Data([0]))])
            #expect(try await interrupted.request("POST", "/pair-setup", body: m1).status == 200)
            try await interrupted.finishSending()
            try await completed.connect()
            try await completed.pair(setupCode: fixture.code)
            try await completed.finishSending()
            let reopened = try await completed.openNewConnection(port: fixture.port)
            verifiedController = reopened
            try await reopened.verify()
            #expect(try await reopened.request("GET", "/accessories").status == 200)
            // Exercise a normal read for an accessory that has since been removed.
            #expect(try await reopened.request("GET", "/characteristics?id=999.1").status == 207)
            fixture.bridge.recordSetupResult(.added)

            var report = await fixture.bridge.pairingDiagnostics()
            for _ in 0..<100 {
                if report.recentConnections.contains(where: { $0.transport.close?.reason == .peerClosed }),
                   report.recentConnections.contains(where: { $0.transport.requests["characteristicRead"]?.acceptedBySocketAt != nil }) { break }
                try await MonotonicClock.sleep(for: .milliseconds(10))
                report = await fixture.bridge.pairingDiagnostics()
            }
            let attempt = try #require(report.setupAttempt)
            #expect(attempt.homeResult == .added)
            #expect(attempt.homeResultAt != nil)
            let dropped = try #require(report.recentConnections.first { $0.transport.pairSetup?.outcome == .advanced }?.transport)
            #expect(dropped.pairSetup?.message == 1)
            #expect(dropped.close?.reason == .peerClosed)
            #expect(dropped.close?.pendingBytes == 0)
            #expect(dropped.requests["pairSetup"]?.acceptedBySocketAt != nil)
            let verified = try #require(report.recentConnections.first { $0.transport.encryptedAt != nil }?.transport)
            let setup = try #require(report.recentConnections.first { $0.transport.completedPairSetup != nil }?.transport)
            #expect(setup.pairSetup?.outcome == .completed)
            #expect(verified.connection != setup.connection)
            #expect(verified.verifiesPairSetupOnConnection == setup.connection)
            #expect(verified.pairVerify?.outcome == .completed)
            let list = try #require(verified.requests["accessoryDatabase"])
            #expect(list.status == 200)
            #expect((list.responseBodyBytes ?? 0) > 0)
            #expect(list.acceptedBySocketAt != nil)
            #expect(verified.requests["characteristicRead"]?.characteristicFailures == ["-70409": 1])
            let json = String(decoding: try JSONEncoder().encode(report), as: UTF8.self)
            for value in [fixture.code, completed.identifier, "127.0.0.1", "999.1"] {
                #expect(!json.contains(value))
            }
        } catch {
            await interrupted.close()
            await completed.close()
            await verifiedController?.close()
            await fixture.stop()
            throw error
        }
        await interrupted.close()
        await completed.close()
        await verifiedController?.close()
        await fixture.stop()
    }

    @Test("Routine reconnects and subsequent plain verifications cannot evict the linked Pair-Verify and accessory-database evidence")
    func linkedVerifySurvivesOrdinaryTrafficAndBridgeStop() async throws {
        let fixture = try await Fixture.make()
        let setupClient = WireHAPController(port: fixture.port)
        var initialVerify: WireHAPController?
        do {
            fixture.bridge.beginSetupDiagnostics()
            try await setupClient.connect()
            try await setupClient.pair(setupCode: fixture.code)
            try await setupClient.finishSending()

            let firstSession = try await setupClient.openNewConnection(port: fixture.port)
            initialVerify = firstSession
            try await firstSession.verify()
            #expect(try await firstSession.request("GET", "/accessories").status == 200)
            try await firstSession.finishSending()
            await firstSession.close()
            initialVerify = nil

            // Flood both the linked-verify-without-accessories bucket (13 reconnects > limit 12) and the ordinary
            // unlinked TCP bucket (26 closed sockets > limit 24), exceeding the original 24-entry closed trace window.
            for _ in 0..<13 {
                let reconnect = try await setupClient.openNewConnection(port: fixture.port)
                try await reconnect.verify()
                #expect(try await reconnect.request("GET", "/characteristics?id=999.1").status == 207)
                try await reconnect.finishSending()
                await reconnect.close()
            }
            for _ in 0..<26 {
                let probe = WireHAPController(port: fixture.port)
                try await probe.connect()
                try await probe.finishSending()
                await probe.close()
            }

            // Flood rejected `/pair-setup` attempts (`alreadyPaired`) across both closed (20 > limit 16)
            // and concurrent active (20 > limit 16) connections to verify `completedPairSetup` cannot be evicted
            // and active diagnostic exports stay bounded per bucket.
            let m1 = TLV8.encode([(6, Data([1])), (0, Data([0]))])
            for _ in 0..<20 {
                let rejected = WireHAPController(port: fixture.port)
                try await rejected.connect()
                #expect(try await rejected.request("POST", "/pair-setup", body: m1).status == 200)
                try await rejected.finishSending()
                await rejected.close()
            }
            var openRejected: [WireHAPController] = []
            defer {
                let toClose = openRejected
                Task {
                    for client in toClose { await client.close() }
                }
            }
            for _ in 0..<20 {
                let activeRejected = WireHAPController(port: fixture.port)
                try await activeRejected.connect()
                #expect(try await activeRejected.request("POST", "/pair-setup", body: m1).status == 200)
                openRejected.append(activeRejected)
            }

            // Wait for closed traces to drain.
            var report = await fixture.bridge.pairingDiagnostics(browseLocalBonjour: false)
            for _ in 0..<100 {
                if report.recentConnections.filter({ $0.transport.close != nil }).count >= 45 { break }
                try await MonotonicClock.sleep(for: .milliseconds(10))
                report = await fixture.bridge.pairingDiagnostics(browseLocalBonjour: false)
            }

            let attempt = try #require(report.setupAttempt)
            let setup = try #require(report.recentConnections.first { $0.transport.completedPairSetup != nil })
            #expect(setup.transport.retentionBucket == .completedPairSetup)

            let activePairSetupCount = report.recentConnections.filter {
                $0.transport.close == nil && $0.transport.retentionBucket == .pairSetup
            }.count
            let closedPairSetupCount = report.recentConnections.filter {
                $0.transport.close != nil && $0.transport.retentionBucket == .pairSetup
            }.count
            #expect(activePairSetupCount <= HAPConnectionDiagnostic.RetentionBucket.pairSetup.limit)
            #expect(closedPairSetupCount <= HAPConnectionDiagnostic.RetentionBucket.pairSetup.limit)

            for client in openRejected { await client.close() }
            openRejected.removeAll()

            let verifiedWithList = report.recentConnections.filter { item in
                item.listener == setup.listener
                    && item.transport.verifiesPairSetupOnConnection == setup.transport.connection
                    && (item.transport.encryptedAt ?? .distantPast) >= attempt.startedAt
                    && item.transport.requests["accessoryDatabase"]?.status == 200
            }
            #expect(!verifiedWithList.isEmpty)
            #expect(verifiedWithList.first?.transport.retentionBucket == .linkedVerifyWithAccessories)
            #expect(verifiedWithList.first?.transport.requests["accessoryDatabase"]?.acceptedBySocketAt != nil)

            // Stopping the bridge compacts `lastStoppedConnections`; it must preserve the same linked evidence.
            fixture.bridge.isEnabled = false
            await fixture.bridge.waitUntilIdle()
            let stoppedReport = await fixture.bridge.pairingDiagnostics(browseLocalBonjour: false)
            let stoppedSetup = try #require(stoppedReport.recentConnections.first { $0.transport.completedPairSetup != nil })
            #expect(stoppedSetup.transport.retentionBucket == .completedPairSetup)
            let stoppedVerified = stoppedReport.recentConnections.filter { item in
                item.listener == stoppedSetup.listener
                    && item.transport.verifiesPairSetupOnConnection == stoppedSetup.transport.connection
                    && item.transport.requests["accessoryDatabase"]?.status == 200
            }
            #expect(!stoppedVerified.isEmpty)
        } catch {
            await setupClient.close()
            await initialVerify?.close()
            await fixture.stop()
            throw error
        }
        await setupClient.close()
        await initialVerify?.close()
        await fixture.stop()
    }

    @Test("Reset withdraws the old Bonjour identity and the new code pairs and lists devices",
          .enabled(if: ProcessInfo.processInfo.environment["MIJIALAN_TEST_BONJOUR"] == "1"))
    func resetAndPairOverBonjour() async throws {
        let fixture = try await Fixture.make(loopbackOnly: false)
        let bridge = fixture.bridge
        let browser = NWBrowser(for: .bonjourWithTXTRecord(type: "_hap._tcp", domain: "local."), using: .tcp)
        browser.start(queue: DispatchQueue(label: "test.mijialan.reset.bonjour"))
        defer { browser.cancel() }
        let old = WireHAPController(port: fixture.port)
        var fresh: WireHAPController?
        var verified: WireHAPController?
        do {
            let oldCode = try #require(bridge.pairingCodeForDisplay)
            let oldURI = try #require(bridge.setupURI)
            try await old.connect()
            try await old.pair(setupCode: oldCode)
            try await old.verify()
            let oldID = await old.accessoryIdentifier
            let oldKey = await old.accessoryKey
            try await requireBonjourFlags([0], for: oldID, browser: browser)

            bridge.resetPairing()
            #expect(bridge.isResettingPairing && bridge.pairingCodeForDisplay == nil)
            await bridge.waitUntilIdle()
            guard case .running(let port) = bridge.status else { throw WireHAPController.Failure.closed }
            let reset = await bridge.pairingDiagnostics()
            let newID = try #require(reset.deviceID)
            let newCode = try #require(bridge.pairingCodeForDisplay)
            #expect(reset.pairedControllerCount == 0)
            #expect(reset.lastReset?.outcome == .bridgeRunning)
            #expect(reset.lastReset?.previousBridgeID == oldID)
            #expect(reset.lastReset?.newBridgeID == newID)
            #expect(newID != oldID && newCode != oldCode && bridge.setupURI != oldURI)
            await #expect(throws: (any Error).self) { try await old.request("GET", "/accessories") }
            try await requireBonjourFlags([], for: oldID, browser: browser)
            try await requireBonjourFlags([1], for: newID, browser: browser)
            let observation = try #require(reset.localBonjourObservation)
            #expect(observation.records.allSatisfy { $0.setupHashMatches == true && $0.resolvedPort == port })
            #expect(observation.matchingInstances == 1)
            #expect(observation.previousBridgeVisible == false)

            bridge.beginSetupDiagnostics()
            let controller = WireHAPController(port: port)
            fresh = controller
            try await controller.connect()
            try await controller.pair(setupCode: newCode)
            #expect(await controller.accessoryIdentifier == newID)
            #expect(await controller.accessoryKey != oldKey)
            #expect(bridge.pairingCodeForDisplay == nil)
            try await requireBonjourFlags([0], for: newID, browser: browser)
            try await controller.finishSending()
            let session = try await controller.openNewConnection(port: port)
            verified = session
            try await session.verify()
            let response = try await session.request("GET", "/accessories")
            #expect(response.status == 200)
            #expect(try json(response)["accessories"]?.arrayValue?.count == 2)
        } catch {
            await old.close(); await fresh?.close(); await verified?.close()
            await fixture.stop()
            throw error
        }
        await old.close(); await fresh?.close(); await verified?.close()
        await fixture.stop()
    }

    private func requireBonjourFlags(_ expected: Set<Int>, for id: String, browser: NWBrowser) async throws {
        var actual = Set<Int>()
        for _ in 0..<100 {
            actual = Set(browser.browseResults.compactMap { result in
                guard case .bonjour(let txt) = result.metadata, txt["id"] == id else { return nil }
                return txt["sf"].flatMap { Int($0) } ?? -1
            })
            if case .ready = browser.state, actual == expected { return }
            try await MonotonicClock.sleep(for: .milliseconds(50))
        }
        #expect(actual == expected)
    }

    @Test("A refused proof, a failed Keychain write, and an already paired bridge have distinct setup evidence")
    func pairingEvidenceAndReset() async throws {
        let fixture = try await Fixture.make()
        let first = WireHAPController(port: fixture.port)
        let second = WireHAPController(port: fixture.port)
        do {
            #expect(fixture.bridge.canResetPairing && !fixture.bridge.isPaired)
            let originalID = await fixture.bridge.pairingDiagnostics().deviceID
            try await first.connect()
            let wrongCode = fixture.code == "518-07-226" ? "241-37-812" : "518-07-226"
            await #expect(throws: WireHAPController.Failure.self) { try await first.pair(setupCode: wrongCode) }
            var diagnostics = await fixture.bridge.pairingDiagnostics()
            #expect(diagnostics.lastPairSetupRejection?.event.reason == .proofRejected)
            #expect(diagnostics.recentConnections.contains { $0.transport.pairSetup?.reason == .proofRejected })
            #expect(diagnostics.lastPairSetupRejection?.event.message == 3)
            #expect(diagnostics.pairedControllerCount == 0)
            await first.close()

            fixture.storage.rejectWrites.withLock { $0 = true }
            let rejected = WireHAPController(port: fixture.port)
            do {
                try await rejected.connect()
                await #expect(throws: WireHAPController.Failure.self) { try await rejected.pair(setupCode: fixture.code) }
            } catch {
                await rejected.close()
                throw error
            }
            await rejected.close()
            diagnostics = await fixture.bridge.pairingDiagnostics()
            #expect(diagnostics.lastPairSetupRejection?.event.reason == .pairingStoreFailed)
            #expect(diagnostics.recentConnections.contains { $0.transport.pairSetup?.reason == .pairingStoreFailed })
            #expect(diagnostics.lastPairSetupRejection?.event.message == 5)
            #expect(diagnostics.pairedControllerCount == 0)
            fixture.storage.rejectWrites.withLock { $0 = false }

            try await second.connect()
            try await second.pair(setupCode: fixture.code)
            try await second.verify()
            let m1 = TLV8.encode([(6, Data([1])), (0, Data([0]))])
            let refused = try await second.request("POST", "/pair-setup", body: m1)
            #expect(try TLV8.decode(refused.body).first { $0.type == 7 }?.value == Data([6]))
            diagnostics = await fixture.bridge.pairingDiagnostics()
            #expect(diagnostics.lastPairSetupRejection?.event.reason == .alreadyPaired)
            #expect(diagnostics.recentConnections.contains { $0.transport.pairSetup?.reason == .alreadyPaired })
            #expect(diagnostics.recentHandshakes.contains { $0.event.phase == .verify && $0.event.outcome == .completed })
            #expect(diagnostics.pairedControllerCount == 1)
            let exported = String(decoding: try JSONEncoder().encode(diagnostics), as: UTF8.self)
            #expect(!exported.contains(second.identifier))
            #expect(!exported.contains(fixture.code))
            #expect(exported.contains(try #require(originalID)))

            fixture.storage.rejectWrites.withLock { $0 = true }
            fixture.bridge.resetPairing()
            await fixture.bridge.waitUntilIdle()
            #expect(fixture.bridge.pairingResetError != nil)
            #expect(try await second.request("GET", "/accessories").status == 200)
            diagnostics = await fixture.bridge.pairingDiagnostics()
            #expect(diagnostics.deviceID == originalID)
            #expect(diagnostics.pairedControllerCount == 1)
            #expect(diagnostics.lastReset?.outcome == .keychainWriteFailed)
            #expect(diagnostics.lastReset?.newBridgeID == nil)

            fixture.storage.rejectWrites.withLock { $0 = false }
            fixture.bridge.resetPairing()
            await fixture.bridge.waitUntilIdle()
            diagnostics = await fixture.bridge.pairingDiagnostics()
            #expect(fixture.bridge.pairingResetError == nil)
            #expect(diagnostics.deviceID != nil && diagnostics.deviceID != originalID)
            #expect(diagnostics.pairedControllerCount == 0)
            #expect(fixture.bridge.canResetPairing)
            #expect(diagnostics.lastPairSetupRejection?.deviceID == originalID)
        } catch {
            await first.close(); await second.close(); await fixture.stop()
            throw error
        }
        await first.close(); await second.close(); await fixture.stop()
    }

    @Test("A brightness-only write turns on an off legacy lamp before applying its level")
    func lampBrightnessBeforePower() async throws {
        let fixture = try await Fixture.make(model: LoopbackMiioDevice.lampModel)
        let client = WireHAPController(port: fixture.port)
        do {
            try await client.connect()
            try await client.pair(setupCode: fixture.code)
            try await client.verify()
            let database = try json(await client.request("GET", "/accessories"))
            let lamp = try #require(database["accessories"]?.arrayValue?.first { $0["aid"]?.intValue == 2 })
            let chars = lamp["services"]?.arrayValue?.flatMap { $0["characteristics"]?.arrayValue ?? [] } ?? []
            let power = try #require(chars.first { $0["type"]?.stringValue == "25" }?["iid"]?.intValue)
            let brightness = try #require(chars.first { $0["type"]?.stringValue == "8" }?["iid"]?.intValue)
            let temperature = try #require(chars.first { $0["type"]?.stringValue == "CE" }?["iid"]?.intValue)
            let hap = try #require(fixture.bridge.bridge)
            let subscription = JSONValue.object(["characteristics": .array([power, brightness, temperature].map {
                .object(["aid": .number(2), "iid": .number(Double($0)), "ev": .bool(true)])
            })])
            #expect(try await client.request("PUT", "/characteristics", body: data(subscription)).status == 204)
            for _ in 0..<3 { _ = try await client.nextEvent() }

            // A marker on another characteristic drains the event FIFO without a timing-based assertion
            // that "no event arrived". It leaves the lamp's confirmed colour temperature unchanged.
            func confirmedChanges() async throws -> [String] {
                await fixture.settle()
                await hap.updateCharacteristic(aid: 2, iid: UInt64(temperature), value: .int32(356), forceNotify: true)
                var changes: [String] = []
                for _ in 0..<12 {
                    let c = try #require(json(await client.nextEvent())["characteristics"]?.arrayValue?.first)
                    let iid = try #require(c["iid"]?.intValue)
                    if iid == temperature { return changes }
                    changes.append("\(iid):\(try #require(c["value"]).compactJSONString)")
                }
                throw WireHAPController.Failure.invalidHTTP
            }
            let path = "/characteristics?id=2.\(power),2.\(brightness)"
            func write(_ entries: [(Int, JSONValue)]) -> JSONValue {
                .object(["characteristics": .array(entries.map {
                    .object(["aid": .number(2), "iid": .number(Double($0.0)), "value": $0.1])
                })])
            }
            // A standalone brightness write must also work when Home has not sent an On value.
            let turnOn = try await client.request("PUT", "/characteristics", body: data(write([
                (brightness, .number(2)),
            ])))
            #expect(turnOn.status == 204)
            let onChanges = try await confirmedChanges()
            // Brightness is acknowledged by PUT; only the linked On change is unsolicited to this controller.
            #expect(onChanges == ["\(power):true"])
            let on = try json(await client.request("GET", path))["characteristics"]?.arrayValue ?? []
            #expect(on.first { $0["iid"]?.intValue == power }?["value"] == .bool(true))
            #expect(on.first { $0["iid"]?.intValue == brightness }?["value"] == .number(2))
            #expect(Array(fixture.device.lampWrites.prefix(2)) == ["set_power", "set_bright"])

            let off = try await client.request("PUT", "/characteristics", body: data(write([
                (brightness, .number(0)), (power, .bool(false)),
            ])))
            #expect(off.status == 204)
            // Sliding Home's dimmer to zero turns power off while the lamp retains its last level.
            // Re-sending that unchanged nonzero level can overwrite Home's just-completed zero gesture,
            // and Home wrote power off itself, so it hears nothing back.
            let offChanges = try await confirmedChanges()
            #expect(offChanges.isEmpty)
            let state = try json(await client.request("GET", path))["characteristics"]?.arrayValue ?? []
            #expect(state.first { $0["iid"]?.intValue == power }?["value"] == .bool(false))
            #expect(state.first { $0["iid"]?.intValue == brightness }?["value"] == .number(2))
            #expect(fixture.device.lampWrites.filter { $0 == "set_bright" }.count == 1)
            #expect(fixture.bridge.readFailures.isEmpty)
            #expect(fixture.device.error == nil)
        } catch {
            await client.close(); await fixture.stop()
            throw error
        }
        await client.close(); await fixture.stop()
    }

    @Test("An invalid encrypted request closes its connection instead of leaving Home waiting")
    func invalidSessionCloses() async throws {
        let fixture = try await Fixture.make(model: LoopbackMiioDevice.lampModel)
        let client = WireHAPController(port: fixture.port)
        do {
            try await client.connect()
            try await client.pair(setupCode: fixture.code)
            try await client.verify()
            #expect(try await client.peerClosesAfterInvalidFrame())
            await fixture.settle()
            #expect(fixture.bridge.isPaired)
            #expect(fixture.device.writes == 0)
        } catch {
            await client.close(); await fixture.stop()
            throw error
        }
        await client.close(); await fixture.stop()
    }

    @Test("A legacy desk lamp returns confirmed status and acknowledges requests before delivering their events")
    func lampStatusDelivery() async throws {
        let fixture = try await Fixture.make(model: LoopbackMiioDevice.lampModel)
        let client = WireHAPController(port: fixture.port)
        do {
            try await client.connect()
            try await client.pair(setupCode: fixture.code)
            try await client.verify()
            let database = try json(await client.request("GET", "/accessories"))
            let lamp = try #require(database["accessories"]?.arrayValue?.first { $0["aid"]?.intValue == 2 })
            let chars = lamp["services"]?.arrayValue?.flatMap { $0["characteristics"]?.arrayValue ?? [] } ?? []
            let power = try #require(chars.first { $0["type"]?.stringValue == "25" }?["iid"]?.intValue)
            let brightness = try #require(chars.first { $0["type"]?.stringValue == "8" }?["iid"]?.intValue)
            let temperature = try #require(chars.first { $0["type"]?.stringValue == "CE" }?["iid"]?.intValue)
            let expected: [Int: JSONValue] = [power: .bool(false), brightness: .number(51), temperature: .number(356)]
            let path = "/characteristics?id=2.\(power),2.\(brightness),2.\(temperature)"
            let read = try await client.request("GET", path)
            #expect(read.status == 200)
            for c in try json(read)["characteristics"]?.arrayValue ?? [] {
                #expect(c["value"] == expected[c["iid"]?.intValue ?? 0])
            }
            let subscription = JSONValue.object(["characteristics": .array([power, brightness, temperature].map {
                .object(["aid": .number(2), "iid": .number(Double($0)), "ev": .bool(true)])
            })])
            #expect(try await client.request("PUT", "/characteristics", body: data(subscription)).status == 204)
            #expect(await client.eventsBeforeLastResponse == 0)
            var initial: [Int: JSONValue] = [:]
            for _ in 0..<3 {
                let c = try #require(json(await client.nextEvent())["characteristics"]?.arrayValue?.first)
                initial[try #require(c["iid"]?.intValue)] = c["value"]
            }
            #expect(initial == expected)

            fixture.device.setPhase(1)
            await fixture.devices.refreshNow()
            await fixture.settle()
            #expect(try await event(client, iid: temperature)["status"]?.intValue == -70402)
            let failed = try await client.request("GET", path)
            #expect(failed.status == 207)
            for c in try json(failed)["characteristics"]?.arrayValue ?? [] {
                #expect(c["status"]?.intValue == (c["iid"]?.intValue == temperature ? -70402 : 0))
            }
            fixture.device.setPhase(2)
            await fixture.devices.refreshNow()
            await fixture.settle()
            #expect(try await event(client, iid: temperature)["value"] == expected[temperature])
            #expect(try await client.request("GET", path).status == 200)

            // A handler may publish confirmed state while awaiting device I/O. Its event must wait for the ACK.
            let hap = try #require(fixture.bridge.bridge)
            await hap.registerWriteHandler(aid: 2, iid: UInt64(brightness), managesValue: true) { _ in
                await hap.updateCharacteristic(aid: 2, iid: UInt64(brightness), value: .int32(51), forceNotify: true)
                try await MonotonicClock.sleep(for: .milliseconds(75))
            }
            let write = JSONValue.object(["characteristics": .array([
                .object(["aid": .number(2), "iid": .number(Double(brightness)), "value": .number(51)]),
            ])])
            #expect(try await client.request("PUT", "/characteristics", body: data(write)).status == 204)
            #expect(await client.eventsBeforeLastResponse == 0)
            #expect(try await event(client, iid: brightness)["value"] == .number(51))
            #expect(fixture.device.writes == 0)
            #expect(fixture.device.error == nil)
        } catch {
            await client.close(); await fixture.stop()
            throw error
        }
        await client.close(); await fixture.stop()
    }

    // Multiple independent controllers exercise response/event frame ordering under concurrent load.
    @Test("Real miIO UDP and encrypted HAP TCP preserve invalid reads, recovery, UTF-8 limits and pairing rollback", arguments: 0..<8)
    func udpTCPAndRollback(_ iteration: Int) async throws {
        let fixture = try await Fixture.make()
        let first = WireHAPController(port: fixture.port)
        let retry = WireHAPController(port: fixture.port)
        do {
            try await first.connect()
            try await first.pair(setupCode: fixture.code)
            try await first.verify()
            await fixture.settle()
            #expect(fixture.bridge.isPaired)
            let identity = await first.accessoryIdentifier
            let key = await first.accessoryKey
            let uri = fixture.bridge.setupURI
            let good = try json(await first.request("GET", "/accessories"))
            try validateStrings(good)
            let device = try #require(good["accessories"]?.arrayValue?.first { $0["aid"]?.intValue == 2 })
            let chars = device["services"]?.arrayValue?.flatMap { $0["characteristics"]?.arrayValue ?? [] } ?? []
            let humidity = try #require(chars.first { $0["type"]?.stringValue == "10" })
            let temperature = try #require(chars.first { $0["type"]?.stringValue == "11" })
            let humidityIID = try #require(humidity["iid"]?.intValue)
            #expect(humidity["value"]?.doubleValue == 45)
            #expect(abs(try #require(temperature["value"]?.doubleValue) - 21.6) < 1e-8)
            #expect(await first.receivedFrames > 1)
            #expect(await first.largestFrame <= 1024)
            // This request also exercises a request spanning multiple authenticated 1024-byte frames.
            let subscription = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(humidityIID)), "ev": .bool(true)])]),
                "padding": .string(String(repeating: "x", count: 2500))])
            #expect(try await first.request("PUT", "/characteristics", body: data(subscription)).status == 204)
            let initial = try await event(first, iid: humidityIID)
            #expect(initial["value"]?.doubleValue == 45)

            fixture.device.setPhase(1)
            await fixture.devices.refreshNow()
            await fixture.settle()
            let unavailable = try await event(first, iid: humidityIID)
            #expect(unavailable["status"]?.intValue == -70402)
            #expect(unavailable["value"] == nil)
            let bad = try json(await first.request("GET", "/accessories"))
            let badDevice = try #require(bad["accessories"]?.arrayValue?.first { $0["aid"]?.intValue == 2 })
            for c in badDevice["services"]?.arrayValue?.flatMap({ $0["characteristics"]?.arrayValue ?? [] }) ?? [] {
                if ["B0", "A9", "10", "11"].contains(c["type"]?.stringValue ?? "") { #expect(c["value"] == .null) }
            }
            let read = try await first.request("GET", "/characteristics?id=2.\(humidityIID)")
            #expect(read.status == 207)
            #expect(try json(read)["characteristics"]?.arrayValue?.first?["status"]?.intValue == -70402)
            fixture.device.setPhase(2)
            await fixture.devices.refreshNow()
            await fixture.settle()
            #expect(try await event(first, iid: humidityIID)["value"]?.doubleValue == 55)

            let active = try #require(chars.first { $0["type"]?.stringValue == "B0" }?["iid"]?.intValue)
            let invalid = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(active)), "value": .number(2.5)])])])
            let rejected = try await first.request("PUT", "/characteristics", body: data(invalid))
            #expect(rejected.status == 207)
            #expect(try json(rejected)["characteristics"]?.arrayValue?.first?["status"]?.intValue == -70410)

            let nameIID = try #require(chars.first { $0["type"]?.stringValue == "E3" }?["iid"]?.intValue)
            let long = String(repeating: "中", count: 22)
            let rename = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(nameIID)), "value": .string(long)])])])
            #expect(try json(await first.request("PUT", "/characteristics", body: data(rename)))["characteristics"]?.arrayValue?.first?["status"]?.intValue == -70410)
            let legal = String(repeating: "中", count: 20) + "abcd"
            let subscribeName = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(nameIID)), "ev": .bool(true)])])])
            #expect(try await first.request("PUT", "/characteristics", body: data(subscribeName)).status == 204)
            _ = try await event(first, iid: nameIID)
            let validRename = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(nameIID)), "value": .string(legal)])])])
            #expect(try await first.request("PUT", "/characteristics", body: data(validRename)).status == 204)
            // The writer gets no event repeating its own value, neither before the response nor after it.
            #expect(try values(await first.takeEventsBeforeResponses(), iid: nameIID).isEmpty)
            let renamed = try json(await first.request("GET", "/characteristics?id=2.\(nameIID)"))
            #expect(renamed["characteristics"]?.arrayValue?.first?["value"]?.stringValue == legal)
            #expect(try values(await first.takeEventsBeforeResponses(), iid: nameIID).isEmpty)
            let noEvents = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(2), "ev": .bool(true)])])])
            #expect(try json(await first.request("PUT", "/characteristics", body: data(noEvents)))["characteristics"]?.arrayValue?.first?["status"]?.intValue == -70406)
            try validateStrings(json(await first.request("GET", "/accessories")))
            #expect(fixture.devices.snapshots["77"]?.device.name == fixture.originalName)
            #expect(fixture.device.encryptedRequests > 0)
            #expect(fixture.device.writes == 0)
            #expect(fixture.device.error == nil)

            let id = first.identifier
            let remove = TLV8.encode([(6, Data([1])), (0, Data([4])), (1, Data(id.utf8))])
            #expect(try await first.request("POST", "/pairings", body: remove).status == 200)
            await fixture.settle()
            #expect(!fixture.bridge.isPaired)
            #expect(try await first.request("GET", "/accessories").status == 470)
            await first.close()
            try await retry.connect()
            try await retry.pair(setupCode: fixture.code)
            try await retry.verify()
            #expect(await retry.accessoryIdentifier == identity)
            #expect(await retry.accessoryKey == key)
            #expect(try await retry.request("GET", "/accessories").status == 200)
            await fixture.settle()
            #expect(fixture.bridge.isPaired)
            #expect(fixture.bridge.setupURI == uri)
            #expect(fixture.device.writes == 0)
        } catch {
            await first.close(); await retry.close(); await fixture.stop()
            throw error
        }
        await first.close(); await retry.close(); await fixture.stop()
    }

    @Test("A write from Home is answered before any event it causes, and its own value is not echoed to the writer")
    func writeResponsePrecedesEvents() async throws {
        let fixture = try await Fixture.make()
        let controller = WireHAPController(port: fixture.port)
        do {
            let (active, state) = try await pairedPurifier(controller, fixture)
            let subscribe = JSONValue.object(["characteristics": .array([active, state].map {
                .object(["aid": .number(2), "iid": .number(Double($0)), "ev": .bool(true)])
            })])
            #expect(try await controller.request("PUT", "/characteristics", body: data(subscribe)).status == 204)
            #expect(try await event(controller, iid: active)["value"]?.intValue == 1)
            _ = try await event(controller, iid: state)

            let off = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(active)), "value": .number(0)])])])
            #expect(try await controller.request("PUT", "/characteristics", body: data(off)).status == 204)
            // Switching off changes the purifier's current state while the write runs; that event follows the response.
            #expect(await controller.takeEventsBeforeResponses().isEmpty)
            var after: [JSONValue] = []
            while !after.contains(where: { $0["iid"]?.intValue == state }) {
                after += try json(await controller.nextEvent())["characteristics"]?.arrayValue ?? []
            }
            #expect(after.first { $0["iid"]?.intValue == state }?["value"]?.intValue == 0)
            #expect(!after.contains { $0["iid"]?.intValue == active })
            let read = try json(await controller.request("GET", "/characteristics?id=2.\(active)"))
            #expect(read["characteristics"]?.arrayValue?.first?["value"]?.intValue == 0)
            #expect(try values(await controller.takeEventsBeforeResponses(), iid: active).isEmpty)
            #expect(fixture.device.writes == 1)
            #expect(fixture.device.error == nil)
        } catch {
            await controller.close(); await fixture.stop()
            throw error
        }
        await controller.close(); await fixture.stop()
    }

    @Test("A device read on its way to a written value never sends that passing value to Home")
    func settlingWriteSendsNoPassingValue() async throws {
        let fixture = try await Fixture.make()
        let controller = WireHAPController(port: fixture.port)
        do {
            _ = try await pairedPurifier(controller, fixture)
            let speed = try await rotationSpeed(controller)
            let subscribe = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(speed)), "ev": .bool(true)])])])
            #expect(try await controller.request("PUT", "/characteristics", body: data(subscribe)).status == 204)
            _ = try await event(controller, iid: speed)

            // Like a lamp read mid-fade: the first reads after the write report a level halfway there. Polls keep
            // publishing meanwhile, as they do in the app while other devices change state.
            fixture.device.setReadsBeforeSettling(2)
            let polling = Task { @MainActor in
                while !Task.isCancelled {
                    await fixture.devices.refreshNow()
                    try? await MonotonicClock.sleep(for: .milliseconds(40))
                }
            }
            defer { polling.cancel() }
            let full = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(speed)), "value": .number(100)])])])
            let written = try await controller.request("PUT", "/characteristics", body: data(full))
            // Home is answered before the device has settled; keep polling until it has.
            await fixture.settle()
            polling.cancel(); await polling.value
            #expect(written.status == 204)
            let read = try json(await controller.request("GET", "/characteristics?id=2.\(speed)"))
            #expect(read["characteristics"]?.arrayValue?.first?["value"]?.doubleValue == 100)
            // Anything Home heard about the speed since the write must agree with it.
            let heard = try values(await controller.takeEventsBeforeResponses(), iid: speed)
            #expect(heard.allSatisfy { $0["value"]?.doubleValue == 100 }, "Home was told \(heard)")
            #expect(fixture.device.error == nil)
        } catch {
            await controller.close(); await fixture.stop()
            throw error
        }
        await controller.close(); await fixture.stop()
    }

    @Test("A request that turns a device on applies its other values once the device is on")
    func turningOnPrecedesOtherWrites() async throws {
        let fixture = try await Fixture.make()
        let controller = WireHAPController(port: fixture.port)
        do {
            let (active, _) = try await pairedPurifier(controller, fixture)
            let speed = try await rotationSpeed(controller)
            fixture.device.setIgnoresSetsWhileOff(true)
            let off = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(active)), "value": .number(0)])])])
            #expect(try await controller.request("PUT", "/characteristics", body: data(off)).status == 204)

            // Home's order for a slider moved on a switched-off accessory: the level first, then turning it on.
            let on = JSONValue.object(["characteristics": .array([
                .object(["aid": .number(2), "iid": .number(Double(speed)), "value": .number(100)]),
                .object(["aid": .number(2), "iid": .number(Double(active)), "value": .number(1)]),
            ])])
            let written = try await controller.request("PUT", "/characteristics", body: data(on))
            #expect(written.status == 204, "\(String(decoding: written.body, as: UTF8.self))")
            // Once the device has settled, what it read back is published; a level it ignored would show here.
            await fixture.settle()
            let read = try json(await controller.request("GET", "/characteristics?id=2.\(speed),2.\(active)"))
            #expect(read["characteristics"]?.arrayValue?.map { $0["value"]?.intValue } == [100, 1])
            #expect(fixture.device.error == nil)
        } catch {
            await controller.close(); await fixture.stop()
            throw error
        }
        await controller.close(); await fixture.stop()
    }

    @Test("A slow lamp still answers Home at once, so a slider's next write never overtakes an unanswered one")
    func slowLampAnswersAtOnce() async throws {
        let fixture = try await Fixture.make(model: LoopbackMiioDevice.lampModel)
        let client = WireHAPController(port: fixture.port)
        do {
            try await client.connect()
            try await client.pair(setupCode: fixture.code)
            try await client.verify()
            let database = try json(await client.request("GET", "/accessories"))
            let lamp = try #require(database["accessories"]?.arrayValue?.first { $0["aid"]?.intValue == 2 })
            let chars = lamp["services"]?.arrayValue?.flatMap { $0["characteristics"]?.arrayValue ?? [] } ?? []
            let power = try #require(chars.first { $0["type"]?.stringValue == "25" }?["iid"]?.intValue)
            let brightness = try #require(chars.first { $0["type"]?.stringValue == "8" }?["iid"]?.intValue)
            let temperature = try #require(chars.first { $0["type"]?.stringValue == "CE" }?["iid"]?.intValue)
            let subscription = JSONValue.object(["characteristics": .array([power, brightness, temperature].map {
                .object(["aid": .number(2), "iid": .number(Double($0)), "ev": .bool(true)])
            })])
            #expect(try await client.request("PUT", "/characteristics", body: data(subscription)).status == 204)
            for _ in 0..<3 { _ = try await client.nextEvent() }
            func write(_ entries: [(Int, JSONValue)]) -> JSONValue {
                .object(["characteristics": .array(entries.map {
                    .object(["aid": .number(2), "iid": .number(Double($0.0)), "value": $0.1])
                })])
            }

            // Each lamp command takes 200 ms. Home's drag on the switched-off lamp starts with [Brightness, On] and
            // the lift sends the final level without waiting for that answer; one that came after the lift stayed
            // "Updating" in Home for good.
            fixture.device.setWriteDelay(0.2)
            var started = MonotonicClock.now
            #expect(try await client.request("PUT", "/characteristics", body: data(write([(brightness, .number(2)), (power, .bool(true))]))).status == 204)
            #expect(MonotonicClock.now - started < .milliseconds(150))
            started = MonotonicClock.now
            #expect(try await client.request("PUT", "/characteristics", body: data(write([(brightness, .number(31))]))).status == 204)
            #expect(MonotonicClock.now - started < .milliseconds(150))

            // The lamp gets power, then only the last level. Home wrote both, so it hears nothing back; a marker on
            // colour temperature shows that no event came before it.
            await fixture.settle()
            #expect(fixture.device.lampWrites == ["set_power", "set_bright"])
            let hap = try #require(fixture.bridge.bridge)
            await hap.updateCharacteristic(aid: 2, iid: UInt64(temperature), value: .int32(356), forceNotify: true)
            let next = try #require(json(await client.nextEvent())["characteristics"]?.arrayValue?.first)
            #expect(next["iid"]?.intValue == temperature, "Home was told \(next)")
            let state = try json(await client.request("GET", "/characteristics?id=2.\(power),2.\(brightness)"))["characteristics"]?.arrayValue ?? []
            #expect(state.first { $0["iid"]?.intValue == power }?["value"] == .bool(true))
            #expect(state.first { $0["iid"]?.intValue == brightness }?["value"] == .number(31))
            #expect(fixture.device.error == nil)
        } catch {
            await client.close(); await fixture.stop()
            throw error
        }
        await client.close(); await fixture.stop()
    }

    @Test("A write the device does not apply is corrected for the writer once the device has settled")
    func ignoredWriteIsCorrected() async throws {
        let fixture = try await Fixture.make()
        let controller = WireHAPController(port: fixture.port)
        do {
            _ = try await pairedPurifier(controller, fixture)
            let speed = try await rotationSpeed(controller)
            let subscribe = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(speed)), "ev": .bool(true)])])])
            #expect(try await controller.request("PUT", "/characteristics", body: data(subscribe)).status == 204)
            let before = try #require(try await event(controller, iid: speed)["value"]?.doubleValue)

            // Accepted, then ignored.
            fixture.device.setIgnoresWrites(true)
            let full = JSONValue.object(["characteristics": .array([.object(["aid": .number(2), "iid": .number(Double(speed)), "value": .number(100)])])])
            #expect(try await controller.request("PUT", "/characteristics", body: data(full)).status == 204)
            await fixture.settle()
            #expect(try await event(controller, iid: speed)["value"]?.doubleValue == before)
            let read = try json(await controller.request("GET", "/characteristics?id=2.\(speed)"))
            #expect(read["characteristics"]?.arrayValue?.first?["value"]?.doubleValue == before)
            #expect(fixture.device.error == nil)
        } catch {
            await controller.close(); await fixture.stop()
            throw error
        }
        await controller.close(); await fixture.stop()
    }

    @Test("A turn-off PUT bundled with rotation speed and target mode never switches mode or powers the purifier back on")
    func turnOffSuppressesBundledSpeedAndMode() async throws {
        let fixture = try await Fixture.make()
        let controller = WireHAPController(port: fixture.port)
        do {
            let (active, currentState) = try await pairedPurifier(controller, fixture)
            let database = try json(await controller.request("GET", "/accessories"))
            let device = try #require(database["accessories"]?.arrayValue?.first { $0["aid"]?.intValue == 2 })
            let services = device["services"]?.arrayValue ?? []
            let purifier = try #require(services.first { $0["type"]?.stringValue == "BB" })
            let chars = purifier["characteristics"]?.arrayValue ?? []
            let targetState = try #require(chars.first { $0["type"]?.stringValue == "A8" }?["iid"]?.intValue)
            let speed = try #require(chars.first { $0["type"]?.stringValue == "29" }?["iid"]?.intValue)
            let childLock = try #require(chars.first { $0["type"]?.stringValue == "A7" }?["iid"]?.intValue)
            // An unrelated switch service on the same accessory (the buzzer/alarm toggle) must not be suppressed
            // when the purifier service turns off.
            let alarmSwitchOn = try #require(services.first { service in
                guard service["type"]?.stringValue == "49" else { return false }
                let label = service["characteristics"]?.arrayValue?.first { $0["type"]?.stringValue == "23" }?["value"]?.stringValue
                return label == "提示音" || label == "Alarm"
            }?["characteristics"]?.arrayValue?.first { $0["type"]?.stringValue == "25" }?["iid"]?.intValue)

            let subscribe = JSONValue.object(["characteristics": .array([active, currentState, targetState, speed].map {
                .object(["aid": .number(2), "iid": .number(Double($0)), "ev": .bool(true)])
            })])
            #expect(try await controller.request("PUT", "/characteristics", body: data(subscribe)).status == 204)
            for _ in 0..<4 { _ = try await controller.nextEvent() }

            func collectCorrections(expecting expectedIIDs: Set<Int>) async throws -> [Int: JSONValue] {
                var seen: [Int: JSONValue] = [:]
                while !expectedIIDs.isSubset(of: seen.keys) {
                    let entries = try json(await controller.nextEvent())["characteristics"]?.arrayValue ?? []
                    for entry in entries {
                        if let iid = entry["iid"]?.intValue, let value = entry["value"] {
                            seen[iid] = value
                        }
                    }
                }
                return seen
            }

            // Purifier starts on in Auto mode (TargetAirPurifierState=1). Apple Home's Turn Off automation
            // bundles RotationSpeed and Manual target state alongside Active=0; child lock and another service
            // on the same accessory must still reach the device.
            let turnOff = JSONValue.object(["characteristics": .array([
                .object(["aid": .number(2), "iid": .number(Double(speed)), "value": .number(60)]),
                .object(["aid": .number(2), "iid": .number(Double(targetState)), "value": .number(0)]),
                .object(["aid": .number(2), "iid": .number(Double(childLock)), "value": .number(1)]),
                .object(["aid": .number(2), "iid": .number(Double(alarmSwitchOn)), "value": .bool(true)]),
                .object(["aid": .number(2), "iid": .number(Double(active)), "value": .number(0)]),
            ])])
            #expect(try await controller.request("PUT", "/characteristics", body: data(turnOff)).status == 204)
            await fixture.settle()

            #expect(fixture.device.propertyWrites == ["6.1=true", "8.1=true", "2.1=false"])

            let firstEvents = try await collectCorrections(expecting: [currentState, targetState, speed])
            #expect(firstEvents[currentState]?.intValue == 0)
            #expect(firstEvents[targetState]?.intValue == 1)
            #expect(firstEvents[speed]?.doubleValue == 0)

            let state = try json(await controller.request(
                "GET", "/characteristics?id=2.\(active),2.\(currentState),2.\(targetState),2.\(speed),2.\(childLock)"
            ))["characteristics"]?.arrayValue ?? []
            #expect(state.first { $0["iid"]?.intValue == active }?["value"]?.intValue == 0)
            #expect(state.first { $0["iid"]?.intValue == currentState }?["value"]?.intValue == 0)
            #expect(state.first { $0["iid"]?.intValue == targetState }?["value"]?.intValue == 1)
            #expect(state.first { $0["iid"]?.intValue == speed }?["value"]?.doubleValue == 0)
            #expect(state.first { $0["iid"]?.intValue == childLock }?["value"]?.intValue == 1)

            // Running the Turn Off automation again while already off must not briefly power the purifier on
            // or leave Home holding the unapplied speed/mode.
            let beforeRepeatCount = fixture.device.propertyWrites.count
            let repeatOff = JSONValue.object(["characteristics": .array([
                .object(["aid": .number(2), "iid": .number(Double(active)), "value": .number(0)]),
                .object(["aid": .number(2), "iid": .number(Double(speed)), "value": .number(60)]),
                .object(["aid": .number(2), "iid": .number(Double(targetState)), "value": .number(0)]),
            ])])
            #expect(try await controller.request("PUT", "/characteristics", body: data(repeatOff)).status == 204)
            await fixture.settle()
            #expect(Array(fixture.device.propertyWrites.dropFirst(beforeRepeatCount)) == ["2.1=false"])

            let secondEvents = try await collectCorrections(expecting: [targetState, speed])
            #expect(secondEvents[targetState]?.intValue == 1)
            #expect(secondEvents[speed]?.doubleValue == 0)
            #expect(fixture.device.error == nil)
        } catch {
            await controller.close(); await fixture.stop()
            throw error
        }
        await controller.close(); await fixture.stop()
    }

    private func rotationSpeed(_ controller: WireHAPController) async throws -> Int {
        let database = try json(await controller.request("GET", "/accessories"))
        let device = try #require(database["accessories"]?.arrayValue?.first { $0["aid"]?.intValue == 2 })
        return try #require(device["services"]?.arrayValue?.flatMap { $0["characteristics"]?.arrayValue ?? [] }
            .first { $0["type"]?.stringValue == "29" }?["iid"]?.intValue)
    }

    /// Pairs `controller` and returns the purifier's Active and Current Air Purifier State IIDs.
    private func pairedPurifier(_ controller: WireHAPController, _ fixture: Fixture) async throws -> (active: Int, state: Int) {
        try await controller.connect()
        try await controller.pair(setupCode: fixture.code)
        try await controller.verify()
        await fixture.settle()
        let database = try json(await controller.request("GET", "/accessories"))
        let device = try #require(database["accessories"]?.arrayValue?.first { $0["aid"]?.intValue == 2 })
        let chars = device["services"]?.arrayValue?.flatMap { $0["characteristics"]?.arrayValue ?? [] } ?? []
        return (try #require(chars.first { $0["type"]?.stringValue == "B0" }?["iid"]?.intValue),
                try #require(chars.first { $0["type"]?.stringValue == "A9" }?["iid"]?.intValue))
    }

    private func values(_ messages: [WireHAPController.Message], iid: Int) throws -> [JSONValue] {
        try messages.flatMap { try json($0)["characteristics"]?.arrayValue ?? [] }
            .filter { $0["aid"]?.intValue == 2 && $0["iid"]?.intValue == iid }
    }

    private func event(_ client: WireHAPController, iid: Int) async throws -> JSONValue {
        for _ in 0..<30 {
            let message = try await client.nextEvent()
            let value = try json(message)
            if let c = value["characteristics"]?.arrayValue?.first(where: { $0["aid"]?.intValue == 2 && $0["iid"]?.intValue == iid }) { return c }
        }
        throw WireHAPController.Failure.invalidHTTP
    }
    private func json(_ message: WireHAPController.Message) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: message.body)
    }
    private func data(_ value: JSONValue) throws -> Data { try JSONEncoder().encode(value) }
    private func validateStrings(_ json: JSONValue) throws {
        for accessory in json["accessories"]?.arrayValue ?? [] {
            for c in accessory["services"]?.arrayValue?.flatMap({ $0["characteristics"]?.arrayValue ?? [] }) ?? [] where c["format"]?.stringValue == "string" {
                if let value = c["value"]?.stringValue { #expect(value.utf8.count <= 64) }
            }
        }
    }

    @MainActor private struct Fixture {
        let device: LoopbackMiioDevice
        let api: LANMiotAPI
        let devices: DeviceController
        let store: HomeStore
        let bridge: HomeKitBridgeController
        let storage: VaultStorage
        let suite: String
        let defaults: UserDefaults
        let originalName: String
        let port: UInt16
        let code: String

        static func make(model: String = LoopbackMiioDevice.model, loopbackOnly: Bool = true) async throws -> Fixture {
            let device = try LoopbackMiioDevice(model: model)
            let name = String(repeating: "测试空气净化器🙂", count: 12)
            let local = LocalDevice(did: "77", name: name, model: model, host: "127.0.0.1", token: LoopbackMiioDevice.token)
            let config = LocalHomeConfig(devices: [local])
            let api = LANMiotAPI(config: { config }, transport: LoopbackMiioTransport(port: device.port))
            let devices = DeviceController(api: api, config: { config })
            await devices.refreshNow()
            #expect(devices.snapshots["77"]?.isOnline == true)
            let suite = "test.mijialan.wire.\(UUID().uuidString)"
            let defaults = try #require(UserDefaults(suiteName: suite))
            defaults.set(false, forKey: HomeKitBridgeController.keepAwakeKey)
            let store = HomeStore(provider: CapabilityHomeProvider(controller: devices), defaultsSuiteName: suite)
            for _ in 0..<100 where !store.hasReceivedInitialSnapshot { try await MonotonicClock.sleep(for: .milliseconds(2)) }
            let storage = VaultStorage()
            let vault = HomeKitBridgeVault(load: { storage.data.withLock { $0.map { .value($0) } ?? .missing } },
                save: { value in
                    guard !storage.rejectWrites.withLock({ $0 }) else { return false }
                    storage.data.withLock { $0 = value }
                    return true
                })
            let bridge = HomeKitBridgeController(vault: vault, defaults: defaults, port: 0, loopbackOnly: loopbackOnly)
            bridge.attach(to: store, capabilities: devices)
            await bridge.waitUntilIdle()
            guard case .running(let port) = bridge.status, let code = bridge.setupCode else {
                bridge.isEnabled = false
                await bridge.waitUntilIdle()
                devices.shutdown()
                await api.shutdown()
                await device.stop()
                defaults.removePersistentDomain(forName: suite)
                throw WireHAPController.Failure.closed
            }
            return Fixture(device: device, api: api, devices: devices, store: store, bridge: bridge, storage: storage,
                           suite: suite, defaults: defaults, originalName: name, port: port, code: code)
        }
        func settle() async {
            for _ in 0..<10 { await Task.yield() }
            await bridge.waitUntilIdle()
        }
        func stop() async {
            bridge.isEnabled = false
            await bridge.waitUntilIdle()
            devices.shutdown()
            await api.shutdown()
            await device.stop()
            defaults.removePersistentDomain(forName: suite)
        }
    }
}

private final class VaultStorage: Sendable {
    let data = LockedState<Data?>(initialState: nil)
    let rejectWrites = LockedState(initialState: false)
}
