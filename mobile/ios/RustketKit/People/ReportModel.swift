import Observation
import RustketCore

/// The sheet of a report. Its text stands here and in the call that sends it, and nowhere else: it goes with the sheet.
@MainActor
@Observable
public final class ReportModel: Identifiable {
    public let number: Int
    public let title: LocalizedText
    public let body: LocalizedText
    public private(set) var text = ""
    /// A word is being composed in the field: `text` has it once it is done.
    public var isComposing = false
    /// The field takes nothing, and the person cannot close the sheet.
    public private(set) var isSending = false
    /// Of the last try.
    public private(set) var said: ReportLine?

    @ObservationIgnored private let about: ReportAbout
    @ObservationIgnored private let room: PersonRoom?
    @ObservationIgnored private let most: Int
    @ObservationIgnored private let onSent: @MainActor () -> Void
    @ObservationIgnored private let tell: People.Tell
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Nil once closed.
    @ObservationIgnored private var calls: PersonCalls?
    @ObservationIgnored private var say: (@MainActor (LocalizedText) -> Void)?

    /// `room`: also of whose message it is; `onSent`: the sheet may go.
    init(
        _ number: Int, _ about: ReportAbout, in room: PersonRoom?, calls: PersonCalls, most: Int = ReportRules.most,
        onSent: @escaping @MainActor () -> Void, tell: @escaping People.Tell,
        log: @escaping @Sendable (String) -> Void
    ) {
        self.number = number
        self.about = about
        self.room = room
        self.calls = calls
        self.most = most
        self.onSent = onSent
        self.tell = tell
        self.log = log
        title = ReportRules.title(about)
        body = ReportRules.body(about)
    }

    /// How many characters are left; nil: there are enough.
    public var left: Int? { ReportRules.left(text, most: most) }

    /// "Send" takes a tap.
    public var maySend: Bool { calls != nil && !isSending && (isComposing || isSendable) }

    private var isSendable: Bool { ReportRules.sendable(text, most: most) }

    /// Only "Cancel" may take away what somebody has typed, and nothing a report that is on its way.
    public var mayGo: Bool { !isSending && !isComposing && text.isEmpty }

    /// The field after an edit of the person. Where its cursor goes, in UTF-16 units, when not all of it fitted; nil: it
    /// stays. The field shows `text` afterwards.
    @discardableResult
    public func edit(_ new: String) -> Int? {
        guard calls != nil, !isSending else { return nil }
        let (next, cursor) = ReportRules.fitted(text, new, most: most)
        if !next.utf8.elementsEqual(text.utf8) { text = next }
        return cursor
    }

    /// Once for each tap, never again by itself.
    public func send() {
        guard maySend, isSendable, let calls else { return }
        isSending = true
        said = nil
        let (about, text, handle) = (about, text, room?.model?.calls)
        calls.ask(in: about.isOfRoom ? handle : nil) { account in
            switch about {
            case .person(let id, _): try await account.reportUser(id, text)
            case .message(let id):
                guard let handle else { throw FfiError.UnknownRoom }
                try await handle.reportMessage(id, text)
            case .author(let id, _):
                guard let handle else { throw FfiError.UnknownRoom }
                try await handle.reportAuthor(ofMessage: id, text)
            }
        } ended: { [self] end in
            if case .failure(let error) = end { return ended(error) }
            ended(nil)
        }
    }

    private func ended(_ error: (any Error)?) {
        if let error { log("report not sent: \(ErrorName.of(error))") }
        // It was, or "Send" had taken no tap.
        let end = ReportRules.end(about, error, sendable: true)
        isSending = false
        guard calls != nil else { return tell(end.later, room) }
        if end.closes {
            onSent()
            tell(end.later, room)
        } else {
            said = end.line
            say?(end.line.text)
        }
    }

    /// The sheet is on screen: `say` tells by ear why a report was not sent. That one was sent a message says, which is
    /// heard by itself.
    public func seen(_ say: @escaping @MainActor (LocalizedText) -> Void) { if calls != nil { self.say = say } }

    /// It is gone from the screen. A report that is on its way goes on, and its end is told.
    func close() {
        calls = nil
        text = ""
        isComposing = false
        said = nil
        say = nil
    }
}

extension ReportModel: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
