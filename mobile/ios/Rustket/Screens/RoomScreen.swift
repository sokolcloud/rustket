import RustketCore
import RustketKit
import SwiftUI

/// One room: its messages under a bar with its name.
struct RoomScreen: View, Unprinted {
    let app: AppModel
    let account: AccountModel
    let rid: String

    /// The app forgets the model as soon as the page begins to slide away.
    @State private var kept: RoomModel?

    var body: some View {
        // The next workspace may have a room of the same id.
        let model = (app.selectedAccount?.id == account.id ? app.room(rid) : nil) ?? kept
        ZStack {
            if let model {
                RoomPage(app: app, account: account, model: model)
                    .id(ObjectIdentifier(model))
            }
        }
        .onChange(of: model.map(ObjectIdentifier.init), initial: true) { kept = model }
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// Everything of one model.
struct RoomPage: View, Unprinted {
    let app: AppModel
    let account: AccountModel
    let model: RoomModel

    @Environment(\.texts) private var texts
    @Environment(\.avatars) private var avatars
    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.scenePhase) private var phase
    @Environment(\.openURL) private var openURL
    @Environment(LowerBars.self) private var lowerBars: LowerBars?
    @ScaledMetric(relativeTo: .body) private var row = LayoutRules.row
    @State private var acts = TimelineActs()
    @State private var opener = LinkOpener()
    /// Grows when the phone may say dates and times in another way.
    @State private var changes = 0
    @State private var stripHeight: CGFloat = 0
    @State private var barHeight: CGFloat = 0
    @State private var noteHeight: CGFloat = 0
    @State private var slotHeight: CGFloat = 0
    /// The line at the lower end. A value of its own: nothing of the screen's edge is in it.
    @State private var endHeight: CGFloat = 0
    @State private var newestHeight: CGFloat = 0

    /// What the rows are made with. Another one makes them all anew.
    private struct Look: Equatable {
        let language: TextLanguage
        let formats: RoomFormats
        let me: String?
        let day: Date
    }

    var body: some View {
        // The clock tells nobody: the return to the front draws the page anew as well.
        let _ = (changes, phase)
        let isLarge = textSize.isAccessibilitySize
        let formats = RoomFormats(texts.language, zone: RowClock.zone, phone: RowClock.region)
        let place = RoomArea(model)
        let note = place == .list ? EncryptionNote(model.header) : nil
        let reason = RoomEnd.reason(model.header)
        // At large text these two are the list's last line: they would leave it no room.
        let end =
            isLarge
            ? RoomEnd(note: note, reason: reason, hasLocked: model.hasLocked, isShort: true)
            : RoomEnd(reason: reason, hasLocked: model.hasLocked)
        let hasStrip = account.strip.isShown
        let below = isLarge ? 0 : endHeight
        // Nothing is read, and nothing can be marked, in a room that is only looked at.
        let bar = place == .list && model.header?.send != .notJoined ? model.reading.bar : nil
        // The first one is the last to go where there is little room.
        let optional = [
            hasStrip ? stripHeight : 0, bar == nil ? 0 : barHeight, note != nil && !isLarge ? noteHeight : 0,
            slotHeight,
        ]
        GeometryReader { area in
            let column = LayoutRules.roomColumn(total: area.size.height, bottom: below, optional: optional, row: row)
            let heights = zip(optional, column.shown).map { $1 ? $0 : 0 }
            let (top, bottom) = (heights[0] + heights[1] + heights[2], below + heights[3])
            let message = lowerBars?.message ?? 0
            ZStack {
                messages(
                    place, end: isLarge && !end.isEmpty ? end : nil, formats: formats, top: top,
                    bottom: bottom + message,
                    isShown: column.list > 0
                )
                // Read between the lines above them and those below, which lie over them on screen.
                .accessibilitySortPriority(2)
                // The short messages stand above the lines at the lower end.
                Color.clear
                    .hasLowerBar("\(account.id)/\(model.rid)")
                    .padding(.bottom, bottom)
                    .allowsHitTesting(false)
                if place == .list, let words = model.reading.toNewest {
                    NewestButton(words: words, count: model.reading.below) { [reading = model.reading] in
                        reading.goToNewest()
                    }
                    .padding(.vertical, 4)
                    // Neither over what stands above the messages nor over a short message.
                    .optionalLine(isShown: column.list - message >= newestHeight, height: $newestHeight)
                    .padding(.trailing, 12)
                    .padding(.bottom, bottom + message)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                    .accessibilitySortPriority(1)
                }
                VStack(spacing: 0) {
                    if hasStrip {
                        StripOverRooms(account: account, savedRows: model.savedRows)
                            .optionalLine(isShown: column.shown[0], height: $stripHeight)
                            .accessibilitySortPriority(5)
                    }
                    if let bar {
                        UnreadLine(bar: bar, isJumping: model.reading.isJumping) { [reading = model.reading] in
                            reading.jumpToFirstUnread()
                        } read: { [reading = model.reading] in
                            reading.markRead()
                        }
                        // Not before the list knows how much of it is covered.
                        .optionalLine(isShown: column.shown[1] && barHeight > 0, height: $barHeight)
                        .accessibilitySortPriority(4)
                    }
                    if let note, !isLarge {
                        EncryptionStrip(note: note)
                            .optionalLine(isShown: column.shown[2], height: $noteHeight)
                            .accessibilitySortPriority(3)
                    }
                    Spacer(minLength: 0)
                    VStack(spacing: 0) {
                        TypingSlot(sentence: model.phase == .open ? model.typing : nil)
                            .optionalLine(isShown: column.shown[3], height: $slotHeight)
                        if !isLarge {
                            RoomEndLine(end: end)
                                .overlay(alignment: .top) { Divider() }
                                .onGeometryChange(for: CGFloat.self) {
                                    $0.size.height
                                } action: {
                                    endHeight = $0
                                }
                        }
                    }
                    .background(Color(.systemBackground), ignoresSafeAreaEdges: [.bottom, .horizontal])
                }
            }
        }
        .barWithGround()
        .toolbar {
            ToolbarItem(placement: .principal) { RoomTitle(account: account, model: model) }
        }
        .navigationTitle(Text(verbatim: name))
        .onChange(of: model.failures) {
            if phase == .active, let sentence = model.lastFailure { Say.sentence(sentence, in: texts) }
        }
        .onChange(of: look(formats), initial: true) { _, look in draw(look) }
        .onChange(of: model.reading.said) { _, said in
            if let said { Say.sentence(said.text, in: texts) }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.significantTimeChangeNotification)) { _ in
            changes += 1
        }
        .onReceive(NotificationCenter.default.publisher(for: NSLocale.currentLocaleDidChangeNotification)) { _ in
            changes += 1
        }
        .onReceive(NotificationCenter.default.publisher(for: .NSSystemTimeZoneDidChange)) { _ in changes += 1 }
    }

