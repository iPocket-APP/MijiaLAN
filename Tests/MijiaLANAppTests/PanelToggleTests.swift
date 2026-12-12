import AppKit
import SwiftUI
import Testing
@testable import MijiaLANApp

@MainActor
@Suite(.serialized)
struct PanelToggleTests {
    private let icon = NSRect(x: 900, y: 1100, width: 24, height: 24)

    @Test("A status-button mouse-down cannot turn its mouse-up close into a reopen")
    func statusClickCloses() {
        let panel = makePresentation()
        panel.show()
        for _ in 0..<10 {
            panel.hideForOutsideMouseDown(at: NSPoint(x: icon.midX, y: icon.midY), statusItemFrame: icon)
            #expect(panel.isPresented)
            // The button's mouse-up action must still see the open panel.
            if panel.isPresented { panel.hide() } else { panel.show() }
            #expect(!panel.isPresented)
            // Next click can reverse the exit, just like a normal toggle.
            panel.show()
        }
        panel.stop()
    }

    @Test("A click outside the status item dismisses the panel")
    func outsideClickCloses() {
        let panel = makePresentation()
        panel.show()
        panel.hideForOutsideMouseDown(at: NSPoint(x: icon.minX - 10, y: icon.midY), statusItemFrame: icon)
        #expect(!panel.isPresented)
        panel.stop()
    }

    @Test("Missing status geometry still allows an outside click to dismiss")
    func missingIconFrame() {
        let panel = makePresentation()
        panel.show()
        panel.hideForOutsideMouseDown(at: .zero, statusItemFrame: nil)
        #expect(!panel.isPresented)
        panel.stop()
    }

    @Test("QRCode caches generated images across repeated renders")
    func qrCodeCacheReuse() throws {
        let first = try #require(QRCode.image(for: "X-HM://0023ISYWY1A2B"))
        let second = try #require(QRCode.image(for: "X-HM://0023ISYWY1A2B"))
        #expect(first === second)
    }

    @Test("Window envelope settles cleanly when navigating between compact home and taller settings routes")
    func windowHeightSettlesAcrossRoutes() async throws {
        let suite = "test.mijialan.panel.sizing.\(UUID().uuidString)"
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let model = AppModel(
            environment: ["MIJIALAN_EPHEMERAL": "1", "MIJIALAN_SNAPSHOT": "1"],
            secretStorage: .memory(),
            ephemeralDefaultsSuite: suite
        )
        defer { model.shutdown() }
        let session = PanelSession(route: .home)

        let window = NSWindow(
            contentRect: NSRect(x: -3000, y: -3000, width: PanelView.width, height: PanelView.maxHeight),
            styleMask: [.borderless], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        let presentation = PanelPresentation(window: window, reduceMotion: { false })
        defer { presentation.stop() }

        let host = NSHostingView(rootView: PresentedPanel(presentation: presentation) {
            PanelView(model: model, reduceMotionOverride: false, session: session)
                .background(PanelWindowSizing())
        })
        if #available(macOS 13, *) { host.sizingOptions = [] }
        window.contentView = host
        presentation.show()

        for _ in 0..<20 {
            host.layoutSubtreeIfNeeded()
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        let homeHeight = try #require(session.layouts[.home]?.totalHeight)
        #expect(abs(window.frame.height - homeHeight) <= 2)

        withAnimation(PanelMotion.animation) { session.route = .settings }
        for _ in 0..<30 {
            host.layoutSubtreeIfNeeded()
            try await Task.sleep(nanoseconds: 25_000_000)
        }
        let settingsHeight = try #require(session.layouts[.settings]?.totalHeight)
        #expect(settingsHeight > homeHeight)
        #expect(abs(window.frame.height - settingsHeight) <= 2)

        withAnimation(PanelMotion.animation) { session.route = .home }
        for _ in 0..<30 {
            host.layoutSubtreeIfNeeded()
            try await Task.sleep(nanoseconds: 25_000_000)
        }
        #expect(abs(window.frame.height - homeHeight) <= 2)
    }

    private func makePresentation() -> PanelPresentation {
        _ = NSApplication.shared
        let window = NSWindow(contentRect: NSRect(x: -2000, y: -2000, width: 20, height: 20),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        return PanelPresentation(window: window, reduceMotion: { true })
    }
}
