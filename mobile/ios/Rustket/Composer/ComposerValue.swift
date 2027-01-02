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
        /// The words of a button that ends what the line tells of.
        var cancel: String?
        /// One that does something about why nothing can be written.
        var button: Button?

        struct Button: Equatable, Unprinted {
            let text: String
            let takesTap: Bool
        }
    }

    /// A message that the next one quotes, or the one that is edited.
    struct Bar: Equatable, Identifiable, Unprinted {
        let id: String
        let title: String
        /// In grey, or why the message cannot be quoted any more.
        let excerpt: String?
        /// The words of its button.
        let remove: String
        var isEdit = false

        var spoken: String { [title, excerpt].compactMap { $0 }.joined(separator: ", ") }
    }

    /// "Also send to channel", with its box.
    struct Also: Equatable, Unprinted {
        let text: String
        let isOn: Bool
    }

    /// The names of the button that offers to choose files, and of its ways.
    struct Attach: Equatable, Unprinted {
        let name, photos, files: String
        /// Nil: the phone has none.
        let camera: String?
    }

    /// A file on its way, or one that did not get there; how much of it has gone is `UploadShare`'s.
    struct Upload: Equatable, Identifiable, Unprinted {
        let id: String
        let name: String
        let shows: UploadLine.Shows
        /// In grey, or why it failed.
        let text: String?
        /// Under that.
        var behind: String?
        /// Nil: there is no such button. The words, and what they are by ear.
        var retry: Button?
        /// "Cancel" or "Discard".
        let end: Button
        /// By ear: a ring stands in the buttons' place.
        var busy: String?

        struct Button: Equatable, Unprinted {
            let text, spoken: String
        }
    }

    /// The lock beside the text, and what it says by ear as a part of the field's own words.
    struct Mark: Equatable, Unprinted {
        let isClosed: Bool
        let words: String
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
        /// By ear alone, in place of that.
        var spokenField: String?
        var send = String()
        /// Why it is off, or what it waits for: by ear alone.
        var sendState: String?
        var hide = String()
    }

    /// Who is typing.
    var typing: String?
    var line: Line?
    /// Under the line, in the order in which they were chosen. Only with a field.
    var quotes: [Bar] = []
    /// The message whose text stands in the field, by its line's id. The button saves it, and its bar stands in place
    /// of the quotes, which are the draft's.
    var edit: Bar?
    var bars: [Bar] { edit.map { [$0] } ?? quotes }
    /// How often the person has chosen an edit: with each choice, also of the same message, the field gets the keyboard.
    var begun = 0
    /// Its bar comes into sight, with each choice anew.
    var chosen: ComposerModel.Chosen?
    /// Over the field of a thread; nil: there is none.
    var also: Also?
    /// Only with a field.
    var mark: Mark?
    /// Beside the field; nil: nothing can be sent with a message here.
    var attach: Attach?
    /// Nobody knows yet whether files may be sent: the field is as wide as it will be if they may, as in most rooms.
    var keepsAttachPlace = false
    /// Over all else, with a field or without.
    var uploads: [Upload] = []
    /// The person has come to write: the field gets the keyboard.
    var wantsField = false
    /// Without it nothing can be written. A text that stands there can still be read, chosen and copied.
    var hasField = true
    /// Without a field: its place stays empty, for nobody knows yet whether there is one.
    var keepsPlace = false
    /// Only without a field.
    var question: Question?
    var send = Sending.on
    /// It has waited for a while.
    var hasRing = false
    /// Whose button it is. A tap brings it back to the model.
    var tap: FieldTap?
    /// The button takes no tap now, nor its key.
    var rests = false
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
    var cancel: @MainActor () -> Void = {}
    var act: @MainActor () -> Void = {}

    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        if let cancel = line?.cancel {
            with(cancel, "composer.cancel", action: self.cancel)
        } else if let button = line?.button {
            with(button.text, "room.unlock", takesTap: button.takesTap, action: act)
        } else {
            words
        }
    }

    private func with(
        _ button: String, _ id: String, takesTap: Bool = true, action: @escaping @MainActor () -> Void
    ) -> some View {
        let layout =
            textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 0))
        return layout {
            words
            Button(action: action) {
                Text(verbatim: button).whole().font(.footnote.weight(.semibold))
                    .padding(.horizontal, 16)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(.rect)
            }
            .buttonStyle(.borderless)
            .disabled(!takesTap)
            .accessibilityIdentifier(id)
        }
        .comesAtOnce()
    }

    @ViewBuilder
    private var words: some View {
        if let line {
            Group {
                switch line.kind {
                case .error:
                    SymbolLine(symbol: "exclamationmark.circle.fill", text: line.text, color: Color(.errorText))
                case .waiting:
                    HStack(spacing: 8) {
                        ProgressView().accessibilityHidden(true)
                        grey(line.text)
                    }
                case .note:
                    grey(line.text)
                case .instead:
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: line.text).whole()
                        if let more = line.more { grey(more) }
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

    private func grey(_ text: String) -> some View {
        Text(verbatim: text).whole().foregroundStyle(Color(.secondaryText))
    }
}

/// The whole line is the box's button.
struct AlsoLine: View, Unprinted {
    let also: ComposerValue.Also?
    var set: @MainActor (Bool) -> Void = { _ in }

    var body: some View {
        if let also {
            Toggle(isOn: Binding(get: { also.isOn }, set: { set($0) })) {
                Text(verbatim: also.text).whole()
            }
            .toggleStyle(BoxStyle())
            .accessibilityIdentifier("composer.also")
            .comesAtOnce()
        }
    }
}

private struct BoxStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button {
            configuration.isOn.toggle()
        } label: {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: configuration.isOn ? "checkmark.square.fill" : "square")
                    .foregroundStyle(configuration.isOn ? Color.accentColor : Color(.secondaryText))
                configuration.label.multilineTextAlignment(.leading)
            }
            .font(.footnote)
            .padding(.horizontal, 16)
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        // By ear it is a switch, on or off.
        .accessibilityRepresentation { Toggle(isOn: configuration.$isOn) { configuration.label } }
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