    /// Nothing until it is known.
    private var name: String { RoomFacts(account, model)?.name ?? String() }

    @ViewBuilder
    private func messages(
        _ place: RoomArea, end: RoomEnd?, formats: RoomFormats, top: CGFloat, bottom: CGFloat, isShown: Bool
    ) -> some View {
        if place == .list {
            RoomTimeline(
                model: model, view: model.view,
                drawing: TimelineDrawing(texts: texts, formats: formats, avatars: avatars, acts: acts), end: end,
                top: top, bottom: bottom, isShown: isShown, target: model.reading.target,
                lit: model.reading.lit
            ) { [app, openURL, opener, weak model] link in
                // Not the page: the list keeps this, and the page's state keeps the list's acts.
                guard let model else { return }
                Task {
                    // Not when another tap came meanwhile, nor when the page has gone.
                    guard await app.follow(link: link.absoluteString, in: model) else { return }
                    opener.open(link, { openURL($0, completion: $1) }) {
                        app.messages.post(L10n.mobile_room_no_app_for_link)
                    }
                }
            } goToQuoted: { [app, weak model] quoted, message in
                guard let model else { return }
                Task { await app.follow(quote: quoted, of: message, in: model) }
            }
            .ignoresSafeArea()
        } else {
            WithoutMessages(end: end, top: top, bottom: bottom) { instead(place) }
                .background { if model.content == .empty { EmptyRoomWitness(reading: model.reading) } }
        }
    }

