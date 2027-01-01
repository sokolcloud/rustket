import RustketKit
import SwiftUI

/// One part of a message.
struct PartView: View, Unprinted {
    let part: RowPart
    /// Shows a collapsed row.
    let show: @MainActor () -> Void

    var body: some View {
        switch part {
        case .collapsed(let line):
            VStack(alignment: .leading, spacing: 0) {
                QuietLine(symbol: "eye.slash", text: line.text, isItalic: true)
                Button(action: show) {
                    Text(verbatim: line.show)
                        .font(.subheadline.weight(.semibold))
                        .frame(minWidth: 44, minHeight: 44, alignment: .leading)
                        .contentShape(.rect)
                }
                .buttonStyle(.borderless)
            }
        case .system(let text):
            Text(verbatim: text)
                .font(.footnote)
                .multilineTextAlignment(.center)
                .foregroundStyle(Color(.secondaryText))
        case .call(let text):
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: "video")
                    .foregroundStyle(Color(.secondaryText))
                Text(verbatim: text).whole()
            }
            .font(.subheadline)
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 10))
        case .text(let text):
            HStack(alignment: .lastTextBaseline, spacing: 4) {
                BlocksView(blocks: text.blocks).whole()
                if let mark = text.mark { MarkView(mark: mark).comesAtOnce() }
            }
        case .placeholder(let placeholder):
            QuietLine(
                symbol: placeholder.symbol.map { $0 == .lock ? "lock" : "exclamationmark.triangle" },
                text: placeholder.text, isItalic: true, font: .body)
        case .note(let text):
            QuietLine(text: text, isItalic: true)
        case .warning(let text):
            SymbolLine(symbol: "exclamationmark.triangle", text: text, color: Color(.errorText))
                .font(.footnote)
        case .marks(let marks):
            FlowLayout { MarksView(marks: marks) }
        case .attachments(let nodes):
            AttachmentsView(nodes: nodes)
        // `RowView` draws them with what can be tapped in them, and the way over a reply above all parts.
        case .header, .reactions, .failed, .inThread, .thread: EmptyView()
        }
    }
}

/// That a message did not go out, or that nobody knows it, and what can be done.
struct FailedParts: View, Unprinted {
    let line: FailedLine
    /// The message's.
    let id: String
    let isRetrying: Bool
    let act: @MainActor (FailedAction.Kind) -> Void

    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                SymbolLine(
                    symbol: symbol, text: line.text, color: Color(line.mark == .waits ? .secondaryText : .errorText))
                if let reason = line.reason {
                    Text(verbatim: reason).foregroundStyle(Color(.secondaryText)).comesAtOnce()
                }
            }
            .font(.footnote)
            let layout =
                textSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
                : AnyLayout(FlowLayout(spacing: 20, rowSpacing: 0))
            layout {
                ForEach(line.actions, id: \.kind) { button($0) }.comesAtOnce()
            }
            // The ring stands where they stood: no line moves for it.
            .opacity(isRetrying ? 0 : 1)
            .allowsHitTesting(!isRetrying)
            .overlay(alignment: .leading) { if isRetrying { ProgressView().comesAtOnce() } }
        }
    }

    private var symbol: String {
        switch line.mark {
        case .notSent: "exclamationmark.circle.fill"
        case .maybeSent: "questionmark.circle.fill"
        case .waits: "clock"
        }
    }

    private func button(_ action: FailedAction) -> some View {
        Button {
            act(action.kind)
        } label: {
            Text(verbatim: action.name)
                .font(.subheadline.weight(.semibold))
                .multilineTextAlignment(.leading)
                .frame(minWidth: 44, minHeight: 44, alignment: .leading)
                .contentShape(.rect)
        }
        .buttonStyle(.borderless)
        .disabled(!action.isOn)
        .accessibilityIdentifier("row.\(id).\(action.kind)")
    }
}

/// Grey words, with or without a symbol before them.
private struct QuietLine: View, Unprinted {
    var symbol: String?
    let text: String
    var isItalic = false
    var font = Font.footnote

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            if let symbol { Image(systemName: symbol).imageScale(.small).comesAtOnce() }
            Text(verbatim: text)
                .italic(isItalic)
                .multilineTextAlignment(.leading)
                .whole()
        }
        .font(font)
        .foregroundStyle(Color(.secondaryText))
    }
}

/// Of a reply that the room shows too: whose thread it is of.
struct InThreadParts: View, Unprinted {
    let text: String

    var body: some View { QuietLine(symbol: "arrow.turn.down.right", text: text) }
}

struct HeaderParts: View, Unprinted {
    let header: RowHeader
    /// The message's.
    let id: String
    let places: AuthorPlaces

