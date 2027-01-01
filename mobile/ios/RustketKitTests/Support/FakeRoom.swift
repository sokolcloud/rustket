import Foundation
import RustketCore

@testable import RustketKit

/// The replies of an account that the core has and that `recoverThread` looks for, by the threads they were written in,
/// whoever has a handle of these.
final class FakeOutbox: @unchecked Sendable {
    struct Reply {
        let id: String
        let text: String
        let thread: Chat
        var delivery: Delivery
    }

    private let lock = NSLock()
    private var all: [Reply] = []
    private var taken: [String] = []
    private var threadDrafts: [Chat: String] = [:]

    func add(_ id: String, _ text: String, in thread: Chat, _ delivery: Delivery) {
        lock.withLock { all.append(Reply(id: id, text: text, thread: thread, delivery: delivery)) }
    }

    /// What became of them, by any row.
    func saw(_ rows: [MessageRow]) {
        lock.withLock {
            for index in all.indices {
                if let row = rows.first(where: { $0.id == all[index].id }) { all[index].delivery = row.delivery }
            }
        }
    }

    func discard(_ id: String) { lock.withLock { all.removeAll { $0.id == id } } }

    func draft(_ text: String, in thread: Chat) { lock.withLock { threadDrafts[thread] = text } }

    /// As the core: the replies that failed, the oldest first, then the draft.
    func recover(_ thread: Chat, _ draft: String?) -> String? {
        lock.withLock {
            let failed = all.filter { if case .failed = $0.delivery { $0.thread == thread } else { false } }
            taken += failed.map(\.id)
            all.removeAll { reply in failed.contains { $0.id == reply.id } }
            let last = draft ?? threadDrafts[thread] ?? ""
            threadDrafts[thread] = nil
            let texts = (failed.map(\.text) + [last]).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            let text = texts.filter { !$0.isEmpty }.joined(separator: "\n")
            return text.isEmpty ? nil : text
        }
    }

    /// The rows of those that are not sent.
    func rows(in thread: Chat) -> [MessageRow] {
        lock.withLock {
            all.filter { $0.thread == thread && $0.delivery != .sent }.map {
                Records.message($0.id, body: RowRecords.plain($0.text), mine: true, delivery: $0.delivery)
            }
        }
    }

    /// The ids of the replies that were given back, in their order.
    var recovered: [String] { lock.withLock { taken } }

    /// What the core would name as kept.
    var kept: [CoreMessage] {
        lock.withLock {
            all.filter { $0.delivery != .sent }.map {
                let isFailed = if case .failed = $0.delivery { true } else { false }
                return CoreMessage(chat: $0.thread, id: $0.id, isOnDisk: true, isFailed: isFailed)
            }
        }
    }
}

