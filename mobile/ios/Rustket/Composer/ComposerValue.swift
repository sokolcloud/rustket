import RustketCore
import RustketKit
import SwiftUI

/// What stands in the composer beside the text, in words that are shown as they are. The page is told all of it at once
/// and changes what is another.
struct ComposerValue: Equatable, Unprinted {
    struct Line: Equatable, Unprinted {
        enum Kind {
            case error, waiting, note
            /// Why nothing can be written, or the question in the field's place.
            case instead
        }

        let kind: Kind
        let text: String
        /// Under it, in grey.
        var more: String?
        var id = "composer.line"
        /// Of the errors: the same one twice is two of them.
        var number = 0
        /// It is the first to go where there is little room, as who is typing.
        var givesWay = false
    }

    enum Sending {
        /// As far as the text is not blank.
        case on
        case off
        /// Something is on its way: a ring in place of the arrow.
        case waits
    }

    /// In place of the row: the person has to say yes before there is a field. Its words are the line's, and what was
    /// typed stands over them.
    struct Question: Equatable, Unprinted {
        let why: UnencryptedReason
        /// The button's words.
        let yes: String
        /// The answer is under way.
        let waits: Bool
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
    /// Without a field: its place stays empty, for nobody knows yet whether there is one.
    var keepsPlace = false
    /// Only without a field.
    var question: Question?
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
    /// What of the height gives way to nothing.
    var least: CGFloat = 0
    /// Whether the line over the field is shown, if there is one.
    var lineFits = true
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
                case .instead:
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: line.text).whole()
                        if let more = line.more { words(more) }
                    }
                }
            }
            .font(line.id == "composer.question" ? .subheadline : .footnote)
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

/// The yes under a question. While its answer is under way a ring stands in it.
struct QuestionButton: View, Unprinted {
    let question: ComposerValue.Question?
    let touched: @MainActor () -> Void
    let act: @MainActor () -> Void

    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        if let question {
            let layout = textSize.isAccessibilitySize ? AnyLayout(VStackLayout()) : AnyLayout(HStackLayout(spacing: 8))
            // Not disabled while it waits, so that VoiceOver keeps its place.
            Button {
                if !question.waits { act() }
            } label: {
                layout {
                    if question.waits {
                        ProgressView().tint(Color(.onAccent)).accessibilityHidden(true)
                    }
                    Text(verbatim: question.yes).whole()
                }
                .fontWeight(.semibold)
                .foregroundStyle(Color(.onAccent))
                .frame(maxWidth: .infinity, minHeight: 30)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .buttonBorderShape(textSize.isAccessibilitySize ? .roundedRectangle(radius: 20) : .automatic)
            .accessibilityIdentifier("composer.agree")
            .onEveryTouch(touched)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .comesAtOnce()
        }
    }
}
