import RustketCore
import RustketKit
import SwiftUI

/// The threads of a room.
struct ThreadListScreen: View, Unprinted {
    let app: AppModel
    let account: AccountModel
    let rid: String

    /// The app forgets the model as soon as the page begins to slide away.
    @State private var kept: ThreadListModel?

    @Environment(\.texts) private var texts

    var body: some View {
        // The next workspace may have a room of the same id.
        let model = (app.selectedAccount?.id == account.id ? app.threads(of: rid) : nil) ?? kept
        ZStack {
            if let model {
                ThreadListPage(app: app, account: account, model: model)
                    .id(ObjectIdentifier(model))
            }
        }
        .onChange(of: model.map(ObjectIdentifier.init), initial: true) { kept = model }
        .navigationTitle(Text(verbatim: texts.resolve(L10n.room_header_threads)))
        .navigationBarTitleDisplayMode(.inline)
    }
}

private struct ThreadListPage: View, Unprinted {
    let app: AppModel
    let account: AccountModel
    let model: ThreadListModel

    @Environment(\.texts) private var texts
    @Environment(\.avatars) private var avatars
    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.scenePhase) private var phase
    @Environment(LowerBars.self) private var lowerBars: LowerBars?
    /// Grows when the phone may say dates and times in another way.
    @State private var changes = 0
    @State private var stripHeight: CGFloat = 0
    @State private var toldFailures = 0
    /// Of which list it was said that it loads.
    @State private var toldLoading = 0
    /// Of the page, with the keyboard and without.
    @State private var height: (free: CGFloat, whole: CGFloat) = (0, 0)

    var body: some View {
        // The clock tells nobody: the return to the front draws the page anew as well.
        let _ = (changes, phase)
        let formats = RoomFormats(texts.language, zone: RowClock.zone, phone: RowClock.region)
        let isLarge = textSize.isAccessibilitySize
        let hasStrip = account.strip.isShown
        // As over the rooms: at large text the strip is the list's first line.
        let below = (lowerBars?.message ?? 0) + max(0, height.whole - height.free)
        let strip = hasStrip && isLarge ? account.stripLines(in: texts.language) : nil
        ThreadCollection(
            strip: strip, filter: model.filter, block: model.block, rows: model.rows, footer: model.footer,
            number: model.number, listNumber: model.listNumber, covered: hasStrip && !isLarge ? stripHeight : 0,
            coveredBelow: below, texts: texts, avatars: avatars, model: model
        ) {
            // Else the thread that was opened just before would count as this one.
            guard isOnTop else { return false }
            app.openThread($0, from: model)
            return !isOnTop
        } reconnect: {
            account.retryConnection(in: texts)
        }
        .ignoresSafeArea()
        .background {
            Color.clear.onGeometryChange(for: CGFloat.self, of: \.size.height) { height.free = $0 }
        }
        .background {
            Color.clear.onGeometryChange(for: CGFloat.self, of: \.size.height) { height.whole = $0 }
                .ignoresSafeArea(.keyboard)
        }
        .overlay(alignment: .top) {
            if hasStrip, !isLarge {
                StripOverRooms(account: account)
                    .onGeometryChange(for: CGFloat.self) {
                        $0.size.height
                    } action: {
                        stripHeight = $0
                    }
            }
        }
        .barWithGround()
        .hasLowerBar("\(account.id)/\(model.rid)//threads")
        .onChange(of: RowsLook(texts, formats, account), initial: true) { _, look in
            model.draw(in: look.setting(texts))
        }
        .onOtherDates { changes += 1 }
        // What comes of a list while something covers it is not said later: a covered page hears of it at the return.
        .onChange(of: Ending(outcome: model.outcome, isSeen: isSeen)) { old, new in
            guard old.isSeen, new.isSeen, let outcome = new.outcome, outcome != old.outcome else { return }
            Say.sentence(outcome.text, in: texts)
        }
        .onChange(of: Failures(count: model.failures, isSeen: isSeen), initial: true) { _, now in tell(now) }
        // Of a short one nothing is said, nor of the next page of a list that is there.
        .task(id: Awaited(list: model.listNumber, isSeen: isSeen)) {
            guard isSeen, toldLoading != model.listNumber,
                (try? await RestClock.wait(RestClock.now() + .seconds(1))) != nil,
                model.footer == .loading, model.outcome?.id != model.listNumber
            else { return }
            toldLoading = model.listNumber
            Say.sentence(L10n.room_timeline_loading, in: texts)
        }
    }

    private struct Ending: Equatable, Unprinted {
        let outcome: SearchOutcome?
        let isSeen: Bool
    }

    private struct Awaited: Equatable {
        let list: Int
        let isSeen: Bool
    }

    private struct Failures: Equatable {
        let count: Int
        let isSeen: Bool
    }

    /// One that comes while nobody sees the page waits until somebody does, if it still stands there.
    private func tell(_ now: Failures) {
        guard now.isSeen, now.count != toldFailures else { return }
        toldFailures = now.count
        guard let why = model.footer.why else { return }
        Say.words([L10n.mobile_thread_list_failed, why].map(texts.resolve).joined(separator: " "), in: texts)
    }

    private var isOnTop: Bool {
        app.places.last == .threads(rid: model.rid) && app.threads(of: model.rid) === model
    }

    private var isSeen: Bool { phase == .active && isOnTop }
}

extension ThreadListFooter {
    /// Why it failed.
    var why: LocalizedText? {
        switch self {
        case .error(let why), .failed(let why): why
        case .none, .loading, .empty: nil
        }
    }
}
