import AppKit
import CoreImage
import CoreImage.CIFilterBuiltins
import MijiaCore
import MijiaHomeKitBridge
import MijiaLAN
import SwiftUI

struct PanelView: View {
    @ObservedObject var model: AppModel
    let updater: AppUpdater?
    var scrolls = true
    @StateObject private var session: PanelSession
    @State private var panelHeight: CGFloat?
    /// Non-animated AppKit window envelope height: grows immediately before expanding, and shrinks once after
    /// settling so WindowServer never recomputes transparent window shadows per frame or clips taller outgoing pages.
    @State private var hostHeight: CGFloat?
    @State private var generation = 0
    @State private var heightAnimationToken = 0
    @State private var lastHandledRoute: ControlCenterRoute
    @State private var movesForward = true
    @AppStorage("control_center_appearance") private var appearance = "system"
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var systemReduceMotion
    @Environment(\.panelPresented) private var panelPresented
    private let reduceMotionOverride: Bool?
    private var reduceMotion: Bool { reduceMotionOverride ?? systemReduceMotion }
    private var route: ControlCenterRoute { session.route }

    nonisolated static let maxHeight: CGFloat = 660
    nonisolated static let width: CGFloat = 360

    init(model: AppModel, updater: AppUpdater? = nil, scrolls: Bool = true, initialRoute: ControlCenterRoute = .home,
         reduceMotionOverride: Bool? = nil, session: PanelSession? = nil) {
        self.model = model; self.updater = updater; self.scrolls = scrolls
        self.reduceMotionOverride = reduceMotionOverride
        let state = session ?? PanelSession(route: initialRoute)
        _session = StateObject(wrappedValue: state)
        _lastHandledRoute = State(initialValue: state.route)
        let initialHeight = state.layouts[state.route]?.totalHeight
        _panelHeight = State(initialValue: initialHeight)
        _hostHeight = State(initialValue: initialHeight)
    }

    var body: some View {
        let palette = ControlCenterPalette(scheme: scheme)
        let card = ZStack(alignment: .top) {
            PanelPage(model: model, updater: updater, session: session, route: route, scrolls: scrolls, appearance: $appearance,
                      cachedLayout: session.layouts[route], fallbackTotalHeight: panelHeight,
                      navigate: navigate, measured: recordLayout)
                .frame(width: Self.width, height: scrolls ? panelHeight : nil, alignment: .top)
                .background(palette.panel)
                // Separate identities keep native controls from morphing into
                // controls on the next route while the page layers overlap.
                .id(route)
                .transition(pageTransition)
                .zIndex(pageZIndex(for: route))
        }
        .environment(\.navigationMovesForward, movesForward)
        .frame(width: Self.width, height: scrolls ? panelHeight : nil, alignment: .top)
        .clipped()
        .background(palette.panel)
        .clipShape(.rect(cornerRadius: 18))

        card
            .frame(width: Self.width, height: scrolls ? (hostHeight ?? panelHeight) : nil, alignment: .top)
            .fixedSize(horizontal: false, vertical: true)
            .panelWindowBackground(palette.panel)
            .background(PanelWindowAppearance(preference: appearance).allowsHitTesting(false))
            .tint(.blue)
            .environmentObject(session)
            .environmentObject(model.devices)
            .onAppear {
                model.warmHomeKitCaches()
                if scrolls { model.store.setPanelVisible(panelPresented) }
            }
            .onDisappear { if scrolls { model.store.setPanelVisible(false) } }
            .onValueChange(of: model.devices.structureRevision) { _ in
                model.warmHomeKitCaches()
            }
            .onValueChange(of: route) { destination in
                guard scrolls, destination != lastHandledRoute else { return }
                movesForward = destination.depth >= lastHandledRoute.depth
                lastHandledRoute = destination
                generation += 1
                if let known = session.layouts[destination]?.totalHeight {
                    applyTargetHeight(known, animated: panelPresented && panelHeight != nil && !reduceMotion)
                }
            }
            .onValueChange(of: panelPresented) { presented in
                if scrolls { model.store.setPanelVisible(presented) }
            }
            .onValueChange(of: model.config.devices.map(\.did)) { ids in
                session.prune(deviceIDs: Set(ids))
            }
    }

