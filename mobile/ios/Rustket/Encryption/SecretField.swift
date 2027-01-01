import RustketKit
import SwiftUI
import UIKit

/// The field for an encryption password. iOS gives it its own keyboard and no dictation, and without a content type asks
/// nobody to save what is typed. Not SwiftUI's: that takes a line break at the end of a paste as a space that nobody
/// sees, and drops everything at the first letter after another tap.
final class SecretField: UITextField, UITextFieldDelegate, UITextPasteDelegate {
    /// In UTF-16 units. What would make it longer is not taken at all: a password that is cut is a wrong one.
    private let most: Int
    var edited: (Secret) -> Void = { _ in }
    /// The key "Go".
    var sent: () -> Void = {}
    /// It keeps the keyboard while it takes nothing.
    var isResting = false

    init(most: Int) {
        self.most = most
        super.init(frame: .zero)
        font = .preferredFont(forTextStyle: .body)
        adjustsFontForContentSizeCategory = true
        textColor = .label
        isSecureTextEntry = true
        textContentType = nil
        autocorrectionType = .no
        autocapitalizationType = .none
        spellCheckingType = .no
        smartQuotesType = .no
        smartDashesType = .no
        smartInsertDeleteType = .no
        inlinePredictionType = .no
        returnKeyType = .go
        enablesReturnKeyAutomatically = true
        if #available(iOS 18.0, *) { writingToolsBehavior = .none }
        (delegate, pasteDelegate) = (self, self)
        addTarget(self, action: #selector(tell), for: .editingChanged)
        setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    private var words: String { text ?? String() }

    @objc private func tell() { edited(Secret(words)) }

    /// Nothing of it can be brought back, neither by a shake of the phone.
    func empty() {
        text = String()
        undoManager?.removeAllActions()
    }

    /// A tap anywhere on its row.
    func takeFocus() { if !isFirstResponder { _ = becomeFirstResponder() } }

    // It fills its box: a long finger brings the system's menu, with "Paste", wherever it comes down there.
    override func textRect(forBounds bounds: CGRect) -> CGRect {
        super.textRect(forBounds: bounds).insetBy(dx: 12, dy: 0)
    }

    override func editingRect(forBounds bounds: CGRect) -> CGRect {
        super.editingRect(forBounds: bounds).insetBy(dx: 12, dy: 0)
    }

    /// The system drops the whole text at the first change after that, unless it was put in since.
    override func becomeFirstResponder() -> Bool {
        let hasCome = super.becomeFirstResponder()
        let old = words
        if hasCome, !old.isEmpty {
            text = String()
            insertText(old)
        }
        return hasCome
    }

    private func hasRoom(for new: String, in old: Int) -> Bool {
        !isResting && words.utf16.count - old + new.utf16.count <= most
    }

    func textField(
        _ textField: UITextField, shouldChangeCharactersIn range: NSRange, replacementString string: String
    ) -> Bool { hasRoom(for: string, in: range.length) }

    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        sent()
        return false
    }

    // A paste

    /// As it was copied: the system makes a space of each line break only afterwards.
    func textPasteConfigurationSupporting(
        _ textPasteConfigurationSupporting: any UITextPasteConfigurationSupporting, transform item: any UITextPasteItem
    ) {
        guard item.itemProvider.canLoadObject(ofClass: String.self) else { return item.setNoResult() }
        _ = item.itemProvider.loadObject(ofClass: String.self) { text, _ in
            let words = text.map(Self.pasted)
            Task { @MainActor in
                if let words, !words.isEmpty { item.setResult(string: words) } else { item.setNoResult() }
            }
        }
    }

    /// Without the line breaks at both ends. One between two words is a space, as the system does it; nothing else is
    /// changed, also no space at an end.
    nonisolated static func pasted(_ text: String) -> String {
        let ends = CharacterSet(charactersIn: "\r\n")
        return text.trimmingCharacters(in: ends).replacing(#/\r\n|\r|\n/#, with: " ")
    }

    func textPasteConfigurationSupporting(
        _ textPasteConfigurationSupporting: any UITextPasteConfigurationSupporting,
        performPasteOf attributedString: NSAttributedString, to textRange: UITextRange
    ) -> UITextRange {
        let new = attributedString.string
        if hasRoom(for: new, in: offset(from: textRange.start, to: textRange.end)) {
            selectedTextRange = textRange
            insertText(new)
        }
        return selectedTextRange ?? textRange
    }

    func textPasteConfigurationSupporting(
        _ textPasteConfigurationSupporting: any UITextPasteConfigurationSupporting,
        shouldAnimatePasteOf attributedString: NSAttributedString, to textRange: UITextRange
    ) -> Bool { false }

    /// UIKit's own is in every line that the system writes about a view.
    override var description: String { "\(Self.self)" }
}

extension SecretField: CustomReflectable {
    /// `dump` would print the text.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// The way from the rest of its page to the field.
@MainActor
final class SecretFieldHold {
    weak var field: SecretField?
}

/// The field with its name over it, as a row of a page. The whole row takes the tap.
struct SecretFieldRow: View, Unprinted {
    let name: String
    let id: String
    /// Another number empties it.
    let empties: Int
    let isResting: Bool
    let hold: SecretFieldHold
    let edited: @MainActor (Secret) -> Void
    let sent: @MainActor () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: name)
                .font(.subheadline)
                .whole()
                .accessibilityHidden(true)
            FieldView(row: self)
                .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 12))
                .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Color(.fieldBorder)) }
        }
        .contentShape(.rect)
        .onTapGesture { hold.field?.takeFocus() }
    }

    private struct FieldView: UIViewRepresentable, Unprinted {
        let row: SecretFieldRow

        final class Keeper { var empties = 0 }

        func makeCoordinator() -> Keeper { Keeper() }

        func makeUIView(context: Context) -> SecretField {
            let field = SecretField(most: UnlockModel.most)
            field.accessibilityIdentifier = row.id
            context.coordinator.empties = row.empties
            row.hold.field = field
            return field
        }

        func updateUIView(_ field: SecretField, context: Context) {
            (field.edited, field.sent, field.isResting) = (row.edited, row.sent, row.isResting)
            field.accessibilityLabel = row.name
            guard context.coordinator.empties != row.empties else { return }
            context.coordinator.empties = row.empties
            field.empty()
        }

        static func dismantleUIView(_ field: SecretField, coordinator: Keeper) { field.empty() }

        func sizeThatFits(_ size: ProposedViewSize, uiView: SecretField, context: Context) -> CGSize? {
            guard let width = size.width, width.isFinite, width > 0 else { return nil }
            return CGSize(width: width, height: max(48, uiView.intrinsicContentSize.height.rounded(.up)))
        }
    }
}
