import Foundation
import MijiaCore
import MijiaHomeKitBridge
import Testing
@testable import MijiaLANApp

struct SetupGuideTests {
    @Test func launchResumesAnUnfinishedGuide() throws {
        let suite = "MijiaLAN.SetupGuideTests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let saved: CredentialVault.Lookup = .value(Data())
        let guide = SetupGuideProgress(defaults: defaults)

        #expect(guide.shouldOpen(configuration: .missing))
        #expect(!guide.shouldOpen(configuration: saved))
        #expect(!guide.shouldOpen(configuration: .unavailable))

        #expect(guide.begin())
        let reopened = SetupGuideProgress(defaults: try #require(UserDefaults(suiteName: suite)))
        #expect(reopened.shouldOpen(configuration: saved))
        #expect(!reopened.shouldOpen(configuration: .unavailable))
        #expect(!reopened.begin())

        reopened.dismiss()
        #expect(!guide.shouldOpen(configuration: .missing))
        #expect(!guide.shouldOpen(configuration: saved))
    }

    @Test func pairingCodeAppearsWhenTheBridgeIsReady() {
        let uri = "X-HM://FIXTURE"
        let code = "031-45-154"
        let running = HomeKitBridgeController.Status.running(port: 12345)

        func state(_ status: HomeKitBridgeController.Status, enabled: Bool = true, paired: Bool = false,
                   resetting: Bool = false, refreshing: Bool = false, accessories: Int = 1) -> SetupGuideHomeState {
            SetupGuideHomeState(status: status, enabled: enabled, paired: paired, resetting: resetting, refreshingCode: refreshing,
                                accessories: accessories, uri: uri, code: code)
        }

        #expect(state(.starting) == .preparing)
        #expect(state(.failed("Unavailable")) == .failed("Unavailable"))
        #expect(state(running, enabled: false) == .bridgeOff)
        #expect(state(running, resetting: true) == .resetting)
        #expect(state(running, paired: true, resetting: true) == .resetting)
        #expect(state(running, refreshing: true) == .refreshingCode)
        #expect(state(running, accessories: 0) == .noAccessories)
        #expect(state(running) == .pairing(uri: uri, code: code))
        #expect(state(running, paired: true) == .paired)
    }

    @Test func manageHomeDevicesHidesPairingCodeWhenBridgeHasNoAccessoriesAndExplainsPairedEmptyBridge() {
        let uri = "X-HM://FIXTURE"
        let code = "031-45-154"
        let running = HomeKitBridgeController.Status.running(port: 12345)

        func state(
            _ status: HomeKitBridgeController.Status = running,
            enabled: Bool = true,
            paired: Bool = false,
            resetting: Bool = false,
            refreshing: Bool = false,
            exposed: Int = 0,
            hasDevices: Bool = true,
            supported: Int = 0,
            pendingSpecs: Bool = false
        ) -> SettingsHomeKitPairingSectionState {
            SettingsHomeKitPairingSectionState(
                status: status,
                enabled: enabled,
                paired: paired,
                resetting: resetting,
                refreshingCode: refreshing,
                exposedAccessoryCount: exposed,
                hasConfiguredDevices: hasDevices,
                supportedDeviceCount: supported,
                hasPendingSpecs: pendingSpecs,
                uri: uri,
                code: code
            )
        }

        // Hidden while bridge is not stably running or is transitioning
        #expect(state(enabled: false, exposed: 1) == .hidden)
        #expect(state(.starting, exposed: 1) == .hidden)
        #expect(state(.failed("err"), exposed: 1) == .hidden)
        #expect(state(resetting: true, exposed: 1) == .hidden)
        #expect(state(refreshing: true, exposed: 1) == .hidden)

        // Unpaired with 0 exposed accessories never displays the QR / setup code
        #expect(state(exposed: 0, hasDevices: false) == .unpairedNoAccessories(.noDevices))
        #expect(state(exposed: 0, hasDevices: true, supported: 2) == .unpairedNoAccessories(.allDisabled))
        #expect(state(exposed: 0, hasDevices: true, supported: 0, pendingSpecs: true) == .unpairedNoAccessories(.waitingForSpecs))
        #expect(state(exposed: 0, hasDevices: true, supported: 0, pendingSpecs: false) == .unpairedNoAccessories(.noSupportedDevices))

        // Unpaired with >= 1 exposed accessory shows QR / setup code
        #expect(state(exposed: 1, supported: 1) == .pairing(uri: uri, code: code))

        // Paired with 0 accessories surfaces the empty-bridge explanation; paired with >= 1 hides the section
        #expect(state(paired: true, exposed: 0) == .pairedEmpty)
        #expect(state(paired: true, exposed: 1, supported: 1) == .hidden)

        // Pairing diagnostics stays hidden when no pairing code is shown unless an attempt was already recorded
        #expect(!state(exposed: 0, hasDevices: true, supported: 0).showsPairingDiagnostics(hasExistingAttempt: false))
        #expect(state(exposed: 0, hasDevices: true, supported: 0).showsPairingDiagnostics(hasExistingAttempt: true))
        #expect(state(exposed: 1, supported: 1).showsPairingDiagnostics(hasExistingAttempt: false))
        #expect(state(paired: true, exposed: 0).showsPairingDiagnostics(hasExistingAttempt: false))
        #expect(state(.failed("err"), exposed: 0).showsPairingDiagnostics(hasExistingAttempt: false))
    }

    @Test @MainActor func homeKitSettingsStatusReflectsZeroBridgeableAccessoriesBeforePairing() async throws {
        let suite = "MijiaLAN.SetupGuideTests.status.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(false, forKey: "homekit_bridge_keep_awake")

        let storage = LockedBridgeStorage()
        let bridge = HomeKitBridgeController(
            vault: .init(
                load: { storage.load() },
                save: { storage.save($0) }
            ),
            defaults: defaults,
            port: 0,
            loopbackOnly: true
        )
        let store = HomeStore(provider: EmptyHomeProvider(), defaultsSuiteName: suite)
        for _ in 0..<100 where !store.hasReceivedInitialSnapshot {
            try await Task.sleep(nanoseconds: 5_000_000)
        }
        bridge.attach(to: store)
        await bridge.waitUntilIdle()
        defer { bridge.isEnabled = false }

        #expect(bridge.exposedDeviceCount == 0)
        #expect(!bridge.isPaired)
        L10n.$overrideLanguage.withValue(.zhHans) {
            #expect(HomeKitSettingsStatus(bridge: bridge).text == "尚未配对 · 暂无可桥接配件")
        }
        L10n.$overrideLanguage.withValue(.en) {
            #expect(HomeKitSettingsStatus(bridge: bridge).text == "Not paired · No bridgeable accessories")
        }
    }
}

private final class LockedBridgeStorage: @unchecked Sendable {
    private let lock = NSLock()
    private var data: Data?
    func load() -> CredentialVault.Lookup { lock.withLock { data.map(CredentialVault.Lookup.value) ?? .missing } }
    func save(_ value: Data?) -> Bool { lock.withLock { data = value; return true } }
}

private struct EmptyHomeProvider: HomeProvider {
    func events() -> AsyncStream<HomeProviderEvent> {
        AsyncStream { continuation in
            continuation.yield(.statusChanged(.connected))
            continuation.yield(.snapshotUpdated(SynthesizedHome()))
        }
    }
    func execute(_ command: DeviceCommand) async throws {}
    func refreshNow() async {}
    func setPollingContext(_ context: PollingContext) async {}
}