/// An open room whose calls the test answers. As in the facade, `snapshot()` shows what was published last, and what
/// is published has the number of the viewing, which grows with each `setVisible(true)` and `renewViewing()`.
final class FakeRoom: RoomCalls, @unchecked Sendable {
    private let id: String
    private let thread: String?
    private let lock = NSLock()
    private let observer: any RoomObserver
    private let outbox: FakeOutbox
    private var recoverAnswer: (@Sendable (_ thread: String) async throws -> Void)?
    private var recoveredAnswer: (@Sendable () async throws -> Void)?
    private var askedDrafts: [String?] = []
    private var shown: TimelineSnapshot
    private var made: [String] = []
    private var isVisible = false
    private var told: [[String]] = [[]]
    private var olderAnswer: (@Sendable () async throws -> Bool)?
    private var left: [TimelineSnapshot] = []
    private var readAnswer: (@Sendable () async throws -> Void)?
    private var locateAnswer: (@Sendable (_ message: String) async throws -> MessagePlace)?
    private var goneAnswer: (@Sendable (_ thread: String) async throws -> Bool)?
    private var revealAnswer: (@Sendable (_ message: String) async throws -> Reveal)?
    private var sendAnswer: (@Sendable (_ text: String) async throws -> Void)?
    private var sentAnswer: (@Sendable () async -> Void)?
    private var retryAnswer: (@Sendable (_ id: String) async throws -> Void)?
    private var retriedAnswer: (@Sendable () async -> Void)?
    private var agreeAnswer: (@Sendable () async throws -> Void)?
    private var changeAnswer: (@Sendable (_ call: String) async throws -> Void)?
    private var actionsAnswer: (@Sendable (_ message: String) async throws -> [MessageAction])?
    private var whoAnswer: (@Sendable (_ message: String) async throws -> WhoReacted)?
    private var linkAnswer: (@Sendable (_ message: String) async throws -> String)?
    private var threadsAnswer: (@Sendable (_ list: FakeThreadList) async throws -> Void)?
    private var madeThreads: [FakeThreadList] = []
    let edits = FakeEdits()
    let people = FakePeople()
    private let held = HeldDetach()
    private var given: [String] = []
    private var givenIds: [String] = []
    private var quoted: [[String]] = []
    private var alsoGiven: [Bool] = []
    private var onlyGiven: [Bool] = []
    private var onlyRetried: [Bool] = []
    private var givenDrafts: [String] = []
    private var most = 5000
    private var quoteAnswer: (@Sendable (_ quoted: String) async throws -> LinkTarget?)?
    private var rows: [UploadRow] = []
    private var givenFiles: [(file: FileToSend, options: FileOptions)] = []
    private var fileAnswer: (@Sendable (_ file: FileToSend) async throws -> Void)?
    private var fileSentAnswer: (@Sendable () async -> Void)?
    private var uploadAnswer: (@Sendable (_ call: String) async throws -> Void)?
    private var isRetryLost = false

    init(
        _ rid: String, thread: String? = nil, outbox: FakeOutbox = FakeOutbox(), observer: any RoomObserver
    ) {
        id = rid
        self.outbox = outbox
        self.thread = thread
        self.observer = observer
        shown = Records.timeline(
            rid: rid, loading: true, loaded: false, thread: thread.map { Records.thread($0, waiting: true) })
    }

    /// "older", "visible", "hidden", "renewed", "shown <id>", "markRead", "locate <id>", "gone <thread>", "reveal <id>",
    /// "quote <id>", "send", "retry <id>", "discard <id>", "agree", "actions <id>", "who <id>", "link <id>",
    /// "react <key> <id>", "unreact <key> <id>", "pin <id>", "unpin <id>", "star <id>", "unstar <id>", "delete <id>",
    /// "sendFile <name>", "cancelUpload <id>", "retryUpload <id>", "discardUpload <id>",
    /// "unread <id>", "follow <id>", "unfollow <id>", "source <id>", "edit <id>", "recover <thread>", "detach", in order. What the core
    /// would drop is "late <id>".
    var calls: [String] { lock.withLock { made } }

    var isShown: Bool { lock.withLock { isVisible } }

    var viewing: UInt64 { lock.withLock { UInt64(told.count) } }

    /// What the core was told of in each viewing.
    var viewings: [[String]] { lock.withLock { told } }

    /// What was told so far counts no more. With the next timeline.
    func beginViewing() { lock.withLock { told.append([]) } }

    func count(_ call: String) -> Int { calls.filter { $0 == call }.count }

    /// Without an answer a page moves nothing.
    func onOlder(_ answer: @escaping @Sendable () async throws -> Bool) { lock.withLock { olderAnswer = answer } }

    /// The next of these comes with each call, once the gate is open.
    func onOlder(_ pages: [TimelineSnapshot], at gate: Gate) {
        lock.withLock { left = pages }
        onOlder { [weak self] in
            await gate.pass()
            guard let self, let next = takeOlder() else { return false }
            try publish(next)
            return true
        }
    }

    private func takeOlder() -> TimelineSnapshot? { lock.withLock { left.isEmpty ? nil : left.removeFirst() } }

