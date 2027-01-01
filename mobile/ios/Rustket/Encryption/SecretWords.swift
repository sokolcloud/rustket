import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// The words of a password, to be read. Whoever shows them takes them away by `hide`, for good: when the app leaves the
/// front the system takes its picture for the switcher, and only another tap brings them back.
struct SecretWords: View, Unprinted {
    let secret: Secret
    var id = "secret.words"
    let hide: @MainActor () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.isSceneCaptured) private var isCaptured

    var body: some View {
        Group {
            if isCaptured {
                Text(verbatim: texts.resolve(L10n.mobile_e2e_hidden_while_recorded))
                    .font(.subheadline)
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityIdentifier("\(id).hidden")
            } else {
                Text(verbatim: secret.reveal())
                    .font(.body.monospaced())
                    .privacySensitive()
                    .accessibilityIdentifier(id)
            }
        }
        .whole()
        .frame(maxWidth: .infinity, alignment: .leading)
        .transition(.identity)
        .background {
            SceneLeaves {
                var now = Transaction(animation: nil)
                now.disablesAnimations = true
                withTransaction(now) { hide() }
            }
            .accessibilityHidden(true)
        }
    }
}

/// Tells when the scene that it stands in leaves the front. SwiftUI's own `scenePhase` is wrong in a page that UIKit
/// presents: there it says `background` always.
private struct SceneLeaves: UIViewRepresentable {
    let left: @MainActor () -> Void

    final class Place: UIView {
        var left: @MainActor () -> Void = {}

        override init(frame: CGRect) {
            super.init(frame: frame)
            isUserInteractionEnabled = false
            NotificationCenter.default.addObserver(
                self, selector: #selector(leaves), name: UIScene.willDeactivateNotification, object: nil)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { nil }

        @objc private func leaves(_ note: Notification) {
            guard let scene = window?.windowScene, note.object as? UIScene === scene else { return }
            left()
        }
    }

    func makeUIView(context: Context) -> Place { Place() }

    func updateUIView(_ place: Place, context: Context) { place.left = left }
}