    var body: some View {
        FlowLayout(spacing: 6, rowSpacing: 0) {
            if !header.author.name.isEmpty {
                Text(verbatim: header.author.name.name())
                    .font(.subheadline.bold())
                    .multilineTextAlignment(.leading)
                    .place { [places] in places.name = $0 }
                    .accessibilityIdentifier("row.\(id).author")
                    .comesAtOnce()
            }
            Text(verbatim: header.time)
                .font(.footnote)
                .foregroundStyle(Color(.secondaryText))
            MarksView(marks: header.marks)
        }
    }
}

private struct MarksView: View, Unprinted {
    let marks: [MessageMark]

    var body: some View {
        ForEach(marks.indices, id: \.self) { MarkView(mark: marks[$0]).comesAtOnce() }
    }
}

private struct MarkView: View, Unprinted {
    let mark: MessageMark

    var body: some View {
        Group {
            switch mark.kind {
            case .encrypted: Image(systemName: "key").imageScale(.small)
            case .readable: Image(systemName: "lock.open").imageScale(.small)
            case .edited: Text(verbatim: mark.words)
            case .sending: Image(systemName: "clock").imageScale(.small)
            }
        }
        .comesAtOnce()
        .font(.footnote)
        .foregroundStyle(Color(.secondaryText))
    }
}

/// The reactions of a message, each a button. A finger needs more height than they have, and finds it within the row
/// alone: what lies further below belongs to the next message.
struct ReactionsView: View, Unprinted {
    let reactions: RowReactions
    /// The message's.
    let id: String
    let state: MessageState?
    let tap: (ReactionChip) -> Void
    let showWho: () -> Void

    /// So far a button reaches over what is drawn of it, above and below.
    static let reach: CGFloat = 6

    var body: some View {
        FlowLayout(spacing: 6, rowSpacing: 2 * Self.reach) {
            // By its key, not by its place: a finger that lifts after another one has come there would send that.
            ForEach(Array(reactions.chips.enumerated()), id: \.element.id) { index, chip in
                let isBusy = state?.isUnderWay(chip) == true
                #if DEBUG
                    let _ = RowView.heard?(id)
                #endif
                button {
                    // It keeps the finger: the row under it would uncover a spoiler.
                    if !isBusy { tap(chip) }
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 4) {
                        Text(verbatim: chip.emoji.name(40))
                            .multilineTextAlignment(.leading)
                            .whole()
                        Text(verbatim: chip.count)
                            .fontWeight(chip.isMine ? .bold : nil)
                            .monospacedDigit()
                    }
                    .modifier(Chip(isMine: chip.isMine))
                }
                .opacity(isBusy ? 0.45 : 1)
                .accessibilityIdentifier("row.\(id).reaction.\(index)")
            }
            .comesAtOnce()
            if let more = reactions.more {
                button(act: showWho) { Text(verbatim: more).modifier(Chip(isMine: false)) }
                    .accessibilityIdentifier("row.\(id).reaction.more")
                    .comesAtOnce()
            }
        }
    }

    private func button(act: @escaping () -> Void, @ViewBuilder label: () -> some View) -> some View {
        Button(action: act) {
            label()
                .padding(.vertical, Self.reach)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .padding(.vertical, -Self.reach)
    }
}

private struct Chip: ViewModifier {
    let isMine: Bool

    @ScaledMetric(relativeTo: .footnote) private var height: CGFloat = 32

    func body(content: Content) -> some View {
        content
            .font(.footnote)
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .frame(minWidth: 44, minHeight: max(32, height))
            .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 16))
            .overlay {
                if isMine {
                    RoundedRectangle(cornerRadius: 16).strokeBorder(Color.accentColor, lineWidth: 1.5).comesAtOnce()
                }
            }
    }
}

/// Under the first message of a thread.
struct ThreadParts: View, Unprinted {
    let line: ThreadLine

    @Environment(\.colorScheme) private var scheme
    @ScaledMetric(relativeTo: .footnote) private var dot: CGFloat = 8

    var body: some View {
        FlowLayout(rowSpacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: "bubble.left").imageScale(.small)
                Text(verbatim: line.replies).fontWeight(.semibold).whole()
            }
            .foregroundStyle(Color.accentColor)
            if let last = line.lastReply { Text(verbatim: last).comesAtOnce() }
            if let mark = line.text { Text(verbatim: mark).fontWeight(.semibold).comesAtOnce() }
            if let unread = line.unread {
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    Circle()
                        .fill(Color(rgb: BadgePalette.of(unread.tone, dark: scheme == .dark).background))
                        .frame(width: dot, height: dot)
                    Text(verbatim: unread.words).whole()
                }
                .comesAtOnce()
            }
        }
        .font(.footnote)
        .multilineTextAlignment(.leading)
        .foregroundStyle(Color(.secondaryText))
    }
}
