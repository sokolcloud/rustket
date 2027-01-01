import RustketCore
import RustketKit
import SwiftUI

/// What the place of the messages holds.
enum RoomArea: Equatable, Unprinted {
    case list
    case loading
    case empty
    case locked(EncryptionNote)
    case failed(LocalizedText)
    case closed(LocalizedText)
    /// The server does not show it to one who is no member.
    case unreadable(LocalizedText)

    @MainActor
    init(_ model: RoomModel, _ keys: EncryptionModel) {
        self.init(
            model.phase, model.content, EncryptionNote(model.header, keys),
            hasMessages: model.view.lines.contains(where: \.isMessage), unreadable: model.unreadable)
    }

    init(
        _ phase: RoomPhase, _ content: RoomContent, _ note: EncryptionNote?, hasMessages: Bool,
        unreadable: LocalizedText? = nil
    ) {
        switch phase {
        case .failed(let sentence): self = .failed(sentence)
        case .closed(let sentence) where sentence == L10n.mobile_room_closed_signed_out: self = .closed(sentence)
        case .opening: self = .loading
        // Of a room or a thread that is gone the page goes too, as it was; a short message says why.
        case .closed, .open:
            if let unreadable {
                self = .unreadable(unreadable)
            } else if let note, !hasMessages {
                self = .locked(note)
            } else {
                switch content {
                case .loading: self = .loading
                case .empty: self = .empty
                case .lines: self = .list
                }
            }
        }
    }
}

/// Why nothing of an encrypted room can be read.
struct EncryptionNote: Equatable, Unprinted {
    let title: LocalizedText
    let reason: LocalizedText
    /// Somebody else has to do something.
    let waits: Bool
    /// The app cannot do it yet.
    let isLater: Bool
    var button: KeysButton?

    init?(_ header: RoomHeader?) {
        guard let header, let body = header.encryption.body else { return nil }
        let shown = EncryptionRules.body(body, room: header.name)
        (title, reason) = (shown.title, shown.words)
        (waits, isLater) = (body == .waitingKeys, body == .savePassphrase)
    }

    /// With its button while there is something to open.
    @MainActor
    init?(_ header: RoomHeader?, _ keys: EncryptionModel) {
        self.init(header)
        guard let header, let body = header.encryption.body else { return }
        let shown = EncryptionRules.body(body, room: header.name)
        if let words = shown.action, let opens = shown.opens, opens == keys.opens {
            button = KeysButton(words: words, takesTap: keys.takesTap)
        }
    }

    fileprivate var symbol: String { waits ? "clock" : "key" }
}

/// What stands below the messages at large text, as the list's last lines: under the list it would leave it no room.
struct RoomEnd: Equatable, Unprinted {
    var note: EncryptionNote?
    /// Why nothing can be written here.
    var reason: LocalizedText?
    /// Of the reason; only where the note has none.
    var button: KeysButton?
    /// The note beside what was typed: a line of its own below the rest, which stands where it does without it.
    var more: LocalizedText?

    /// Without the note.
    var first: RoomEnd? { note == nil && reason == nil ? nil : RoomEnd(note: note, reason: reason, button: button) }

    /// Nil: there is nothing to say.
    @MainActor
    static func of(_ model: RoomModel, note: EncryptionNote?, _ keys: EncryptionModel) -> RoomEnd? {
        var end = RoomEnd(note: note)
        // The field and its line go with the session, too.
        if !model.isEnded, case .closed(let reason) = ComposerLine.of(model.header) {
            (end.reason, end.more) = (reason, model.note(behind: reason))
            if note?.button == nil { end.button = KeysButton(model.header, keys) }
        }
        return end == RoomEnd() ? nil : end
    }
}

/// The line at the lower end of a room, but for the note.
struct RoomEndLine: View, Unprinted {
    let end: RoomEnd
    let unlock: @MainActor () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let note = end.note { EncryptionStrip(note: note, unlock: unlock) }
            if let reason = end.reason {
                Text(verbatim: texts.resolve(reason))
                    .comesAtOnce()
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .accessibilityIdentifier("room.bottom")
                if let button = end.button {
                    KeysButtonView(button: button, id: "room.unlock", act: unlock).padding(.horizontal, 16)
                }
            }
        }
        .font(.footnote)
        .frame(maxWidth: .infinity, alignment: .leading)
        .whole()
    }
}

