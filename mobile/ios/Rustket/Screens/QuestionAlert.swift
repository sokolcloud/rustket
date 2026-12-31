import RustketCore
import RustketKit
import UIKit

/// A question of the system over what is on screen. Its yes works once it was before the person's eyes for a while: a
/// second tap on what has asked it is not the yes.
@MainActor
final class QuestionAlert {
    struct Words: Unprinted {
        /// Nil: the text says it all.
        var title: LocalizedText?
        let text, yes, no: LocalizedText
        var isDestructive = true
    }

    private static let pause = Duration.milliseconds(100)

    let page: UIAlertController
    private let gate: QuestionGate

    /// `yes` and `no`: a button was tapped. Whoever has asked looks whether the question still stands.
    init(_ words: Words, in texts: Texts, yes: @escaping () -> Void, no: @escaping () -> Void) {
        let alert = UIAlertController(
            title: words.title.map(texts.resolve), message: texts.resolve(words.text), preferredStyle: .alert)
        page = alert
        gate = QuestionGate { [weak alert] in
            guard let alert, let window = alert.viewIfLoaded?.window else { return false }
            return !alert.isBeingPresented && !alert.isBeingDismissed && alert.presentedViewController == nil
                && window.windowScene?.activationState == .foregroundActive
        }
        let agree = UIAlertAction(
            title: texts.resolve(words.yes), style: words.isDestructive ? .destructive : .default
        ) { _ in yes() }
        agree.isEnabled = false
        alert.addAction(UIAlertAction(title: texts.resolve(words.no), style: .cancel) { _ in no() })
        alert.addAction(agree)
        gate.asks(true)
        Task { [weak gate, weak agree] in
            while let gate, let agree {
                let accepts = gate.accepts()
                if agree.isEnabled != accepts { agree.isEnabled = accepts }
                do { try await Task.sleep(for: Self.pause) } catch { return }
            }
        }
    }

    func goes() { gate.asks(false) }
}

extension QuestionAlert: CustomReflectable {
    /// `dump` would print a name.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