    private var pageTransition: AnyTransition {
        if reduceMotion { return .opacity }
        return .asymmetric(
            insertion: .modifier(active: PanelSlideFadeModifier(progress: 0, isInsertion: true),
                                 identity: PanelSlideFadeModifier(progress: 1, isInsertion: true)),
            removal: .modifier(active: PanelSlideFadeModifier(progress: 0, isInsertion: false),
                               identity: PanelSlideFadeModifier(progress: 1, isInsertion: false))
        )
    }

    private func pageZIndex(for screen: ControlCenterRoute) -> Double {
        Double(screen.depth * 10_000 + generation + 1)
    }

    private func applyTargetHeight(_ height: CGFloat, animated: Bool) {
        var immediate = Transaction(animation: nil)
        immediate.disablesAnimations = true
        heightAnimationToken += 1
        let token = heightAnimationToken

        if !animated {
            withTransaction(immediate) {
                hostHeight = height
                panelHeight = height
            }
            PanelTransitionDiagnostics.flushSoon()
            return
        }

        if height > (hostHeight ?? panelHeight ?? 0) {
            withTransaction(immediate) { hostHeight = height }
        }
        PanelMotion.animate(reducedMotion: false) {
            panelHeight = height
        } completion: {
            guard token == heightAnimationToken else { return }
            withTransaction(immediate) { hostHeight = panelHeight }
            PanelTransitionDiagnostics.flushSoon()
        }
    }

    private func recordLayout(_ screen: ControlCenterRoute, _ layout: PanelPageLayout) {
        guard scrolls else { return }
        // A disappearing page can still report geometry. Its measurement must
        // never resize the window for a newer destination.
        guard screen == route else { return }
        // The cache is not observable: saving geometry must not invalidate the
        // page stack in the middle of its insertion/removal animation.
        session.layouts[screen] = layout
        let height = layout.totalHeight
        guard panelHeight.map({ abs($0 - height) > 0.5 }) ?? true else {
            if hostHeight == nil {
                var immediate = Transaction(animation: nil)
                immediate.disablesAnimations = true
                withTransaction(immediate) { hostHeight = height }
            }
            return
        }
        let animate = panelPresented && panelHeight != nil && !reduceMotion
        PanelTransitionDiagnostics.record("heightTarget", ["route": screen.diagnosticName,
            "generation": generation, "height": height, "animated": animate])
        applyTargetHeight(height, animated: animate)
    }

    private func navigate(_ destination: ControlCenterRoute) {
        guard destination != route else { return }
        if route.ownsCloudImport { model.cancelImport() }
        if destination == .setupGuide { session.setupGuideUsesExistingDevices = false }
        movesForward = destination.depth >= route.depth
        lastHandledRoute = destination
        generation += 1
        let currentGeneration = generation
        let knownHeight = session.layouts[destination]?.totalHeight
        var immediate = Transaction(animation: nil)
        immediate.disablesAnimations = true
        if scrolls, let knownHeight, knownHeight > (hostHeight ?? panelHeight ?? 0) {
            withTransaction(immediate) { hostHeight = knownHeight }
        }
        heightAnimationToken += 1
        let heightToken = heightAnimationToken
        PanelTransitionDiagnostics.record("navigationBegin", ["from": route.diagnosticName,
            "to": destination.diagnosticName, "generation": generation,
            "forward": movesForward, "reducedMotion": reduceMotion, "height": panelHeight ?? 0])
        // The cached destination size avoids a temporary default-height page
        // on return. An uncached page measures itself before choosing a height.
        PanelMotion.animate(reducedMotion: reduceMotion) {
            session.route = destination
            if let knownHeight { panelHeight = knownHeight }
        } completion: {
            if scrolls, heightToken == heightAnimationToken, let panelHeight {
                withTransaction(immediate) { hostHeight = panelHeight }
            }
            guard currentGeneration == generation else { return }
            PanelTransitionDiagnostics.record("navigationEnd", ["route": destination.diagnosticName,
                "generation": currentGeneration, "height": panelHeight ?? 0])
            PanelTransitionDiagnostics.flushSoon()
        }
    }
}

