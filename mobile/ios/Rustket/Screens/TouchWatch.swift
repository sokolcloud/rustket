import SwiftUI
import UIKit

extension View {
    /// Tells of every finger that comes down within this view, also on a disabled button, before a
    /// button there acts. It takes no touch from anybody: a gesture of SwiftUI over a scrolling column
    /// can stop it from scrolling.
    func onEveryTouch(_ touched: @escaping @MainActor () -> Void) -> some View {
        background { TouchWatch(touched: touched).accessibilityHidden(true) }
    }
}

/// Marks the place and hangs the recognizer on the window.
struct TouchWatch: UIViewRepresentable {
    let touched: @MainActor () -> Void

    func makeUIView(context: Context) -> Place { Place() }

    func updateUIView(_ place: Place, context: Context) {
        place.touches.touched = touched
    }

    final class Place: UIView {
        let touches = Touches()

        init() {
            super.init(frame: .zero)
            isUserInteractionEnabled = false
            touches.place = self
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { nil }

        override func willMove(toWindow window: UIWindow?) {
            super.willMove(toWindow: window)
            touches.view?.removeGestureRecognizer(touches)
            window?.addGestureRecognizer(touches)
        }
    }

    /// Never recognizes anything, so that nothing waits for it or loses to it.
    final class Touches: UIGestureRecognizer {
        weak var place: UIView?
        var touched: (@MainActor () -> Void)?

        init() {
            super.init(target: nil, action: nil)
            cancelsTouchesInView = false
            delaysTouchesBegan = false
            delaysTouchesEnded = false
        }

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
            guard let place else { return }
            if touches.contains(where: { place.bounds.contains($0.location(in: place)) }) { touched?() }
        }

        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) { finish(event) }

        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { finish(event) }

        // The column begins to scroll: another finger may still come.
        override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }

        override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }

        /// With the last finger up it is ready for the next touch.
        private func finish(_ event: UIEvent) {
            let all = event.touches(for: self) ?? []
            if all.allSatisfy({ $0.phase == .ended || $0.phase == .cancelled }) { state = .failed }
        }
    }
}