    /// Without an answer the room is marked at once.
    func onRead(_ answer: @escaping @Sendable () async throws -> Void) { lock.withLock { readAnswer = answer } }

    /// Without an answer every message is there, at the beginning of time.
    func onLocate(_ answer: @escaping @Sendable (_ message: String) async throws -> MessagePlace) {
        lock.withLock { locateAnswer = answer }
    }

    /// Without an answer every thread is there.
    func onGone(_ answer: @escaping @Sendable (_ thread: String) async throws -> Bool) {
        lock.withLock { goneAnswer = answer }
    }

    /// The server has none of the messages it is asked for.
    func lacksAll() {
        onLocate { _ in throw FfiError.Refused(refusal: .messageGone) }
        onGone { _ in true }
    }

    /// Without an answer the message is shown.
    func onReveal(_ answer: @escaping @Sendable (_ message: String) async throws -> Reveal) {
        lock.withLock { revealAnswer = answer }
    }

    /// Without an answer a quote is of this room.
    func onQuote(_ answer: @escaping @Sendable (_ quoted: String) async throws -> LinkTarget?) {
        lock.withLock { quoteAnswer = answer }
    }

    /// What `snapshot()` shows, without the observer. A thread's says of which it is.
    func set(_ timeline: TimelineSnapshot) {
        lock.withLock {
            shown = Records.numbered(timeline, UInt64(told.count), thread: thread.map { Records.thread($0) })
        }
        outbox.saw(timeline.rows)
    }

    /// As the facade: after `detach()` nobody is told.
    func publish(_ timeline: TimelineSnapshot) throws {
        set(timeline)
        if count("detach") == 0 { try observer.onTimeline(timeline: snapshot()) }
    }

    /// One that was on its way when `snapshot()` had something newer already.
    func deliver(late timeline: TimelineSnapshot) throws {
        try observer.onTimeline(timeline: Records.numbered(timeline, viewing))
    }

    func end(_ reason: RoomClosedReason) throws {
        if count("detach") == 0 { try observer.onClosed(reason: reason) }
    }

    /// The texts of the sends, also of those that were refused.
    var texts: [String] { lock.withLock { given } }

    /// The ids that they were to have.
    var ids: [String] { lock.withLock { givenIds } }

    /// What each of them quoted.
    var quotes: [[String]] { lock.withLock { quoted } }

    /// Whether each of them was for the room too.
    var alsoToRoom: [Bool] { lock.withLock { alsoGiven } }
    /// Of each message, and of each retry: whether it may go out encrypted only.
    var onlyEncrypted: [Bool] { lock.withLock { onlyGiven } }
    var onlyEncryptedRetries: [Bool] { lock.withLock { onlyRetried } }

    /// The longest message in UTF-16 units.
    func limit(_ units: Int) { lock.withLock { most = units } }

    /// Runs with each send before the fake looks at it, and can throw in its place.
    func onSend(_ answer: @escaping @Sendable (_ text: String) async throws -> Void) {
        lock.withLock { sendAnswer = answer }
    }

    /// Runs once a send has made its row, before the call returns.
    func onSent(_ answer: @escaping @Sendable () async -> Void) { lock.withLock { sentAnswer = answer } }

    /// As `onSend`, with each retry.
    func onRetry(_ answer: @escaping @Sendable (_ id: String) async throws -> Void) {
        lock.withLock { retryAnswer = answer }
    }

    /// As `onSent`, with each retry.
    func onRetried(_ answer: @escaping @Sendable () async -> Void) { lock.withLock { retriedAnswer = answer } }

    /// As `onSend`, with each yes to the question.
    func onAgree(_ answer: @escaping @Sendable () async throws -> Void) { lock.withLock { agreeAnswer = answer } }