/// Each route owns its scroll view and measures its actual content independently.
/// This keeps outgoing geometry, scroll offsets and controls out of the new page.
private struct PanelPage: View {
    @ObservedObject var model: AppModel
    let updater: AppUpdater?
    let session: PanelSession
    let route: ControlCenterRoute
    let scrolls: Bool
    @Binding var appearance: String
    let fallbackTotalHeight: CGFloat?
    let navigate: (ControlCenterRoute) -> Void
    let measured: (ControlCenterRoute, PanelPageLayout) -> Void
    @State private var contentHeight: CGFloat?
    @State private var headerHeight: CGFloat?
    @State private var footerHeight: CGFloat?
    @Environment(\.panelPresented) private var panelPresented
    @EnvironmentObject private var devices: DeviceController
    private var headerSideWidth: CGFloat { L10n.isEnglish ? 80 : 62 }

    init(model: AppModel, updater: AppUpdater?, session: PanelSession, route: ControlCenterRoute, scrolls: Bool, appearance: Binding<String>,
         cachedLayout: PanelPageLayout?, fallbackTotalHeight: CGFloat?,
         navigate: @escaping (ControlCenterRoute) -> Void,
         measured: @escaping (ControlCenterRoute, PanelPageLayout) -> Void) {
        self.model = model; self.updater = updater; self.session = session; self.route = route; self.scrolls = scrolls
        self._appearance = appearance; self.fallbackTotalHeight = fallbackTotalHeight
        self.navigate = navigate; self.measured = measured
        _contentHeight = State(initialValue: cachedLayout?.contentHeight)
        _headerHeight = State(initialValue: cachedLayout?.headerHeight)
        _footerHeight = State(initialValue: cachedLayout?.footerHeight)
    }

    private var layout: PanelPageLayout? {
        guard let contentHeight, let headerHeight else { return nil }
        if route == .home, footerHeight == nil { return nil }
        return PanelPageLayout(contentHeight: contentHeight, headerHeight: headerHeight,
                               footerHeight: route == .home ? (footerHeight ?? 0) : 0)
    }

    private var viewportHeight: CGFloat? {
        if let layout { return layout.viewportHeight }
        guard let fallbackTotalHeight else { return nil }
        let chrome = (headerHeight ?? 48) + (route == .home ? (footerHeight ?? 36) : 0)
        return max(120, fallbackTotalHeight - chrome)
    }

