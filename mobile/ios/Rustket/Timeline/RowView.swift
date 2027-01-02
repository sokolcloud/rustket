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
    @State private var author = AuthorPlaces()

    #if DEBUG
        /// For a test: which message is drawn, or its reactions.
        static var heard: ((String) -> Void)?
    #endif

    var body: some View {
        #if DEBUG
            let _ = Self.heard?(row.id)
        #endif
        let _ = pictures.keep(face.emoji, inLargestText: textSize.isAccessibilitySize)
        let shown = pictures.shown(
            face.pictures, from: source?.loader, server: source?.server ?? "", scale: scale)
        let spoken = face.spoken(isRetrying: isRetrying).with(
            shown, of: face.pictures, files: face.choices.files, texts)
        let actions = spoken.actions
        drawn
            .onAppear { pictures.comesBack() }
            .onDisappear { pictures.leave() }
            .contentShape(.accessibility, .rect)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: spoken.label))
            .modifier(RowState(state: state, files: files, choices: face.choices.files))
            // Without it a double tap would be a finger's tap in the middle of the row, on whatever quote or link is
            // there.
            .accessibilityAction { if let shows = spoken.shows { act(shows) } }
            // The action brings it, and most rows do nothing.
            .accessibilityRemoveTraits(.isButton)
            .modifier(RowActions(actions: actions, files: files, act: act))
            .accessibilityIdentifier("row.\(row.id)")
            // Beside the row and not in it: only so its bar can be moved by ear.
            .overlayPreferenceValue(SoundPlaces.self) { SoundEars(places: $0, files: files) }
    }

    private var files: RowFiles { RowFiles(message: row.id, acts: acts) }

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
                    .padding(.top, top)
                    .padding(.bottom, air)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .comesAtOnce()
        // One letter can carry hundreds of marks and would be drawn over the rows around it: they get what is empty
        // in those.
        .clipShape(Rectangle().inset(by: -air))
        // In the middle: with or without a name the locked messages stand as far from each other.
        .frame(minHeight: whole != nil ? 44 : nil, alignment: whole == .unlock ? .center : .top)
        .contentShape(.rect)
        // A link in the row comes first.
        .gesture(TapGesture().onEnded { if let whole { act(whole) } }, including: whole != nil ? .all : .subviews)
        .environment(\.messagePictures, pictures)
        // A tap on a covered row shows what is covered.
        .environment(\.triesPictures, !isCovered)
        .environment(\.rowFiles, files)
        .environment(\.goToQuoted, isCovered ? nil : { acts.goToQuoted($0, row.id) })
        // The one way out for every link of the row.
        .environment(
            \.openURL,
            OpenURLAction { link in
                if let name = PersonLink.person(link) {
                    acts.person(.named(name), row.id)
                } else {
                    acts.open(link)
                }
                return .handled
            }
        )
    }

    private var header: RowHeader? {
        face.parts.lazy.compactMap { if case .header(let header) = $0 { header } else { nil } }.first
    }

    /// Of the author where picture and name stand; nil: a tap there opens nothing.
    private var card: String? { header?.author.id }

    private func tapped(_ place: CGPoint) {
        if card != nil, author.has(place, withPicture: textSize.isAccessibilitySize) {
            asksForAuthor()
        } else if let whole {
            act(whole)
        }
    }

    private func asksForAuthor() { if let card { acts.person(.author(card), row.id) } }

    /// It has a spoiler that nobody has opened.
    private var isCovered: Bool { face.spoken.actions.contains { $0.kind == .uncover } }

    /// What a tap anywhere on the row does; nil: nothing.
    private var whole: RowAction.Kind? {
        isCovered ? .uncover : face.spoken.actions.contains { $0.kind == .unlock } ? .unlock : nil
    }

    /// Only a message that did not go out asks: the others are not drawn anew with the answer.
    private var isRetrying: Bool { face.failed != nil && acts.isRetrying(row.id) }

    func act(_ kind: RowAction.Kind) {
        switch kind {
        case .open(let link): acts.open(link)
        case .goToQuoted(let id): acts.goToQuoted(id, row.id)
        case .openThread: acts.openThread(row.id, row.atMs)
        case .show: acts.show(row.id)
        case .uncover: acts.uncover(row.id)
        case .unlock: acts.unlockRow(row.id)
        case .failed(let kind): acts.act(kind, on: row)
        case .openPicture(let number): acts.openPicture(FilePlace(message: row.id, number: number))
        case .openFile(let file): acts.tapFile(FilePlace(message: row.id, number: file.number))
        case .shareFile(let number): acts.shareFile(FilePlace(message: row.id, number: number))
        case .loadPictures: pictures.again()
        case .quote: acts.choose(.quote, row.id, atMs: row.atMs)
        case .copy: acts.choose(.copyText, row.id, atMs: row.atMs)
        case .selectText: acts.choose(.selectText, row.id, atMs: row.atMs)
        case .more: acts.more(row.id, row.atMs, nil)
        case .author(let id): acts.person(.author(id), row.id)
        case .person(let name): acts.person(.named(name), row.id)
        }
    }

    /// Over a reply its thread, so that picture and name stand beside each other as in every message.
    private var message: some View {
        VStack(alignment: .leading, spacing: 0) {
            if case .inThread(let text)? = face.parts.first {
                wayToThread("inThread", room: .overReply(top: top)) { InThreadParts(text: text) }
                    .padding(.leading, textSize.isAccessibilitySize ? 0 : AuthorAvatar.side + Self.besideAvatar)
                written(face.parts.dropFirst(), below: 0)
            } else {
                written(face.parts[...], below: top)
            }
        }
    }

    private static let besideAvatar: CGFloat = 12

    /// What the row leaves empty at its top.
    private var top: CGFloat { startsGroup ? 8 + air : air }

    /// `below`: so far above the first line a finger still finds the author.
    @ViewBuilder private func written(_ parts: ArraySlice<RowPart>, below: CGFloat) -> some View {
        let header = header
        if textSize.isAccessibilitySize {
            // Beside the avatar large words would have no room: only the name stands there.
            lines(parts, below: below, avatar: true)
                // Without a name nothing is free but the margin.
                .frame(maxWidth: .infinity, alignment: .leading)
                .overlay(alignment: .topTrailing) {
                    if header == nil { ring(side: 12, isFramed: false).offset(x: 12, y: 4) }
                }
        } else {
            HStack(alignment: .top, spacing: Self.besideAvatar) {
                if let header {
                    let more = AuthorPlaces.more(around: AuthorAvatar.side)
                    avatar(header.author)
                        .padding(more)
                        .contentShape(.rect)
                        .gesture(TapGesture().onEnded(asksForAuthor), including: card != nil ? .all : .subviews)
                        .padding(-more)
                        .comesAtOnce()
                } else {
                    Color.clear.frame(width: AuthorAvatar.side, height: 1)
                        .overlay(alignment: .top) { ring(side: 16, isFramed: false).offset(y: 3) }
                        .comesAtOnce()
                }
                lines(parts, below: below).whole()
            }
        }
    }

    /// A finger needs more height than the author's name has, and finds it over the first words of the text. Links and
    /// buttons come first.
    private func lines(_ parts: ArraySlice<RowPart>, below top: CGFloat, avatar: Bool = false) -> some View {
        let side = AuthorPlaces.beside
        return VStack(alignment: .leading, spacing: WayRoom.between) { self.parts(parts, avatar: avatar) }
            .padding(.horizontal, side)
            .padding(.top, top)
            .contentShape(.rect)
            .gesture(
                SpatialTapGesture().onEnded { tapped($0.location) }, including: card != nil ? .all : .subviews
            )
            .coordinateSpace(.named(AuthorPlaces.space))
            .padding(.horizontal, -side)
            .padding(.top, -top)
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
                    self.avatar(header.author).place { [places = author] in places.picture = $0 }
                    part(parts[index]).whole()
                }
            } else if case .reactions(let reactions) = parts[index] {
                // Room for the finger: at the row's ends all of it, else what the parts' distance leaves.
                self.reactions(reactions)
                    .padding(.top, index == parts.startIndex ? ReactionsView.reach : 0)
                    .padding(
                        .bottom,
                        index == parts.endIndex - 1 ? ReactionsView.reach : ReactionsView.reach - WayRoom.between)
            } else if case .thread(let line) = parts[index] {
                let room = WayRoom.underMessage(
                    after: index == parts.startIndex ? nil : parts[index - 1], takesTap: whole != nil,
                    isLast: index == parts.endIndex - 1)
                wayToThread("thread", room: room) { ThreadParts(line: line) }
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

    /// The whole line is the button, and it reaches into the room that its neighbours leave.
    private func wayToThread(_ name: String, room: WayRoom, @ViewBuilder words: () -> some View) -> some View {
        Button {
            act(.openThread)
        } label: {
            words()
                .padding(.top, room.top)
                .padding(.bottom, room.bottom)
                .frame(maxWidth: .infinity, minHeight: WayRoom.finger - room.above - room.below, alignment: .leading)
                .padding(.top, room.above)
                .padding(.bottom, room.below)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .padding(.top, -room.above)
        .padding(.bottom, -room.below)
        .accessibilityIdentifier("row.\(row.id).\(name)")
    }

    @ViewBuilder private func part(_ part: RowPart) -> some View {
        switch part {
        case .header(let header):
            HeaderParts(header: header, id: row.id, places: author)
        case .failed(let line):
            FailedParts(line: line, id: row.id, isRetrying: isRetrying) { acts.act($0, on: row) }
        default:
            PartView(part: part, show: { acts.show(row.id) })
        }
    }
}

/// The room of a line that leads to a thread. A finger needs 44 points; so much height the line would take from the
/// layout only where another place to tap is right beside it.
struct WayRoom: Equatable {
    static let finger: CGFloat = 44
    /// Between two parts of a message.
    static let between: CGFloat = 4
    /// Empty above and below its words as far as the eye sees, the next message's top included.
    private static let gap: CGFloat = 14
    /// So far it lies over words that nobody can tap. The author's name, which a finger finds over the first words,
    /// leaves that much of a single line.
    private static let overWords: CGFloat = 8

    /// So far a finger finds it beyond its place in the layout.
    var above: CGFloat
    var below: CGFloat
    /// Empty beside its words, in the layout.
    var top: CGFloat
    var bottom: CGFloat

    /// Over a reply, `top` below the row's edge. The author's name follows, or the words.
    static func overReply(top: CGFloat) -> WayRoom {
        // The row before ends with the air that a group's follower begins with.
        WayRoom(above: top, below: 0, top: max(0, gap - 2 - top), bottom: gap)
    }

    /// Under a message, at the end of its row or not. `after`: the part above it. `takesTap`: all of the message is one
    /// place to tap, as it is where its words are covered or locked.
    static func underMessage(after: RowPart?, takesTap: Bool, isLast: Bool) -> WayRoom {
        let above: CGFloat =
            switch after {
            // They reach down to it, and the first line has nothing above.
            case .reactions?, nil: 0
            case _ where takesTap: between
            case .text(let text)? where !text.blocks.contains(where: { $0.runs.contains { $0.tap != nil } }):
                between + overWords
            case .placeholder?, .note?, .warning?, .marks?: between + overWords
            default: between
            }
        // Below the last line of the message no finger is asked for.
        return WayRoom(above: above, below: isLast ? 0 : between, top: gap - between, bottom: 2)
    }
}

/// Where the author's name stands among the lines of the row, and the picture where it is beside the name alone. No
/// view reads it: nothing is drawn anew with it.
@MainActor
final class AuthorPlaces {
    nonisolated static let space = "row"
    /// As high and as wide as a finger needs.
    private static let finger: CGFloat = 44
    /// Half of what is between the two.
    static let beside: CGFloat = 6

    var picture: CGRect?
    var name: CGRect?

    static func more(around side: CGFloat) -> CGFloat { max(0, (finger - side) / 2) }

    /// The row begins at 0: nothing reaches into the one above. Without `withPicture` the picture stands elsewhere, and
    /// `picture` is where it was at a larger text size.
    func has(_ place: CGPoint, withPicture: Bool) -> Bool {
        [withPicture ? picture : nil, name].contains { one in
            guard let one else { return false }
            let area = one.insetBy(dx: -Self.beside, dy: min(0, (one.height - Self.finger) / 2))
            let top = max(0, area.minY)
            return (area.minX...area.minX + max(Self.finger, area.width)).contains(place.x)
                && (top...top + area.height).contains(place.y)
        }
    }
}

extension View {
    /// Tells where it stands in its row.
    func place(_ told: @escaping (CGRect) -> Void) -> some View {
        onGeometryChange(for: CGRect.self) {
            $0.frame(in: .named(AuthorPlaces.space))
        } action: {
            told($0)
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

/// What is under way of the message and its files, for the ear. The row is not drawn anew with it.
private struct RowState: ViewModifier {
    let state: MessageState?
    let files: RowFiles
    let choices: [FileChoice]

    @Environment(\.texts) private var texts

    func body(content: Content) -> some View {
        content.accessibilityValue(Text(verbatim: words.joined(separator: ", ")))
    }

    private var words: [String] {
        (state?.isSlow == true ? [texts.resolve(L10n.mobile_details_busy)] : [])
            + choices.compactMap { files.words($0.file).map { texts.resolve($0.text) } }
    }
}

/// What VoiceOver offers. The name of what a tap on a file does goes with its state, and the row is not drawn anew.
private struct RowActions: ViewModifier {
    let actions: [RowAction]
    let files: RowFiles
    let act: (RowAction.Kind) -> Void

    @Environment(\.texts) private var texts

    func body(content: Content) -> some View {
        content.accessibilityActions {
            // SwiftUI hands them to VoiceOver from the last to the first (seen on iOS 27.3).
            ForEach(actions.indices.reversed(), id: \.self) { index in
                let action = now(actions[index])
                Button {
                    act(action.kind)
                } label: {
                    Text(verbatim: action.name)
                }
            }
        }
    }

    private func now(_ action: RowAction) -> RowAction {
        guard case .openFile(let choice) = action.kind else { return action }
        return action.now(
            files.state(of: choice.file), files.sound(choice.number), isPreparing: files.isPreparing(choice.number),
            in: texts)
    }
}