    /// The end of a message that was on its way.
    func settle(_ id: String, _ delivery: Delivery = .sent, maybeSent: Bool = false) throws {
        let now = snapshot()
        let rows = now.rows.map { $0.id == id ? Self.row($0, delivery, maybeSent: maybeSent) : $0 }
        try publish(Records.changed(now, rows: rows))
    }

    private static func row(_ row: MessageRow, _ delivery: Delivery, maybeSent: Bool = false) -> MessageRow {
        Records.message(
            row.id, at: row.tsMs, revision: row.revision + 1, body: row.body, mine: row.author.isMe,
            delivery: delivery, maybeSent: maybeSent, tmid: row.tmid)
    }

    func rid() -> String { id }

    func tmid() -> String? { thread }

    func snapshot() -> TimelineSnapshot { lock.withLock { shown } }

    func loadOlder() async throws -> Bool {
        let answer = lock.withLock {
            made.append("older")
            return olderAnswer
        }
        return try await answer?() ?? true
    }

    func setVisible(_ visible: Bool) {
        let isNew = lock.withLock {
            made.append(visible ? "visible" : "hidden")
            defer { isVisible = visible }
            return visible && !isVisible
        }
        if isNew { answerViewing() }
    }

    func renewViewing() {
        let isSeen = lock.withLock {
            made.append("renewed")
            return isVisible
        }
        if isSeen { answerViewing() }
    }

    private func answerViewing() {
        beginViewing()
        try? publish(snapshot())
    }

    func messageShown(_ messageId: String, viewing: UInt64) {
        lock.withLock {
            let counts = isVisible && viewing == UInt64(told.count)
            made.append((counts ? "shown " : "late ") + messageId)
            if counts { told[told.count - 1].append(messageId) }
        }
    }

    func markRead(includeThreads: Bool) async throws {
        let answer = lock.withLock {
            made.append(includeThreads ? "markReadWithThreads" : "markRead")
            return readAnswer
        }
        try await answer?()
    }

    func locate(_ messageId: String) async throws -> MessagePlace {
        let answer = lock.withLock {
            made.append("locate \(messageId)")
            return locateAnswer
        }
        return try await answer?(messageId) ?? MessagePlace(threadId: nil, tsMs: 0)
    }

    func threadIsGone(_ thread: String) async throws -> Bool {
        let answer = lock.withLock {
            made.append("gone \(thread)")
            return goneAnswer
        }
        return try await answer?(thread) ?? false
    }

    func reveal(_ messageId: String, atMs: Int64) async throws -> Reveal {
        let answer = lock.withLock {
            made.append("reveal \(messageId)")
            return revealAnswer
        }
        return try await answer?(messageId) ?? .shown
    }

    func quoteTarget(_ messageId: String, quoted: String) async throws -> LinkTarget? {
        let answer = lock.withLock {
            made.append("quote \(quoted)")
            return quoteAnswer
        }
        return try await answer?(quoted)
    }

    /// Refuses what the core refuses, in its order, and then leaves no row.
    func send(
        _ text: String, quoting: [String], alsoToRoom: Bool, onlyEncrypted: Bool, id given: String?
    ) async throws -> String {
        let answer = lock.withLock {
            made.append("send")
            self.given.append(text)
            if let given { givenIds.append(given) }
            quoted.append(quoting)
            alsoGiven.append(alsoToRoom)
            onlyGiven.append(onlyEncrypted)
            return sendAnswer
        }
        try await answer?(text)
        let words = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        guard !words.isEmpty else { throw FfiError.InvalidArgument(reason: "no text") }
        let there = snapshot().rows.filter { $0.delivery == .sent && !$0.ephemeral && $0.isRich }.map(\.id)
        guard quoting.allSatisfy(there.contains) else { throw FfiError.InvalidArgument(reason: "no such message") }
        let command = words.dropFirst().prefix { !$0.isWhitespace }
        if words.hasPrefix("/"), !command.isEmpty, !command.contains("/") {
            throw FfiError.Refused(refusal: .commandNotSent)
        }
        try refuse(onlyEncrypted)
        let most = lock.withLock { self.most }
        guard words.utf16.count <= most else { throw FfiError.MessageTooLong(max: UInt32(most)) }
        let now = snapshot()
        let id = given ?? "own-\(texts.count)"
        let row = Records.message(id, body: RowRecords.plain(words), mine: true, delivery: .sending)
        if thread != nil { outbox.add(id, words, in: chat, .sending) }
        try publish(Records.changed(now, rows: now.rows + [row]))
        await lock.withLock { sentAnswer }?()
        return id
    }