    @ViewBuilder
    private func instead(_ place: RoomArea) -> some View {
        switch place {
        case .failed(let sentence):
            VStack(spacing: 8) {
                ErrorLine(sentence: sentence)
                    .accessibilityIdentifier("timeline.state")
                TimelineButton(text: L10n.room_timeline_retry) { model.retry() }
                    .accessibilityIdentifier("timeline.retry")
            }
        case .closed(let sentence), .unreadable(let sentence):
            grey(sentence)
        case .locked(let note):
            EncryptionPanel(note: note)
        case .empty:
            grey(L10n.room_timeline_empty_title)
        case .loading, .list:
            VStack(spacing: 16) {
                ProgressView()
                    .controlSize(.large)
                    .accessibilityHidden(true)
                Text(verbatim: texts.resolve(L10n.room_timeline_loading))
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("room.opening")
        }
    }

    private func grey(_ sentence: LocalizedText) -> some View {
        Text(verbatim: texts.resolve(sentence))
            .foregroundStyle(Color(.secondaryText))
            .accessibilityIdentifier("timeline.state")
    }

    private func look(_ formats: RoomFormats) -> Look {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = RowClock.zone
        return Look(
            language: texts.language, formats: formats, me: account.state.me?.username ?? account.info.username,
            day: calendar.startOfDay(for: RowClock.now))
    }

    private func draw(_ look: Look) {
        let (texts, rows, me) = (texts, look.formats.rows, look.me)
        model.draw(
            in: TimelineSetting(zone: RowClock.zone, now: { RowClock.now }) {
                RowContext($0, formats: rows, texts: texts, me: me, now: RowClock.now)
            })
    }
}

extension View {
    /// Of a line that is there but may have no room now: its height is known all the same.
    fileprivate func optionalLine(isShown: Bool, height: Binding<CGFloat>) -> some View {
        whole()
            .onGeometryChange(for: CGFloat.self) {
                $0.size.height
            } action: {
                height.wrappedValue = $0
            }
            .frame(height: isShown ? nil : 0, alignment: .top)
            // VoiceOver does not meet it then either. A UI test still finds it in its tree, with a frame over the
            // messages, and would with `accessibilityHidden(true)` too; `accessibilityHidden(false)` would make an
            // element of a line without words.
            .opacity(isShown ? 1 : 0)
            .allowsHitTesting(isShown)
            .comesAtOnce()
    }
}

/// What the bar says of a room: its own header, before that the room list's row.
struct RoomFacts: Unprinted {
    let name: String
    let kind: KindIcon
    let marks: [RowMark]
    let presence: PresenceStatus?

    @MainActor
    init?(_ account: AccountModel, _ model: RoomModel) {
        var listed: RoomRow?
        if case .shown(let row) = account.rooms.place(model.rid) { listed = row }
        let look = listed.map { RowRules.look($0, presence: account.showsPresence) }
        marks = look?.marks ?? []
        if let header = model.header {
            name = header.name
            kind = RowRules.kind(header.kind)
            presence = account.showsPresence && header.kind == .direct ? header.dmStatus : nil
        } else if let listed, let look {
            name = listed.name
            kind = look.kind
            presence = look.presence
        } else {
            return nil
        }
    }
}

private struct RoomTitle: View {
    let account: AccountModel
    let model: RoomModel

    @Environment(\.texts) private var texts

    var body: some View {
        if let facts = RoomFacts(account, model) {
            let words =
                [RowRules.kindText(facts.kind)] + facts.marks.map(RowRules.markText)
                + [facts.presence.map(RowRules.presenceText)].compactMap { $0 }
            VStack(spacing: 0) {
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    Image(systemName: facts.kind.symbol)
                        .imageScale(.small)
                    Text(verbatim: facts.name)
                        .lineLimit(2)
                        .multilineTextAlignment(.center)
                    ForEach(facts.marks, id: \.self) { mark in
                        Image(systemName: mark.symbol)
                            .imageScale(.small)
                            .foregroundStyle(Color(.secondaryText))
                    }
                }
                .font(.headline)
                if let presence = facts.presence {
                    Text(verbatim: texts.resolve(RowRules.presenceText(presence)))
                        .font(.caption)
                        .foregroundStyle(Color(.secondaryText))
                        .whole()
                        .layoutPriority(1)
                }
            }
            // The bar does not grow: a long name gives way to the line below it.
            .frame(maxHeight: 44)
            .dynamicTypeSize(...DynamicTypeSize.xxLarge)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: facts.name))
            .accessibilityValue(Text(verbatim: words.map(texts.resolve).joined(separator: ", ")))
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier("room.title")
        }
    }
}