    var body: some View {
        VStack(spacing: 0) {
            header.readPanelHeight { headerHeight = $0 }
            if scrolls {
                ScrollView {
                    page.frame(maxWidth: .infinity, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                        .readPanelHeight { contentHeight = $0 }
                        .background(PanelScrollState(session: session, route: route, isPresented: panelPresented))
                }
                .frame(height: viewportHeight)
            } else { page }
            if route == .home {
                footer.readPanelHeight { footerHeight = $0 }
            }
        }
        .frame(width: PanelView.width)
        .fixedSize(horizontal: false, vertical: true)
        .onValueChange(of: layout, initial: true) { value in
            if let value { measured(route, value) }
        }
    }

    @ViewBuilder private var header: some View {
        switch route {
        case .home:
            let onlineCount = model.config.devices.filter { devices.snapshots[$0.did]?.isOnline == true }.count
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(L10n.tr("米家局域网桥", "MijiaLAN")).font(.system(size: 15, weight: .semibold))
                    HStack(spacing: 6) {
                        Circle().fill(onlineCount > 0 ? Color.green : .secondary).frame(width: 7, height: 7)
                        Text(model.isRediscovering ? L10n.tr("正在扫描局域网…", "Scanning the LAN…") : L10n.tr("\(onlineCount) 台在线 · 共 \(model.config.devices.count) 台", "\(onlineCount) online · \(model.config.devices.count) total"))
                            .font(.system(size: 12)).foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 0)
                HStack(spacing: 2) {
                    if model.isRediscovering { ProgressView().controlSize(.small).frame(width: 30, height: 30) }
                    else { ControlCenterIconButton(title: L10n.tr("重新扫描局域网", "Scan the LAN Again"), symbol: "arrow.clockwise") { model.rediscoverNow() } }
                    ControlCenterIconButton(title: L10n.tr("设置", "Settings"), symbol: "gearshape") { navigate(.settings) }
                        .keyboardShortcut(",", modifiers: .command)
                }
            }
            .padding(.leading, 16).padding(.trailing, 12).padding(.top, 14).padding(.bottom, 12)
        case .setupGuide:
            Text(L10n.tr("引导教程", "Setup Guide")).font(.headline)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16).padding(.vertical, 12)
        case .device(let did):
            detailHeader(title: model.config.devices.first(where: { $0.did == did }).map(DevicePresentation.name) ?? L10n.tr("设备", "Devices")) {
                if let snapshot = devices.snapshots[did] { ControlCenterPower(controller: devices, snapshot: snapshot) }
            }
        case .settings:
            detailHeader(title: L10n.tr("设置", "Settings")) { EmptyView() }
        case .settingsHomeKit:
            detailHeader(title: L10n.tr("管理家庭设备", "Manage Home Devices"), backTitle: L10n.tr("设置", "Settings"), backRoute: .settings) { EmptyView() }
        case .settingsDevices:
            detailHeader(title: L10n.tr("米家设备", "Mijia Devices"), backTitle: L10n.tr("设置", "Settings"), backRoute: .settings) { EmptyView() }
        case .settingsImport:
            detailHeader(title: L10n.tr("导入米家设备", "Import Mijia Devices"), backTitle: L10n.tr("设置", "Settings"), backRoute: .settings) { EmptyView() }
        case .settingsManualAdd:
            detailHeader(title: L10n.tr("手动添加设备", "Add Device Manually"), backTitle: L10n.tr("设置", "Settings"), backRoute: .settings) { EmptyView() }
        }
    }

    private func detailHeader<Trailing: View>(title: String, backTitle: String = L10n.tr("设备", "Devices"), backRoute: ControlCenterRoute = .home,
                                             @ViewBuilder trailing: () -> Trailing) -> some View {
        HStack(spacing: 4) {
            Button { navigate(backRoute) } label: {
                Label(backTitle, systemImage: "chevron.left").font(.system(size: 13)).foregroundStyle(.blue)
                    .lineLimit(1).padding(.vertical, 8)
            }
            .buttonStyle(.plain).frame(width: headerSideWidth, alignment: .leading).keyboardShortcut(.leftArrow, modifiers: .command)
            Text(title).font(.system(size: 15, weight: .semibold)).lineLimit(1).help(title)
                .frame(maxWidth: .infinity)
            ZStack { trailing() }.frame(width: headerSideWidth, height: 30, alignment: .trailing)
        }
        .padding(.horizontal, 14).padding(.top, 10).padding(.bottom, 8)
    }

    @ViewBuilder private var page: some View {
        switch route {
        case .home:
            VStack(spacing: 0) {
                if let error = model.configurationError {
                    HStack {
                        Label(AppModel.describe(error), systemImage: ControlCenterSymbol.keychainUnavailable)
                        if error == .unavailable {
                            Button(L10n.tr("重试读取", "Retry"), action: model.retryLoadingConfiguration)
                        }
                    }
                    .font(.caption).foregroundStyle(.orange).padding(12)
                }
                ControlCenterDevices(model: model, session: session, openDevice: { navigate(.device($0)) }, openSetup: { navigate(.setupGuide) })
            }
        case .setupGuide:
            SetupGuide(model: model, bridge: model.bridge, session: session, navigate: navigate, onFinish: dismissSetupGuide)
        case .device(let did):
            if let device = model.config.devices.first(where: { $0.did == did }) {
                ControlCenterDeviceDetail(model: model, device: device).id(did)
            }
        case .settings:
            ControlCenterSettings(model: model, bridge: model.bridge, updater: updater, appearance: $appearance, navigate: navigate)
        case .settingsHomeKit:
            SettingsHomeKitManagement(model: model, bridge: model.bridge)
        case .settingsDevices:
            SettingsDeviceManagement(model: model)
        case .settingsImport:
            DeviceImportCard(model: model, onCancel: { navigate(.settings) }, onViewDevices: { navigate(.settingsDevices) })
                .padding(.horizontal, 16).padding(.top, 6).padding(.bottom, 16)
        case .settingsManualAdd:
            SettingsManualDevice(model: model, draft: session.manual)
        }
    }

    private func dismissSetupGuide() {
        model.setupGuideProgress.dismiss()
        navigate(.home)
    }

    private var footer: some View {
        HStack {
            if let updater {
                PanelUpdateStatus(updater: updater)
            } else {
                PanelUpdateStatus.lanControl
            }
            Spacer()
            TimelineView(PanelTimelineSchedule(interval: 30, isActive: panelPresented)) { context in
                Text(model.lastRediscoveryAt.map { context.date.timeIntervalSince($0) < 60 ? L10n.tr("上次扫描 刚刚", "Scanned just now") : L10n.tr("扫描 ", "Scanned ") + $0.formatted(.relative(presentation: .named)) } ?? L10n.tr("尚未扫描", "Not Scanned Yet"))
                    .font(.system(size: 11))
            }
        }
        .foregroundStyle(.secondary).padding(.vertical, 9).padding(.horizontal, 16)
        .overlay(alignment: .top) { Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.5) }
    }

}