    private func refuse(_ onlyEncrypted: Bool) throws {
        let header = snapshot().header
        switch header.send {
        case .allowed:
            guard onlyEncrypted, header.encryption.sending != .encrypted else { return }
            throw FfiError.Refused(refusal: .encryptionChanged)
        case .encryptionRequired, .askUnencrypted: throw FfiError.EncryptionRequired
        case .notJoined, .archived, .muted, .readOnly, .youBlocked, .blockedByPartner:
            throw FfiError.Refused(refusal: .roomNotWritable)
        }
    }

    func retrySend(_ id: String, onlyEncrypted: Bool) async throws {
        let answer = lock.withLock {
            onlyRetried.append(onlyEncrypted)
            made.append("retry \(id)")
            return retryAnswer
        }
        try await answer?(id)
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        switch snapshot().rows.first(where: { $0.id == id })?.delivery {
        case .sent?, nil: throw FfiError.InvalidArgument(reason: "not a message that failed")
        case .sending?: return
        case .failed?, .waiting?:
            try refuse(onlyEncrypted)
            try settle(id, .sending)
            await lock.withLock { retriedAnswer }?()
        }
    }

    /// Refused as in the core when the room does not ask this.
    func writeUnencrypted(_ why: UnencryptedReason) async throws {
        let answer = lock.withLock {
            made.append("agree")
            return agreeAnswer
        }
        try await answer?()
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        let now = snapshot()
        guard case .askUnencrypted(why, _) = now.header.send else {
            throw FfiError.Refused(refusal: .encryptionChanged)
        }
        try publish(Records.changed(now, header: Records.header(now.header.name, sending: .agreed)))
    }

    func discard(_ id: String) {
        lock.withLock { made.append("discard \(id)") }
        outbox.discard(id)
        let now = snapshot()
        let rows = now.rows.filter { $0.id != id || $0.delivery == .sent }
        if rows.count < now.rows.count { try? publish(Records.changed(now, rows: rows)) }
    }

    /// The drafts that the core was given, in order.
    var drafts: [String] { lock.withLock { givenDrafts } }

    func setDraft(_ text: String) {
        lock.withLock { givenDrafts.append(text) }
        if thread != nil { outbox.draft(text, in: chat) }
    }

    /// Runs with each `recoverThread` before the core looks at it, and can throw in its place.
    func onRecover(_ answer: (@Sendable (_ thread: String) async throws -> Void)?) {
        lock.withLock { recoverAnswer = answer }
    }

    /// Runs once the core has thrown its copies away, before the call returns.
    func onRecovered(_ answer: (@Sendable () async throws -> Void)?) { lock.withLock { recoveredAnswer = answer } }

    /// The drafts with which `recoverThread` was asked.
    var recoveries: [String?] { lock.withLock { askedDrafts } }

    func recoverThread(_ thread: String, draft: String?) async throws -> String? {
        let answer = lock.withLock {
            made.append("recover \(thread)")
            askedDrafts.append(draft)
            return recoverAnswer
        }
        try await answer?(thread)
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        let text = outbox.recover(Chat(rid: self.id, thread: thread), draft)
        try await lock.withLock { recoveredAnswer }?()
        return text
    }

    /// Without an answer the core lists nothing.
    func onActions(_ answer: @escaping @Sendable (_ message: String) async throws -> [MessageAction]) {
        lock.withLock { actionsAnswer = answer }
    }

