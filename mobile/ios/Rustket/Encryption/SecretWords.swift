import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// The words of a password, to be read. Whoever shows them takes them away by `hide`: when the app leaves the front the
/// system takes its picture for the switcher.
struct SecretWords: View, Unprinted {
    let secret: Secret
    var id = "secret.words"
    /// Their height, for the empty box in their place.
    var measured: @MainActor (CGFloat) -> Void = { _ in }
    /// They have come into sight.
    var inSight: @MainActor () -> Void = {}
    /// The person has taken a picture of the screen with them on it.
    var pictured: @MainActor () -> Void = {}
    let hide: @MainActor () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.isSceneCaptured) private var isCaptured
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        Group {
            if isCaptured {
                Text(verbatim: texts.resolve(L10n.mobile_e2e_hidden_while_recorded))
                    .font(.subheadline)
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityIdentifier("\(id).hidden")
            } else {
                words(secret)
                    .privacySensitive()
                    .whole()
                    .onGeometryChange(for: CGFloat.self, of: \.size.height) { measured($0) }
                    .onGeometryChange(for: Bool.self) { place in
                        place.bounds(of: .scrollView)?.intersects(CGRect(origin: .zero, size: place.size)) ?? false
                    } action: {
                        if $0 { inSight() }
                    }
                    .accessibilityIdentifier(id)
            }
        }
        .whole()
        .frame(maxWidth: .infinity, alignment: .leading)
        .transition(.identity)
        .background {
            SceneFront(pictured: isCaptured ? {} : pictured) { isInFront in if !isInFront { hide() } }
                .accessibilityHidden(true)
        }
    }

    /// In the person's own text size, or in the next smaller one that a line holds the longest word of: a wider word gets a
    /// hyphen from the system, and whoever writes the password down would write that too. One that needs more than that
    /// is broken.
    private func words(_ secret: Secret) -> some View {
        let all = secret.reveal()
        let longest = all.split(whereSeparator: \.isWhitespace).map(\.count).max() ?? 0
        let sizes = DynamicTypeSize.allCases.filter { $0 <= textSize }.suffix(3).reversed()
        return ViewThatFits(in: .horizontal) {
            ForEach(Array(sizes), id: \.self) { size in
                ZStack(alignment: .topLeading) {
                    // As wide as the longest word.
                    Text(verbatim: String(repeating: "m", count: longest))
                        .fixedSize()
                        .hidden()
                        .accessibilityHidden(true)
                    Text(verbatim: all)
                        .whole()
                        .frame(minWidth: 0, idealWidth: 0, maxWidth: .infinity, alignment: .leading)
                }
                .dynamicTypeSize(size)
            }
            Text(verbatim: all).whole()
        }
        .font(.body.monospaced())
    }
}

/// Tells when the scene that it stands in leaves the front and when it is there, and of a picture that the person takes
/// of the screen while it is on it. SwiftUI's own `scenePhase` is wrong in a page that UIKit presents: there it says
/// `background` always.
struct SceneFront: UIViewRepresentable {
    var pictured: @MainActor () -> Void = {}
    let changed: @MainActor (Bool) -> Void

    final class Place: UIView {
        var pictured: @MainActor () -> Void = {}
        var changed: @MainActor (Bool) -> Void = { _ in }

        override init(frame: CGRect) {
            super.init(frame: frame)
            isUserInteractionEnabled = false
            let all: [(Selector, Notification.Name)] = [
                (#selector(leaves), UIScene.willDeactivateNotification),
                (#selector(comes), UIScene.didActivateNotification),
                (#selector(isPictured), UIApplication.userDidTakeScreenshotNotification),
            ]
            for (selector, name) in all {
                NotificationCenter.default.addObserver(self, selector: selector, name: name, object: nil)
            }
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { nil }

        private func isOwn(_ note: Notification) -> Bool {
            window?.windowScene.map { note.object as? UIScene === $0 } ?? false
        }

        @objc private func leaves(_ note: Notification) { if isOwn(note) { tell(false) } }

        @objc private func comes(_ note: Notification) { if isOwn(note) { tell(true) } }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            // Not within an update of SwiftUI's.
            Task { [weak self] in
                guard let self, let scene = window?.windowScene else { return }
                tell(scene.activationState == .foregroundActive)
            }
        }

        /// The system takes its picture of the app within a frame or two.
        private func tell(_ isInFront: Bool) {
            var now = Transaction(animation: nil)
            now.disablesAnimations = true
            withTransaction(now) { changed(isInFront) }
        }

        @objc private func isPictured() { if isOnScreen { pictured() } }

        /// Not scrolled away.
        private var isOnScreen: Bool {
            guard let window else { return false }
            var seen = convert(bounds, to: window).intersection(window.bounds)
            var next = superview
            while let view = next, !seen.isEmpty {
                if view.clipsToBounds || view is UIScrollView {
                    seen = seen.intersection(view.convert(view.bounds, to: window))
                }
                next = view.superview
            }
            return !seen.isEmpty
        }
    }

    func makeUIView(context: Context) -> Place { Place() }

    func updateUIView(_ place: Place, context: Context) { (place.pictured, place.changed) = (pictured, changed) }
}