private struct PanelUpdateStatus: View {
    @ObservedObject var updater: AppUpdater

    var body: some View {
        if let version = updater.availableVersion {
            Button { updater.checkForUpdates() } label: {
                Label(L10n.tr("更新至 \(version)", "Update to \(version)"), systemImage: "arrow.down.circle.fill")
                    .font(.system(size: 11))
            }
            .buttonStyle(.plain).foregroundStyle(.blue)
        } else {
            Self.lanControl
        }
    }

    static var lanControl: some View {
        Label(L10n.tr("控制只走局域网", "LAN Control Only"), systemImage: "lock").font(.system(size: 11))
    }
}

/// Retains TimelineView's content identity while removing all future display ticks when the panel is hidden.
struct PanelTimelineSchedule: TimelineSchedule {
    var interval: TimeInterval
    var isActive: Bool

    func entries(from startDate: Date, mode: TimelineScheduleMode) -> AnySequence<Date> {
        guard isActive else { return AnySequence([startDate]) }
        return AnySequence(PeriodicTimelineSchedule(from: startDate, by: interval).entries(from: startDate, mode: mode))
    }
}

private struct PanelSlideFadeModifier: ViewModifier {
    let progress: CGFloat
    let isInsertion: Bool
    @Environment(\.navigationMovesForward) private var movesForward

    func body(content: Content) -> some View {
        let travel: CGFloat = isInsertion ? (movesForward ? 26 : -26) : (movesForward ? -14 : 14)
        let opacity: Double = isInsertion ? Double(progress) : Double(0.35 + 0.65 * progress)
        content
            .compositingGroup()
            .opacity(opacity)
            .offset(x: (1 - progress) * travel)
    }
}

enum QRCode {
    private nonisolated(unsafe) static let cache: NSCache<NSString, NSImage> = {
        let cache = NSCache<NSString, NSImage>()
        cache.countLimit = 16
        return cache
    }()

    static func image(for string: String) -> NSImage? {
        let key = string as NSString
        if let cached = cache.object(forKey: key) { return cached }
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(string.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let rep = NSCIImageRep(ciImage: output.transformed(by: CGAffineTransform(scaleX: 8, y: 8)))
        let image = NSImage(size: rep.size)
        image.addRepresentation(rep)
        cache.setObject(image, forKey: key)
        return image
    }
}

private struct PanelHeightPreference: PreferenceKey {
    static let defaultValue: CGFloat? = nil

    static func reduce(value: inout CGFloat?, nextValue: () -> CGFloat?) {
        value = nextValue() ?? value
    }
}

private extension View {
    @ViewBuilder
    func readPanelHeight(_ update: @escaping (CGFloat) -> Void) -> some View {
        if #available(macOS 13, *) {
            onGeometryChange(for: CGFloat.self, of: { ceil($0.size.height) }, action: update)
        } else {
            background {
                GeometryReader { geometry in
                    Color.clear.preference(key: PanelHeightPreference.self, value: ceil(geometry.size.height))
                }
            }
            .onPreferenceChange(PanelHeightPreference.self) { height in
                if let height { update(height) }
            }
        }
    }
}
