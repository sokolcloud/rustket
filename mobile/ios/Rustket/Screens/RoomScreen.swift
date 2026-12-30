import RustketCore
import RustketKit
import SwiftUI

/// One room or thread: its messages under a bar with its name.
struct RoomScreen: View, Unprinted {
    let app: AppModel
    let account: AccountModel
    let chat: Chat

    /// The app forgets the model as soon as the page begins to slide away.
    @State private var kept: RoomModel?

    var body: some View {
        // The next workspace may have a room of the same id.
        let model = (app.selectedAccount?.id == account.id ? app.room(chat) : nil) ?? kept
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
    @Environment(\.pictures) private var pictures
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
    /// As the page tells it, after its layout.
    @State private var composer = ComposerPlace(height: 0, topFits: true)
    @State private var fieldEnd = FieldEnd()
    @State private var noteEar = NoteEar()
    @State private var told: Failures?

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
        let end = isLarge ? RoomEnd.of(model, note: note) : nil
        let hasStrip = account.strip.isShown
        // Nothing is read, and nothing can be marked, in a room that is only looked at.
        let bar = place == .list && model.header?.send != .notJoined ? model.reading.bar : nil
        // The first one is the last to go where there is little room.
        let optional = [
            hasStrip ? stripHeight : 0, bar == nil ? 0 : barHeight, note != nil && !isLarge ? noteHeight : 0,
        ]
        GeometryReader { area in
            let column = LayoutRules.roomColumn(
                total: area.size.height, bottom: composer.least, optional: optional, row: row)
            let shown = column.shown.map { $0 && composer.topFits }
            let top = zip(optional, column.shown).reduce(0) { $0 + ($1.1 ? $1.0 : 0) }
            let message = lowerBars?.message ?? 0
            ZStack {
                messages(place, end: end, formats: formats, isLarge: isLarge, top: top, bottom: message)
                    .ignoresSafeArea()
                    .accessibilitySortPriority(1)
                if place != .list {
                    // Over the page and never over the composer, whose touches it would take.
                    WithoutMessages(end: end, top: composer.topFits ? top : 0, bottom: message) { instead(place) }
                        .background { if model.content == .empty { EmptyRoomWitness(reading: model.reading) } }
                        .padding(.bottom, composer.height)
                        .accessibilitySortPriority(2)
                }
                // The short messages stand above the composer.
                Color.clear
                    .hasLowerBar("\(account.id)/\(model.rid)/\(model.chat.thread ?? String())")
                    .padding(.bottom, composer.height)
                    .allowsHitTesting(false)
                VStack(spacing: 0) {
                    if hasStrip {
                        StripOverRooms(account: account, savedRows: model.savedRows)
                            .optionalLine(isShown: shown[0], height: $stripHeight)
                            .accessibilitySortPriority(5)
                    }
                    if let bar {
                        UnreadLine(bar: bar, isJumping: model.reading.isJumping) { [acts, reading = model.reading] in
                            acts.linesMove()
                            reading.jumpToFirstUnread()
                        } read: { [acts, reading = model.reading] in
                            acts.linesMove()
                            reading.markRead()
                        }
                        // Not before the list knows how much of it is covered.
                        .optionalLine(isShown: shown[1] && barHeight > 0, height: $barHeight)
                        .accessibilitySortPriority(4)
                    }
                    if let note, !isLarge {
                        EncryptionStrip(note: note)
                            .optionalLine(isShown: shown[2], height: $noteHeight)
                            .accessibilitySortPriority(3)
                    }
                    Spacer(minLength: 0)
                }
            }
        }
        .barWithGround()
        .toolbar {
            ToolbarItem(placement: .principal) {
                if model.chat.thread == nil {
                    RoomTitle(account: account, model: model)
                } else if let thread = model.thread {
                    ThreadTitle(thread: thread)
                }
            }
            if let thread = model.chat.thread, model.bell != nil {
                ToolbarItem(placement: .topBarTrailing) {
                    ThreadBellButton(model: model, state: model.state(of: thread))
                }
            }
        }
        .navigationTitle(Text(verbatim: name))
        .onChange(of: Failures(model, isSeen: isSeen), initial: true) { old, new in
            tell(new, isLate: !old.isSeen)
        }
        .onChange(of: LowerEnd(model), initial: true) { _, end in tell(end) }
        .task(id: Untold(note: noteEar.untold, isSeen: isSeen)) {
            // Of two announcements at once one can be lost, and why the field goes may follow in a moment: on a slow
            // phone in a longer one.
            repeat {
                guard isSeen, noteEar.untold != nil, (try? await Task.sleep(for: .milliseconds(500))) != nil
                else { return }
            } while model.isHeaderBehind
            // The note may have gone in this very moment, or the reason has come.
            tell(LowerEnd(model))
            if let note = noteEar.tell() { Say.sentence(note, in: texts) }
        }
        .onChange(of: model.writing.said) { _, said in
            if let said { Say.words(said.words(texts), in: texts) }
        }
        .onChange(of: model.writing.composer.sent) {
            model.reading.sent()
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

    /// How many there were so far.
    private struct Failures: Equatable {
        let page: Int
        let composer: Int
        /// Of the edit.
        let edit: Int
        /// One that comes while nobody sees the page waits until somebody does.
        let isSeen: Bool

        @MainActor
        init(_ model: RoomModel, isSeen: Bool) {
            (page, composer, edit) = (model.failures, model.writing.composer.failures, model.writing.edit.failures)
            self.isSeen = isSeen
        }
    }

    /// What is told by ear of the place where one writes.
    private struct LowerEnd: Equatable, Unprinted {
        let line: ComposerLine
        let note: ComposerNote?
        let isBusy: Bool
        let isKeptNowhere: Bool

        @MainActor
        init(_ model: RoomModel) {
            (line, note) = (ComposerLine.of(model.header), model.composerNote)
            isBusy = model.writing.composer.state != .ready
            isKeptNowhere = model.writing.composer.isKeptNowhere
        }
    }

    /// A note that waits to be told waits for the page to be seen, too.
    private struct Untold: Equatable, Unprinted {
        let note: LocalizedText?
        let isSeen: Bool
    }

    /// `isLate`: the page was not seen until now, and what failed may be over.
    private func tell(_ now: Failures, isLate: Bool) {
        // Those from before the page are no news.
        let old = told ?? now
        guard now.isSeen || told == nil else { return }
        told = now
        let composer = model.writing.composer
        let page = now.page != old.page && (!isLate || model.isFailing) ? model.lastFailure : nil
        // Of two announcements at once one can be lost: of a page that a message waits for the message tells, and
        // another one is told with it.
        var why = now.composer != old.composer ? composer.error : nil
        // A message that comes back while an edit is open is told by a short message.
        if model.writing.edit.isOpen { why = now.isSeen ? model.untoldOfEdit() : nil }
        if let error = why, fieldEnd.tells(error) {
            guard let page, error != L10n.mobile_composer_quote_not_loaded else {
                return Say.sentence(error, in: texts)
            }
            return Say.words([page, error].map(texts.resolve).joined(separator: " "), in: texts)
        }
        guard let sentence = page else { return }
        guard composer.state == .loading else { return Say.sentence(sentence, in: texts) }
        Task { [texts] in
            // It hears of the page a turn later, or asks for it once more.
            try? await Task.sleep(for: .milliseconds(100))
            if composer.failures == now.composer { Say.sentence(sentence, in: texts) }
        }
    }

    private func hear(_ end: LowerEnd) {
        noteEar.next(end.note, isBusy: end.isBusy, isKeptNowhere: end.isKeptNowhere)
    }

    private func tell(_ end: LowerEnd) {
        hear(end)
        guard let reason = fieldEnd.next(end.line, isSeen: isSeen) else { return }
        if let note = noteEar.tell() {
            Say.words([reason, note].map(texts.resolve).joined(separator: " "), in: texts)
        } else {
            Say.sentence(reason, in: texts)
        }
    }

    /// The app forgets a room whose page slides away; one under another page it still has.
    private var isSeen: Bool {
        phase == .active && app.places.last == .chat(model.chat) && app.room(model.chat) === model
    }

    /// Nothing until it is known. The way back to this page has it.
    private var name: String {
        if model.chat.thread != nil { return (model.thread?.title).map(texts.resolve) ?? String() }
        return RoomFacts(account, model)?.name ?? String()
    }

    private func messages(
        _ place: RoomArea, end: RoomEnd?, formats: RoomFormats, isLarge: Bool, top: CGFloat, bottom: CGFloat
    ) -> some View {
        let list =
            place == .list
            ? RoomTimeline.List(view: model.view, end: end, target: model.reading.target, lit: model.reading.lit)
            : nil
        return RoomTimeline(
            model: model, list: list,
            drawing: TimelineDrawing(
                texts: texts, formats: formats, avatars: avatars, pictures: pictures, acts: acts),
            value: ComposerValue(model, isLarge: isLarge, hasList: list != nil, in: texts),
            tooLong: texts.resolve(L10n.room_composer_cannot_send_too_long), over: model.over?.number,
            top: top, bottom: bottom
        ) { [place = $composer] in
            place.wrappedValue = $0
        } say: { [texts] in
            Say.sentence($0, in: texts)
        } open: { [app, openURL, opener, weak model] link in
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
        } markUnread: { [app, chat = model.chat] in
            app.markUnread($0, in: chat)
        } openThread: { [app, weak model] message, atMs, toWrite in
            guard let model else { return }
            app.openThread(of: message, in: model, toWrite: toWrite, atMs: atMs)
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

/// What the bar says of a room: its own header, before that the room list's row. The marks but the key are always the
/// row's.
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
        marks = RowRules.marks(look?.marks ?? [], header: model.header)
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
