import RustketKit
import SwiftUI

/// A message, drawn from its finished parts and one element to VoiceOver.
struct RowView: View, Unprinted {
    let row: RowValue
    let face: RowFace
    let startsGroup: Bool
    let acts: TimelineActs

    @Environment(\.dynamicTypeSize) private var textSize
    /// Between two rows of a group there are two of it, one of each: what the marks above and below the letters of
    /// some scripts need.
    @ScaledMetric(relativeTo: .body) private var air: CGFloat = 2

    var body: some View {
        let spoken = face.spoken(isRetrying: isRetrying)
        // Until there is a menu nobody takes these.
        let actions = spoken.actions.filter { ![.quote, .copy, .selectText].contains($0.kind) }
        drawn
            .contentShape(.accessibility, .rect)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: spoken.label))
            // Without it a double tap would be a finger's tap in the middle of the row, on whatever quote or link is
            // there.
            .accessibilityAction { if let shows = spoken.shows { act(shows) } }
            // The action brings it, and most rows do nothing.
            .accessibilityRemoveTraits(.isButton)
            .accessibilityActions {
                // SwiftUI hands them to VoiceOver from the last to the first (seen on iOS 27.3).
                ForEach(actions.indices.reversed(), id: \.self) { index in
                    let action = actions[index]
                    Button {
                        act(action.kind)
                    } label: {
                        Text(verbatim: action.name)
                    }
                }
            }
            .accessibilityIdentifier("row.\(row.id)")
    }

    /// For the eye and the finger.
    var drawn: some View {
        Group {
            if case .system? = face.parts.first {
                VStack(spacing: 6) { parts(face.parts[...]) }
                    .padding(.horizontal, 24)
                    .padding(.vertical, 6)
                    .frame(maxWidth: .infinity)
            } else {
                message
                    .padding(.horizontal, 12)
                    .padding(.top, startsGroup ? 8 + air : air)
                    .padding(.bottom, air)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .comesAtOnce()
        // One letter can carry hundreds of marks and would be drawn over the rows around it: they get what is empty
        // in those.
        .clipShape(Rectangle().inset(by: -air))
        .frame(minHeight: isCovered ? 44 : nil, alignment: .top)
        .contentShape(.rect)
        // A link in the row comes first.
        .gesture(TapGesture().onEnded { acts.uncover(row.id) }, including: isCovered ? .all : .subviews)
        .environment(\.takesTaps, isCovered)
        .environment(\.goToQuoted, isCovered ? nil : { acts.goToQuoted($0, row.id) })
        // The one way out for every link of the row.
        .environment(
            \.openURL,
            OpenURLAction { link in
                acts.open(link)
                return .handled
            }
        )
    }

    /// It has a spoiler that nobody has opened.
    private var isCovered: Bool { face.spoken.actions.contains { $0.kind == .uncover } }

    /// Only a message that did not go out asks: the others are not drawn anew with the answer.
    private var isRetrying: Bool { face.failed != nil && acts.isRetrying(row.id) }

    func act(_ kind: RowAction.Kind) {
        switch kind {
        case .open(let link): acts.open(link)
        case .goToQuoted(let id): acts.goToQuoted(id, row.id)
        case .show: acts.show(row.id)
        case .uncover: acts.uncover(row.id)
        case .failed(let kind): acts.act(kind, on: row)
        case .quote, .copy, .selectText: break
        }
    }

    @ViewBuilder private var message: some View {
        let header = face.parts.lazy.compactMap { part -> RowHeader? in
            if case .header(let header) = part { return header } else { return nil }
        }.first
        if textSize.isAccessibilitySize {
            // Beside the avatar large words would have no room: only the name stands there.
            VStack(alignment: .leading, spacing: 4) { parts(face.parts[...], avatar: true) }
        } else {
            HStack(alignment: .top, spacing: 12) {
                if let header {
                    AuthorAvatar(author: header.author, isPending: row.isPending).comesAtOnce()
                } else {
                    Color.clear.frame(width: AuthorAvatar.side, height: 1).comesAtOnce()
                }
                VStack(alignment: .leading, spacing: 4) { parts(face.parts[...]) }.whole()
            }
        }
    }

    private func parts(_ parts: ArraySlice<RowPart>, avatar: Bool = false) -> some View {
        ForEach(parts.indices, id: \.self) { index in
            if avatar, case .header(let header) = parts[index] {
                HStack(alignment: .top, spacing: 12) {
                    AuthorAvatar(author: header.author, isPending: row.isPending)
                    part(parts[index]).whole()
                }
            } else {
                part(parts[index])
            }
        }
        // A part that comes later: "Retry" under a message that was on its way, reactions, a preview.
        .comesAtOnce()
    }

    @ViewBuilder private func part(_ part: RowPart) -> some View {
        if case .failed(let line) = part {
            FailedParts(line: line, id: row.id, isRetrying: isRetrying) { acts.act($0, on: row) }
        } else {
            PartView(part: part, show: { acts.show(row.id) })
        }
    }
}

private struct AuthorAvatar: View, Unprinted {
    let author: RowAuthor
    let isPending: Bool

    static let side: CGFloat = 36

    var body: some View {
        Avatar(name: author.name, kind: .direct, address: author.avatarUrl ?? "", side: Self.side)
            .opacity(isPending ? 0.55 : 1)
    }
}
