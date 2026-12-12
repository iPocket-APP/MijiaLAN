import QuartzCore
import SwiftUI

/// One motion language for page navigation and the menu-bar panel itself.
enum PanelMotion {
    static let duration: TimeInterval = 0.26
    static var animation: Animation {
        if #available(macOS 14.0, *) {
            return Animation.smooth(duration: duration, extraBounce: 0)
        } else {
            return Animation.interpolatingSpring(mass: 1, stiffness: 380, damping: 39)
        }
    }
    static var timingFunction: CAMediaTimingFunction {
        CAMediaTimingFunction(controlPoints: 0.22, 1, 0.36, 1)
    }

    @MainActor
    static func animate(reducedMotion: Bool, _ changes: () -> Void, completion: @escaping @MainActor () -> Void) {
        let animation = reducedMotion ? nil : Self.animation
        if #available(macOS 14.0, *) {
            withAnimation(animation, completionCriteria: .logicallyComplete, changes) { completion() }
        } else {
            withAnimation(animation, changes)
            // Completions only record diagnostics or shrink the window envelope once settled.
            if reducedMotion { completion() }
            else { DispatchQueue.main.asyncAfter(deadline: .now() + duration, execute: completion) }
        }
    }
}

private struct PanelPresentedKey: EnvironmentKey {
    static let defaultValue = true
}

private struct NavigationMovesForwardKey: EnvironmentKey {
    static let defaultValue = true
}

extension EnvironmentValues {
    var panelPresented: Bool {
        get { self[PanelPresentedKey.self] }
        set { self[PanelPresentedKey.self] = newValue }
    }

    var navigationMovesForward: Bool {
        get { self[NavigationMovesForwardKey.self] }
        set { self[NavigationMovesForwardKey.self] = newValue }
    }
}
