import RustketCore
import RustketKit
import SwiftUI

/// What a tap in the timeline does.
@MainActor
final class TimelineActs {
    var loadOlder: () -> Void = {}
    /// Shows the message of an ignored or blocked author, by its id.
    var show: (String) -> Void = { _ in }
    /// Shows the spoilers of a message, by its id.
    var uncover: (String) -> Void = { _ in }
    var open: (URL) -> Void = { _ in }
    /// Goes to a quoted message; both by their ids: it, and the one that quotes it.
    var goToQuoted: (_ quoted: String, _ message: String) -> Void = { _, _ in }
    /// Opens the thread of a message; by its id and its time.
    var openThread: (String, Int64) -> Void = { _, _ in }
    /// Sends a message that failed once more, by its id.
    var retry: (String) -> Void = { _ in }
    /// Takes it away, by its id.
    var discard: (String) -> Void = { _ in }
    /// "Quote", "Copy text" and "Select text…" of a message, by its id and its time.
    var quote: (String, Int64) -> Void = { _, _ in }
    var copy: (String, Int64) -> Void = { _, _ in }
    var selectText: (String, Int64) -> Void = { _, _ in }
    /// Whatever else its menu offers.
    var does: (MenuEntry, String, Int64) -> Void = { _, _, _ in }
    /// One of the emoji in the menu, the sheet with all of them, and the menu as a sheet, with what the menu was opened
    /// with, if it was.
    var react: (QuickReaction, String, Int64) -> Void = { _, _, _ in }
    var pick: (String, Int64) -> Void = { _, _ in }
    var more: (String, Int64, MenuOpening?) -> Void = { _, _, _ in }
    /// The menu of a message is about to open: what it offers. Nil: there is no room any more.
    var offers: (String) -> MenuOpening? = { _ in nil }
    /// What is on its way of a message. Its row holds it.
    var state: (String) -> MessageState? = { _ in nil }
    /// A tap on one of its reactions, and on "+3" behind them.
    var chip: (ReactionChip, String) -> Void = { _, _ in }
    var showWho: (String) -> Void = { _ in }
    /// The same two of a message whose line has gone: whether it was deleted, or is only not loaded any more.
    var isDeleted: (String, Int64) -> Bool = { _, _ in true }
    /// Whether a ring stands in place of its buttons. Asked while a failed row is drawn, which is drawn anew with the
    /// answer.
    var isRetrying: (String) -> Bool = { _ in false }

    /// For a test.
    var now: () -> ContinuousClock.Instant = { .now }

    private var discarded: DiscardedLine?
    /// When "Discard" was taken last. The message before stands in that one's place then, with its "Discard" under a
    /// finger that taps once more.
    private var discardedAt: ContinuousClock.Instant?
    /// Those whose deletion was asked for on this page, until their lines have gone.
    private var deleted: [DiscardedLine] = []
    /// The line that VoiceOver was sent to last, when something over the list had closed.
    private var sent: (line: String, at: ContinuousClock.Instant)?
    /// A line that went while something lay over the list, and the one that VoiceOver goes to in its place.
    private var heir: (of: String, line: String)?
    /// When a button beside the lines was tapped last that moves them or goes from over them.
    private var movedAt: ContinuousClock.Instant?

    /// The lines have moved so a moment ago.
    var isResting: Bool { movedAt.map { now() - $0 < QuestionGate.delay } ?? false }

    /// Such a button was tapped: "Retry" or "Discard" may come under a finger that taps once more.
    func linesMove() { movedAt = now() }

    /// Of the menu of a message.
    func choose(_ entry: MenuEntry, _ id: String, atMs: Int64) {
        switch entry {
        case .quote: quote(id, atMs)
        case .copyText: copy(id, atMs)
        case .selectText: selectText(id, atMs)
        default: does(entry, id, atMs)
        }
    }

    func act(_ kind: FailedAction.Kind, on row: RowValue) {
        if isResting { return }
        switch kind {
        case .retry: retry(row.id)
        case .discard:
            let now = now()
            if let discardedAt, now - discardedAt < QuestionGate.delay { return }
            discardedAt = now
            discarded = DiscardedLine(row)
            discard(row.id)
        }
    }

    /// Where VoiceOver goes with these lines, since the message that it stood on was discarded.
    func stop(from old: [TimelineLine]?, to new: [TimelineLine]) -> String? {
        guard let next = discarded?.next(from: old ?? [], to: new), next != .notYet else { return nil }
        discarded = nil
        if case .line(let id) = next { return id } else { return nil }
    }

    // After a deletion

    /// The person has said yes to it.
    func deletes(_ id: String) { deleted.append(DiscardedLine(deleted: id)) }

    /// The list is about to take new lines: where VoiceOver goes with them, since a message goes that was deleted here.
    /// Only when it stands on that one still (`stands`). `isOver`: it is in something over the list. From there, and from
    /// the bar of the message's edit, it comes back to the line afterwards: `back`.
    func stop(
        from old: [TimelineLine]?, to new: [TimelineLine], isOver: Bool, stands: (String) -> Bool
    ) -> String? {
        var stop: String?
        deleted.removeAll { one in
            let next = one.next(from: old ?? [], to: new)
            if case .line(let line) = next {
                if !isOver, stands(one.line) || isOnItsWay(one.line) { stop = line } else { heir = (one.line, line) }
            }
            return next != .notYet
        }
        return stop
    }

    /// So long VoiceOver may need to arrive where it was sent.
    private func isOnItsWay(_ line: String) -> Bool {
        guard let sent, sent.line == line else { return false }
        return now() - sent.at < .seconds(1)
    }

    /// What lay over the list belonged to this line and has gone: where VoiceOver goes.
    func back(to line: String) -> String {
        let line = heir.flatMap { $0.of == line ? $0.line : nil } ?? line
        heir = nil
        sent = (line, now())
        return line
    }
}