    /// Without an answer nobody has reacted.
    func onWho(_ answer: @escaping @Sendable (_ message: String) async throws -> WhoReacted) {
        lock.withLock { whoAnswer = answer }
    }

    func onLink(_ answer: @escaping @Sendable (_ message: String) async throws -> String) {
        lock.withLock { linkAnswer = answer }
    }

    /// Runs with each change, as `calls` has it. Without an answer it is done.
    func onChange(_ answer: @escaping @Sendable (_ call: String) async throws -> Void) {
        lock.withLock { changeAnswer = answer }
    }

    func messageActions(_ messageId: String) async throws -> [MessageAction] {
        let answer = lock.withLock {
            made.append("actions \(messageId)")
            return actionsAnswer
        }
        return try await answer?(messageId) ?? []
    }

    func whoReacted(_ messageId: String) async throws -> WhoReacted {
        let answer = lock.withLock {
            made.append("who \(messageId)")
            return whoAnswer
        }
        return try await answer?(messageId) ?? WhoReacted(reactions: [], moreReactions: 0)
    }

    func messageLink(_ messageId: String) async throws -> String {
        let answer = lock.withLock {
            made.append("link \(messageId)")
            return linkAnswer
        }
        return try await answer?(messageId) ?? ""
    }

    func beginChange() { held.beginChange() }

    func endChange() { if held.endChange() { detached() } }

    /// As in the core nothing can be asked for after `detach`.
    private func change(_ call: String) async throws {
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        let answer = lock.withLock {
            made.append(call)
            return changeAnswer
        }
        try await answer?(call)
    }

    func followThread(_ messageId: String, follow: Bool) async throws {
        try await change("\(follow ? "follow" : "unfollow") \(messageId)")
    }

    /// The lists of threads that were given out, in the order of the answers.
    var threadLists: [FakeThreadList] { lock.withLock { madeThreads } }

    /// Runs with each list of threads that is asked for, before anybody has it, and can throw in its place.
    func onThreadList(_ answer: (@Sendable (_ list: FakeThreadList) async throws -> Void)?) {
        lock.withLock { threadsAnswer = answer }
    }

    func threadList(
        _ filter: ThreadFilter, words: String, observer: any ThreadListObserver
    ) async throws -> any ThreadListCalls {
        let answer = lock.withLock {
            made.append("threads \(filter)")
            return threadsAnswer
        }
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        let list = FakeThreadList(id, filter, words, observer: observer)
        try list.publish(list.next(isLoading: true))
        try await answer?(list)
        lock.withLock { madeThreads.append(list) }
        return list
    }

    func react(_ messageId: String, reaction: String, on: Bool) async throws {
        try await change("\(on ? "react" : "unreact") \(reaction) \(messageId)")
    }

    func pinMessage(_ messageId: String, pin: Bool) async throws {
        try await change("\(pin ? "pin" : "unpin") \(messageId)")
    }

    func starMessage(_ messageId: String, star: Bool) async throws {
        try await change("\(star ? "star" : "unstar") \(messageId)")
    }

    func deleteMessage(_ messageId: String) async throws { try await change("delete \(messageId)") }

    func markUnread(_ messageId: String) async throws { try await change("unread \(messageId)") }

    // Files

    /// What was asked to be sent, also what was refused.
    var files: [(file: FileToSend, options: FileOptions)] { lock.withLock { givenFiles } }

    /// Runs with each file before the fake looks at it, and can throw in its place.
    func onFile(_ answer: @escaping @Sendable (_ file: FileToSend) async throws -> Void) {
        lock.withLock { fileAnswer = answer }
    }

    /// Runs once a file has its row, before the call returns.
    func onFileSent(_ answer: @escaping @Sendable () async -> Void) { lock.withLock { fileSentAnswer = answer } }

