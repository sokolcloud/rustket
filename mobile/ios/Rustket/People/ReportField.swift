import RustketKit
import SwiftUI
import UIKit

/// The field of a report, which grows with its text. The model bounds the text, but never a word that is still being
/// composed.
final class ReportField: UITextView, UITextViewDelegate {
    private let model: ReportModel
    private var isPutting = false

    init(_ model: ReportModel) {
        self.model = model
        super.init(frame: .zero, textContainer: nil)
        font = .preferredFont(forTextStyle: .body)
        adjustsFontForContentSizeCategory = true
        textColor = .label
        backgroundColor = .clear
        isScrollEnabled = false
        textContainerInset = UIEdgeInsets(top: 11, left: 8, bottom: 11, right: 8)
        smartQuotesType = .no
        smartDashesType = .no
        inlinePredictionType = .no
        if #available(iOS 18.0, *) {
            writingToolsBehavior = .none
            supportsAdaptiveImageGlyph = false
        }
        allowsEditingTextAttributes = false
        accessibilityIdentifier = "report.field"
        text = model.text
        delegate = self
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    func textViewDidChange(_ textView: UITextView) { take() }

    override func unmarkText() {
        super.unmarkText()
        take()
    }

    private func take() {
        guard !isPutting else { return }
        let isComposing = markedTextRange != nil
        if model.isComposing != isComposing { model.isComposing = isComposing }
        guard !isComposing else { return }
        let cursor = model.edit(text)
        guard !model.text.utf8.elementsEqual(text.utf8) else { return }
        isPutting = true
        let cut = model.text
        text = cut
        let place = NSRange(location: cursor ?? textStorage.length, length: 0)
        selectedRange = place
        // Shaking the phone would bring back what had no room.
        undoManager?.removeAllActions()
        isPutting = false
        // After a paste UIKit puts the cursor behind all that was pasted, also what had no room.
        Task { [weak self] in
            guard let self, markedTextRange == nil, text.utf8.elementsEqual(cut.utf8) else { return }
            selectedRange = place
        }
    }

    /// Ends a word that is being composed. False: its end had no room, which nobody has seen yet.
    func finish() -> Bool {
        guard markedTextRange != nil else { return true }
        let all: String = text
        unmarkText()
        return all.utf8.elementsEqual(text.utf8)
    }

    /// UIKit's own holds the text, and is in every line that the system writes about a view.
    override var description: String { "\(Self.self)" }
}

extension ReportField: CustomReflectable {
    /// `dump` would print the text.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// The way from "Send" to the field.
@MainActor
final class ReportFieldHold {
    weak var field: ReportField?
}

struct ReportFieldView: UIViewRepresentable, Unprinted {
    let model: ReportModel
    let name: String
    let isReadOnly: Bool
    let hold: ReportFieldHold

    /// So many lines an empty one is high.
    private static let least: CGFloat = 3

    func makeUIView(context: Context) -> ReportField {
        let field = ReportField(model)
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        hold.field = field
        return field
    }

    func updateUIView(_ field: ReportField, context: Context) {
        field.accessibilityLabel = name
        guard field.isEditable == isReadOnly else { return }
        // Without the keyboard SwiftUI is asked for another focus, and goes round in a circle within its own update.
        Task { [weak field] in field?.isEditable = !model.isSending }
    }

    func sizeThatFits(_ size: ProposedViewSize, uiView: ReportField, context: Context) -> CGSize? {
        guard let width = size.width, width.isFinite, width > 0 else { return nil }
        let inset = uiView.textContainerInset
        let least = (uiView.font?.lineHeight ?? 0) * Self.least + inset.top + inset.bottom
        let height = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        return CGSize(width: width, height: max(least, height).rounded(.up))
    }
}
