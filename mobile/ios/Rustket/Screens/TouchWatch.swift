import SwiftUI
import UIKit

extension View {
    /// Tells of every finger that comes down within this view, also on a disabled button, before a
    /// button there acts. It takes no touch from anybody: a gesture of SwiftUI over a scrolling column
    /// can stop it from scrolling.
    func onEveryTouch(_ touched: @escaping @MainActor () -> Void) -> some View {
        background { TouchWatch(touched: touched).accessibilityHidden(true) }
    }

    /// True from the first finger that comes down within this view, false when the last one is up, after
    /// what it did there, or when the view goes.
    func onHold(_ held: @escaping @MainActor (Bool) -> Void) -> some View {
        onFinger { held($0 != nil) }
    }

    /// The same, with the place in this view where the finger came down; nil: it is up.
    func onFinger(_ held: @escaping @MainActor (CGPoint?) -> Void) -> some View {
        background { TouchWatch(held: held).accessibilityHidden(true) }
    }
}

/// Marks the place and hangs the recognizer on the window.
struct TouchWatch: UIViewRepresentable {
    var touched: (@MainActor () -> Void)?
    var held: (@MainActor (CGPoint?) -> Void)?

    func makeUIView(context: Context) -> Place { Place() }

    func updateUIView(_ place: Place, context: Context) {
        place.touches.touched = touched
        place.touches.held = held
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
            // The end of a touch does not come any more.
            touches.letGo()
            window?.addGestureRecognizer(touches)
        }
    }

    /// Never recognizes anything, so that nothing waits for it or loses to it.
    final class Touches: UIGestureRecognizer {
        weak var place: UIView?
        var touched: (@MainActor () -> Void)?
        /// Where the first finger came down, in the place; nil: the last one is up.
        var held: (@MainActor (CGPoint?) -> Void)?
        /// A finger that came down within the place is there.
        private var isDown = false
        /// What `held` was told last.
        private var isHeld = false
        private var downs = 0

        init() {
            super.init(target: nil, action: nil)
            cancelsTouchesInView = false
            delaysTouchesBegan = false
            delaysTouchesEnded = false
        }

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
            guard let place else { return }
            guard let point = touches.lazy.map({ $0.location(in: place) }).first(where: place.bounds.contains)
            else { return }
            touched?()
            guard !isDown else { return }
            isDown = true
            isHeld = true
            downs += 1
            held?(point)
        }

        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) { finish(event) }

        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { finish(event) }

        /// Also when the system takes the touches away without a word.
        override func reset() {
            super.reset()
            lift()
        }

        // The column begins to scroll: another finger may still come.
        override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }

        override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }

        /// With the last finger up it is ready for the next touch.
        private func finish(_ event: UIEvent) {
            let all = event.touches(for: self) ?? []
            if all.allSatisfy({ $0.phase == .ended || $0.phase == .cancelled }) {
                state = .failed
                lift()
            }
        }

        /// This comes before the tap's action: the end is told one turn later, unless a finger is down again.
        private func lift() {
            guard isDown else { return }
            isDown = false
            let number = downs
            Task { [weak self] in
                guard let self, number == downs else { return }
                letGo()
            }
        }

        fileprivate func letGo() {
            isDown = false
            guard isHeld else { return }
            isHeld = false
            held?(nil)
        }
    }
}