/// The note below why nothing can be written.
struct RoomNoteLine: View, Unprinted {
    let note: LocalizedText

    @Environment(\.texts) private var texts

    var body: some View {
        Text(verbatim: texts.resolve(note))
            .foregroundStyle(Color(.secondaryText))
            .comesAtOnce()
            .accessibilityIdentifier("room.note")
            .font(.footnote)
            .padding(.horizontal, 16)
            .padding(.bottom, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .whole()
    }
}

/// Says who is typing. As high without anybody: no row moves for it.
struct TypingWords: View, Unprinted {
    let words: String?

    @Environment(\.dynamicTypeSize) private var textSize
    /// Compact on a turned phone, where the line is long and the list low.
    @Environment(\.verticalSizeClass) private var height
    /// Of one line, also in a script with marks above and below its letters.
    @ScaledMetric(relativeTo: .caption) private var line: CGFloat = 20

    var body: some View {
        Color.clear
            // iOS 26 makes an element without a name of it.
            .accessibilityHidden(true)
            .frame(height: textSize.isAccessibilitySize && height != .compact ? 2 * line : line)
            .overlay(alignment: .leading) {
                if let words {
                    Text(verbatim: words)
                        .font(.caption)
                        .foregroundStyle(Color(.secondaryText))
                        .accessibilityIdentifier("room.typing")
                        .comesAtOnce()
                }
            }
            .clipped()
            .padding(.horizontal, 16)
    }
}

/// Above messages that the server sends all the same.
struct EncryptionStrip: View, Unprinted {
    let note: EncryptionNote
    let unlock: @MainActor () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        let layout =
            textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 12))
        layout {
            words
            if let button = note.button { KeysButtonView(button: button, id: "timeline.unlock", act: unlock) }
        }
        .font(.subheadline)
        .padding(.horizontal, 16)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(.secondarySystemBackground), ignoresSafeAreaEdges: .horizontal)
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: note.symbol)
                    .accessibilityHidden(true)
                Text(verbatim: texts.resolve(note.title)).whole()
            }
            .fontWeight(.semibold)
            Group {
                Text(verbatim: texts.resolve(note.reason))
                if note.isLater { Text(verbatim: texts.resolve(L10n.mobile_room_encryption_later)) }
            }
            .whole()
            .foregroundStyle(Color(.secondaryText))
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("timeline.state")
    }
}

/// In place of the messages.
struct EncryptionPanel: View, Unprinted {
    let note: EncryptionNote
    let unlock: @MainActor () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        VStack(spacing: 8) {
            words
            if let button = note.button {
                SubmitButton(label: button.words, enabled: button.takesTap, action: unlock)
                    .accessibilityIdentifier("timeline.unlock")
                    .frame(maxWidth: 400)
                    .padding(.top, 8)
            }
        }
    }

    private var words: some View {
        VStack(spacing: 8) {
            Image(systemName: note.symbol)
                .font(.largeTitle)
                .foregroundStyle(Color(.secondaryText))
                .accessibilityHidden(true)
            Text(verbatim: texts.resolve(note.title))
                .font(.headline)
            Text(verbatim: texts.resolve(note.reason))
            if note.isLater {
                Text(verbatim: texts.resolve(L10n.mobile_room_encryption_later))
                    .foregroundStyle(Color(.secondaryText))
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("timeline.state")
    }
}

/// One thing where the messages would be, and what else belongs below them.
struct WithoutMessages<Content: View>: View, Unprinted {
    let end: RoomEnd?
    let top: CGFloat
    let bottom: CGFloat
    let unlock: @MainActor () -> Void
    @ViewBuilder let content: Content

    var body: some View {
        GeometryReader { area in
            ScrollView {
                VStack(spacing: 0) {
                    content
                        .multilineTextAlignment(.center)
                        .padding(24)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    if let first = end?.first { RoomEndLine(end: first, unlock: unlock) }
                    if let note = end?.more { RoomNoteLine(note: note) }
                }
                .frame(minHeight: max(0, area.size.height - top - bottom))
            }
            .contentMargins(.top, top, for: .scrollContent)
            .contentMargins(.bottom, bottom, for: .scrollContent)
            .scrollBounceBehavior(.basedOnSize)
            .scrollDismissesKeyboard(.interactively)
        }
    }
}
