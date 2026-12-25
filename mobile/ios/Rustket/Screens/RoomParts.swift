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
    init(_ model: RoomModel) {
        self.init(
            model.phase, model.content, EncryptionNote(model.header),
            hasMessages: model.view.lines.contains(where: \.isMessage), unreadable: model.unreadable)
    }

    init(
        _ phase: RoomPhase, _ content: RoomContent, _ note: EncryptionNote?, hasMessages: Bool,
        unreadable: LocalizedText? = nil
    ) {
        switch phase {
        case .failed(let sentence): self = .failed(sentence)
        case .closed(let sentence) where sentence != L10n.mobile_room_closed_gone: self = .closed(sentence)
        case .opening: self = .loading
        // Of a room that is gone the page goes too, as it was; a short message says why.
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

    init?(_ header: RoomHeader?) {
        guard let header, let body = header.encryption.body else { return nil }
        switch body {
        case .enterPassphrase:
            title = L10n.e2e_body_encrypted_title(room: header.name)
            reason = L10n.e2e_body_enter_password
        case .savePassphrase:
            title = L10n.e2e_body_encrypted_title(room: header.name)
            reason = L10n.e2e_body_save_password
        case .waitingKeys:
            title = L10n.e2e_body_waiting_title
            reason = L10n.e2e_body_waiting(room: header.name)
        }
        waits = body == .waitingKeys
    }

    fileprivate var symbol: String { waits ? "clock" : "key" }
}

/// What stands below the messages.
struct RoomEnd: Equatable, Unprinted {
    var note: EncryptionNote?
    var reason: LocalizedText?
    var hasLocked = false
    /// Without what this version does: in the largest text that would fill the screen.
    var isShort = false

    var hasWords: Bool { reason != nil || hasLocked || !isShort }
    var isEmpty: Bool { note == nil && !hasWords }

    /// Why nothing can be written here.
    static func reason(_ header: RoomHeader?) -> LocalizedText? {
        switch header?.send {
        case .notJoined: return L10n.room_composer_block_not_subscribed
        case .archived: return L10n.room_composer_block_archived
        case .muted: return L10n.room_composer_block_muted
        case .readOnly: return L10n.room_composer_block_read_only
        case .youBlocked: return L10n.room_composer_block_you_blocked
        case .blockedByPartner: return L10n.room_composer_block_blocked
        case .allowed, .encryptionRequired, .askUnencrypted, nil: return nil
        }
    }
}

/// The line at the lower end of a room.
struct RoomEndLine: View, Unprinted {
    let end: RoomEnd

    @Environment(\.texts) private var texts

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let note = end.note { EncryptionStrip(note: note) }
            if end.hasWords {
                VStack(alignment: .leading, spacing: 4) {
                    if let reason = end.reason {
                        Text(verbatim: texts.resolve(reason)).comesAtOnce()
                    }
                    Group {
                        if end.hasLocked {
                            Text(verbatim: texts.resolve(L10n.mobile_room_encryption_later)).comesAtOnce()
                        }
                        if !end.isShort { Text(verbatim: texts.resolve(L10n.mobile_room_only_reading)) }
                    }
                    .foregroundStyle(Color(.secondaryText))
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("room.bottom")
            }
        }
        .font(.footnote)
        .frame(maxWidth: .infinity, alignment: .leading)
        .whole()
    }
}

/// Says who is typing. As high without anybody: no row moves for it.
struct TypingSlot: View, Unprinted {
    let sentence: LocalizedText?

    @Environment(\.texts) private var texts

    var body: some View { TypingWords(words: sentence.map(texts.resolve)) }
}

struct TypingWords: View, Unprinted {
    let words: String?

    @Environment(\.dynamicTypeSize) private var textSize
    /// Compact on a turned phone, where the line is long and the list low.
    @Environment(\.verticalSizeClass) private var height
    /// Of one line, also in a script with marks above and below its letters.
    @ScaledMetric(relativeTo: .caption) private var line: CGFloat = 20

    var body: some View {
        Color.clear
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

    @Environment(\.texts) private var texts

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: note.symbol)
                    .accessibilityHidden(true)
                Text(verbatim: texts.resolve(note.title)).whole()
            }
            .fontWeight(.semibold)
            Group {
                Text(verbatim: texts.resolve(note.reason))
                Text(verbatim: texts.resolve(L10n.mobile_room_encryption_later))
            }
            .foregroundStyle(Color(.secondaryText))
        }
        .font(.subheadline)
        .padding(.horizontal, 16)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(.secondarySystemBackground), ignoresSafeAreaEdges: .horizontal)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("timeline.state")
    }
}

/// In place of the messages.
struct EncryptionPanel: View, Unprinted {
    let note: EncryptionNote

    @Environment(\.texts) private var texts

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: note.symbol)
                .font(.largeTitle)
                .foregroundStyle(Color(.secondaryText))
                .accessibilityHidden(true)
            Text(verbatim: texts.resolve(note.title))
                .font(.headline)
            Text(verbatim: texts.resolve(note.reason))
            Text(verbatim: texts.resolve(L10n.mobile_room_encryption_later))
                .foregroundStyle(Color(.secondaryText))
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
    @ViewBuilder let content: Content

    var body: some View {
        GeometryReader { area in
            ScrollView {
                VStack(spacing: 0) {
                    content
                        .multilineTextAlignment(.center)
                        .padding(24)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    if let end { RoomEndLine(end: end) }
                }
                .frame(minHeight: max(0, area.size.height - top - bottom))
            }
            .contentMargins(.top, top, for: .scrollContent)
            .contentMargins(.bottom, bottom, for: .scrollContent)
            .scrollBounceBehavior(.basedOnSize)
        }
    }
}