    /// Runs with "cancelUpload <id>" and "retryUpload <id>" before anything is done, and can throw in its place.
    func onUpload(_ answer: @escaping @Sendable (_ call: String) async throws -> Void) {
        lock.withLock { uploadAnswer = answer }
    }

    /// A file that is tried again has failed once more before anybody sees it on its way.
    func retriesFail() { lock.withLock { isRetryLost = true } }

    /// The core has this list now, and tells of it.
    func publish(uploads: [UploadRow]) throws {
        lock.withLock { rows = uploads }
        if count("detach") == 0 { try observer.onUploads(uploads: uploads) }
    }

    /// One row is another way; nil: it is gone.
    func upload(_ id: String, _ state: UploadState?, sent: UInt64 = 0, asks: Bool = false, maybe: Bool = false) throws {
        let next = lock.withLock {
            rows = rows.compactMap { row -> UploadRow? in
                guard row.id == id else { return row }
                return state.map {
                    UploadRow(
                        id: id, name: row.name, size: row.size, sent: sent, state: $0, asks: asks, maybeSent: maybe)
                }
            }
            return rows
        }
        if count("detach") == 0 { try observer.onUploads(uploads: next) }
    }

    func uploads() -> [UploadRow] { lock.withLock { rows } }

    /// Refuses what the core refuses of the words, and then leaves no row.
    func sendFile(_ file: FileToSend, _ options: FileOptions) async throws -> String {
        let answer = lock.withLock {
            made.append("sendFile \(file.name)")
            givenFiles.append((file, options))
            return fileAnswer
        }
        try await answer?(file)
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        if let text = options.text {
            if text.hasPrefix("/") { throw FfiError.Refused(refusal: .commandNotSent) }
            let most = lock.withLock { self.most }
            guard text.utf16.count <= most else { throw FfiError.MessageTooLong(max: UInt32(most)) }
        }
        let id = "upload-\(files.count)"
        let row = UploadRow(
            id: id, name: file.name, size: 1000, sent: 0, state: .waiting, asks: false, maybeSent: false)
        try publish(uploads: uploads() + [row])
        await lock.withLock { fileSentAnswer }?()
        return id
    }

    func cancelUpload(_ id: String) async throws {
        try await uploadCall("cancelUpload \(id)")
        try upload(id, nil)
    }

    func retryUpload(_ id: String) async throws {
        try await uploadCall("retryUpload \(id)")
        guard let row = uploads().first(where: { $0.id == id }), row.isFailed else { return }
        try upload(id, lock.withLock { isRetryLost } ? row.state : .waiting)
    }

    private func uploadCall(_ call: String) async throws {
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        let answer = lock.withLock {
            made.append(call)
            return uploadAnswer
        }
        try await answer?(call)
    }

    /// Only one that has failed, as the core.
    func discardUpload(_ id: String) {
        lock.withLock { made.append("discardUpload \(id)") }
        if uploads().contains(where: { $0.id == id && $0.isFailed }) { try? upload(id, nil) }
    }

    func editSource(_ messageId: String) async throws -> String {
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        lock.withLock { made.append("source \(messageId)") }
        return try await edits.source(of: messageId)
    }

    func edit(_ messageId: String, text: String, base: String?) async throws {
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        lock.withLock { made.append("edit \(messageId)") }
        try await edits.save(messageId, text, base: base)
    }

    func memberAction(_ userId: String, username: String, _ action: MemberAction) async throws {
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        try await people.member(userId, username, action)
    }

    func reportMessage(_ messageId: String, _ description: String) async throws {
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        try await people.report(.reportMessage(messageId), description)
    }

    func reportAuthor(ofMessage messageId: String, _ description: String) async throws {
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        try await people.report(.reportAuthor(messageId), description)
    }

    func detach() { if held.detach() { detached() } }

    private func detached() { lock.withLock { made.append("detach") } }
}

extension MessageRow {
    fileprivate var isRich: Bool { if case .rich = body { true } else { false } }
}
