import RustketKit
import SwiftUI

/// What stands in the composer beside the text, in words that are shown as they are. The page is told all of it at once
/// and changes what is another.
struct ComposerValue: Equatable, Unprinted {
    struct Line: Equatable, Unprinted {
        enum Kind { case error, waiting, note }

        let kind: Kind
        let text: String
        var id = "composer.line"
    }

    enum Sending {
        /// As far as the text is not blank.
        case on
        case off
        /// Something is on its way: a ring in place of the arrow.
        case waits
    }

    /// The way to the newest message, over the list.
    struct Newest: Equatable, Unprinted {
        let label: String
        /// How many wait there; 0: none that is new.
        let count: Int
    }

    struct Words: Equatable, Unprinted {
        /// The field's name; it stands in the empty field too.
        var field = String()
        var send = String()
        /// Why it is off, or what it waits for: by ear alone.
        var sendState: String?
        var hide = String()
    }

    /// Who is typing.
    var typing: String?
    var line: Line?
    /// Without it nothing can be written. A text that stands there can still be read, chosen and copied.
    var hasField = true
    var send = Sending.on
    var newest: Newest?
    var words = Words()
}

/// What the page tells its owner of itself.
struct ComposerPlace: Equatable {
    /// Of the composer, without the keyboard.
    let height: CGFloat
    /// Whether there is room for what lies over the upper end of the list.
    let topFits: Bool
}

/// The line over the field.
struct ComposerLineView: View, Unprinted {
    let line: ComposerValue.Line?

    var body: some View {
        if let line {
            Group {
                switch line.kind {
                case .error:
                    SymbolLine(symbol: "exclamationmark.circle.fill", text: line.text, color: Color(.errorText))
                case .waiting:
                    HStack(spacing: 8) {
                        ProgressView().accessibilityHidden(true)
                        words(line.text)
                    }
                case .note:
                    words(line.text)
                }
            }
            .font(.footnote)
            .padding(.horizontal, 16)
            .padding(.top, 8)
            .padding(.bottom, 4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier(line.id)
            .comesAtOnce()
        }
    }

    private func words(_ text: String) -> some View {
        Text(verbatim: text).whole().foregroundStyle(Color(.secondaryText))
    }
}
