import RustketKit
import SwiftUI

/// A message, drawn from its finished parts and one element to VoiceOver.
struct RowView: View, Unprinted {
    let row: RowValue
    let face: RowFace
    let startsGroup: Bool
    let acts: TimelineActs
    /// What is on its way of it. Only what reads this is drawn anew with it.
    var state: MessageState?

    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.texts) private var texts
    @Environment(\.pictures) private var source
    @Environment(\.displayScale) private var scale
    @State private var pictures = MessagePictures()
    /// Between two rows of a group there are two of it, one of each: what the marks above and below the letters of
    /// some scripts need.
    @ScaledMetric(relativeTo: .body) private var air: CGFloat = 2

    #if DEBUG
        /// For a test: which message is drawn, or its reactions.
        static var heard: ((String) -> Void)?
    #endif

    var body: some View {
        #if DEBUG
            let _ = Self.heard?(row.id)
        #endif
        let shown = pictures.shown(
            face.pictures, from: source?.loader, server: source?.server ?? "", scale: scale)
        let spoken = face.spoken(isRetrying: isRetrying).with(shown, of: face.pictures, texts)
        let actions = spoken.actions
        drawn
            .onAppear { pictures.comesBack() }
            .onDisappear { pictures.leave() }
            .contentShape(.accessibility, .rect)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: spoken.label))
            .modifier(BusyValue(state: state))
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
        .environment(\.messagePictures, pictures)
        // A tap on a covered row shows what is covered.
        .environment(\.triesPictures, !isCovered)
        .environment(\.openPicture, OpenPicture(message: row.id, acts: acts))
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
        case .openThread: acts.openThread(row.id, row.atMs)
        case .show: acts.show(row.id)
        case .uncover: acts.uncover(row.id)
        case .failed(let kind): acts.act(kind, on: row)
        case .openPicture(let number): acts.openPicture(FilePlace(message: row.id, number: number))
        case .loadPictures: pictures.again()
        case .quote: acts.choose(.quote, row.id, atMs: row.atMs)
        case .copy: acts.choose(.copyText, row.id, atMs: row.atMs)
        case .selectText: acts.choose(.selectText, row.id, atMs: row.atMs)
        case .more: acts.more(row.id, row.atMs, nil)
        // The views of the people come next.
        case .author: break
        }
    }

    @ViewBuilder private var message: some View {
        let header = face.parts.lazy.compactMap { part -> RowHeader? in
            if case .header(let header) = part { return header } else { return nil }
        }.first
        if textSize.isAccessibilitySize {
            // Beside the avatar large words would have no room: only the name stands there.
            VStack(alignment: .leading, spacing: 4) { parts(face.parts[...], avatar: true) }
                // Without a name nothing is free but the margin.
                .frame(maxWidth: .infinity, alignment: .leading)
                .overlay(alignment: .topTrailing) {
                    if header == nil { ring(side: 12, isFramed: false).offset(x: 12, y: 4) }
                }
        } else {
            HStack(alignment: .top, spacing: 12) {
                if let header {
                    avatar(header.author).comesAtOnce()
                } else {
                    Color.clear.frame(width: AuthorAvatar.side, height: 1)
                        .overlay(alignment: .top) { ring(side: 16, isFramed: false).offset(y: 3) }
                        .comesAtOnce()
                }
                VStack(alignment: .leading, spacing: 4) { parts(face.parts[...]) }.whole()
            }
        }
    }

    /// With the ring over its corner, clear of the letter.
    private func avatar(_ author: RowAuthor) -> some View {
        AuthorAvatar(author: author, isPending: row.isPending)
            .overlay(alignment: .bottomTrailing) { ring(side: 16, isFramed: true).offset(x: 5, y: 5) }
    }

    /// Where nothing stands, and it takes no room: no line moves for it.
    private func ring(side: CGFloat, isFramed: Bool) -> some View {
        BusyRing(state: state, id: row.id, side: side, isFramed: isFramed)
    }

    private func parts(_ parts: ArraySlice<RowPart>, avatar: Bool = false) -> some View {
        ForEach(parts.indices, id: \.self) { index in
            if avatar, case .header(let header) = parts[index] {
                HStack(alignment: .top, spacing: 12) {
                    self.avatar(header.author)
                    part(parts[index]).whole()
                }
            } else if case .reactions(let reactions) = parts[index] {
                // Room for the finger: at the row's ends all of it, else what the parts' distance leaves.
                self.reactions(reactions)
                    .padding(.top, index == parts.startIndex ? ReactionsView.reach : 0)
                    .padding(.bottom, index == parts.endIndex - 1 ? ReactionsView.reach : ReactionsView.reach - 4)
            } else {
                part(parts[index])
            }
        }
        // A part that comes later: "Retry" under a message that was on its way, reactions, a preview.
        .comesAtOnce()
    }

    private func reactions(_ reactions: RowReactions) -> some View {
        ReactionsView(reactions: reactions, id: row.id, state: state) {
            acts.chip($0, row.id)
        } showWho: {
            acts.showWho(row.id)
        }
    }

    /// The whole line is the button.
    private func wayToThread(_ name: String, @ViewBuilder words: () -> some View) -> some View {
        Button {
            act(.openThread)
        } label: {
            words()
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("row.\(row.id).\(name)")
    }

    @ViewBuilder private func part(_ part: RowPart) -> some View {
        switch part {
        case .failed(let line):
            FailedParts(line: line, id: row.id, isRetrying: isRetrying) { acts.act($0, on: row) }
        case .inThread(let text):
            wayToThread("inThread") { InThreadParts(text: text) }
        case .thread(let line):
            wayToThread("thread") { ThreadParts(line: line) }
        default:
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

/// A change of the message is on its way.
private struct BusyRing: View, Unprinted {
    let state: MessageState?
    let id: String
    let side: CGFloat
    /// It lies over a picture.
    let isFramed: Bool

    /// As the system draws it: it grows with the text, and its place does not.
    @State private var drawn: CGFloat = 20

    var body: some View {
        if state?.isSlow == true {
            ProgressView()
                .tint(Color(.secondaryText))
                .fixedSize()
                .onGeometryChange(for: CGFloat.self) {
                    $0.size.height
                } action: {
                    drawn = max($0, 1)
                }
                .scaleEffect((isFramed ? side - 2 : side) / drawn)
                .frame(width: side, height: side)
                .background { if isFramed { Circle().fill(Color(.systemBackground)) } }
                .accessibilityIdentifier("row.\(id).busy")
                .comesAtOnce()
        }
    }
}

private struct BusyValue: ViewModifier {
    let state: MessageState?

    @Environment(\.texts) private var texts

    func body(content: Content) -> some View {
        content.accessibilityValue(
            Text(verbatim: state?.isSlow == true ? texts.resolve(L10n.mobile_details_busy) : String()))
    }
}