/// What the lines of a timeline are drawn with. Another one draws them all anew.
struct TimelineDrawing: Equatable, Unprinted {
    let texts: Texts
    let formats: RoomFormats
    var avatars: AvatarSource?
    var pictures: PictureSource?
    let acts: TimelineActs

    static func == (one: Self, other: Self) -> Bool {
        one.texts.language == other.texts.language && one.formats == other.formats && one.avatars == other.avatars
            && one.pictures == other.pictures && one.acts === other.acts
    }
}

/// One line of a room's timeline. A cell shows one after another.
struct TimelineLineView: View, Unprinted {
    let line: TimelineLine
    let item: TimelineItem
    let drawing: TimelineDrawing

    var body: some View {
        kind.whole()
    }

    @ViewBuilder private var kind: some View {
        switch item {
        case .top(let state, let offersOlder):
            TopLine(state: state, offersOlder: offersOlder, load: drawing.acts.loadOlder)
        case .replies(let state, let offersOlder):
            TopLine(state: state, offersOlder: offersOlder, isThread: true, load: drawing.acts.loadOlder)
        case .parent(.loading):
            BusyLine(sentence: L10n.sidebar_thread_loading).frame(maxWidth: .infinity, minHeight: 60)
        case .parent(.failed(let sentence)):
            FailedTop(sentence: sentence, load: drawing.acts.loadOlder).frame(maxWidth: .infinity, minHeight: 60)
        case .day(let label):
            DayLine(text: label.text(long: drawing.formats.day))
                // "d:2026-12-21", with more behind it when the day comes back.
                .accessibilityIdentifier("day.\(line.id.dropFirst(2).prefix(10))")
        case .divider:
            DividerLine()
        case .message(let row):
            RowView(
                row: row,
                face: row.face(
                    startsGroup: line.startsGroup, showsAnyway: line.showsAnyway, showsSpoilers: line.opensSpoilers,
                    hasThreadText: line.hasThreadText),
                startsGroup: line.startsGroup, acts: drawing.acts, state: drawing.acts.state(row.id))
        }
    }
}

/// Above the oldest message. As high as a button at least, so that the ring appears where nothing stood.
private struct TopLine: View {
    let state: TopState
    let offersOlder: Bool
    var isThread = false
    let load: @MainActor () -> Void

    @Environment(\.texts) private var texts
    /// Its height stays while "Retry" loads: nothing moves then.
    @State private var failed: LocalizedText?

    var body: some View {
        VStack {
            switch state {
            case .loading:
                if let failed {
                    FailedTop(sentence: failed, load: load)
                        .hidden()
                        .overlay { loading }
                        .comesAtOnce()
                } else {
                    loading.comesAtOnce()
                }
            case .failed(let sentence):
                FailedTop(sentence: sentence, load: load).comesAtOnce()
            case .more:
                if offersOlder {
                    TimelineButton(text: L10n.mobile_room_load_older, act: load)
                        .accessibilityIdentifier("timeline.older")
                        .comesAtOnce()
                }
            case .start where isThread:
                Divider().comesAtOnce()
            case .start:
                VStack(spacing: 4) {
                    Text(verbatim: texts.resolve(L10n.room_timeline_start_of_conversation))
                    Text(verbatim: texts.resolve(L10n.mobile_room_only_reading)).font(.footnote)
                }
                .multilineTextAlignment(.center)
                .foregroundStyle(Color(.secondaryText))
                .comesAtOnce()
            }
        }
        .font(.subheadline)
        .padding(.horizontal, 24)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, minHeight: isThread && state == .start ? nil : 60)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("timeline.top")
        .onChange(of: state, initial: true) {
            switch state {
            case .failed(let sentence): failed = sentence
            case .loading: break
            case .more, .start: failed = nil
            }
        }
    }

    private var loading: some View { BusyLine(sentence: L10n.room_timeline_loading_older) }
}

private struct FailedTop: View {
    let sentence: LocalizedText
    let load: @MainActor () -> Void

    var body: some View {
        VStack(spacing: 0) {
            ErrorLine(sentence: sentence)
            TimelineButton(text: L10n.room_timeline_retry, act: load)
                .accessibilityIdentifier("timeline.retry")
        }
    }
}

/// A button among the lines, as large as a finger.
struct TimelineButton: View {
    let text: LocalizedText
    let act: @MainActor () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        Button(action: act) {
            Text(verbatim: texts.resolve(text))
                .fontWeight(.semibold)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.borderless)
    }
}

private struct DayLine: View {
    let text: LocalizedText

    @Environment(\.texts) private var texts

    var body: some View {
        Text(verbatim: texts.resolve(text))
            .font(.footnote.weight(.medium))
            .multilineTextAlignment(.center)
            .foregroundStyle(Color(.secondaryText))
            .padding(.horizontal, 12)
            .padding(.vertical, 4)
            .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 14))
            .padding(.horizontal, 24)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity)
            .accessibilityAddTraits(.isHeader)
    }
}

/// Above the first message that was unread.
private struct DividerLine: View {
    @Environment(\.texts) private var texts

    var body: some View {
        HStack(spacing: 8) {
            rule
            Text(verbatim: texts.resolve(L10n.room_timeline_unread))
                .font(.footnote.weight(.medium))
                .multilineTextAlignment(.center)
                .whole()
                .foregroundStyle(Color(.errorText))
                .layoutPriority(1)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("divider")
            rule
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity)
    }

    private var rule: some View {
        Rectangle()
            .fill(Color(.errorText))
            .frame(minWidth: 12, maxWidth: .infinity, minHeight: 1, maxHeight: 1)
    }
}
