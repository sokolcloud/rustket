import Foundation
import Observation
import RustketCore

/// One file of the sheet.
public struct SheetFile: Identifiable, Equatable, Sendable, Unprinted {
    public enum State: Equatable, Sendable, Unprinted {
        /// The system brings it, or its place is being taken out. How much of that is done, 0 to 1; nil: not known.
        case preparing(Double?)
        case ready
        /// It cannot be sent; `why(in:)`.
        case failed
    }

    static let mostDrawn: UInt64 = 64 << 20

    public let id: Int
    /// As it goes to the server, or would have gone; nil: not known.
    public var name: String? { staged?.name ?? given }
    /// Of a file whose type is not known yet by where it comes from.
    public var symbol: FileSymbol {
        staged.map { FileTypes.symbol($0.type) } ?? (source == .photos || source == .camera ? .picture : .other)
    }
    public var size: UInt64? { staged?.size }
    /// As it is shown; nil: not known.
    public var sides: (width: Int, height: Int)? { staged?.sides.map { (Int($0.width), Int($0.height)) } }
    /// Itself, where it can stand as a small picture. Its bytes are read whole for that: no more than the viewer takes.
    public var picture: URL? {
        guard state == .ready, let staged, FileTypes.isDrawn(staged.type), staged.size <= Self.mostDrawn else {
            return nil
        }
        return staged.url
    }
    public fileprivate(set) var state = State.preparing(nil)
    /// Its call is under way.
    public fileprivate(set) var isSending = false

    let source: FileSource
    fileprivate(set) var staged: StagedFile?
    /// Of a file that was not taken.
    fileprivate var given: String?
    fileprivate(set) var problem: FileProblem?
    /// Why the core did not take it; it can be sent again.
    fileprivate(set) var refusal: ErrorInfo?
    /// Of the room at that time.
    fileprivate var limit: UInt64?

    fileprivate init(id: Int, source: FileSource) { (self.id, self.source) = (id, source) }

    var isPreparing: Bool { if case .preparing = state { true } else { false } }

    /// Why it cannot be sent, or was not taken by the last "Send"; nil: nothing is wrong.
    public func why(in context: RowContext) -> LocalizedText? {
        let size = { AttachmentRules.size($0, context) }
        if let problem { return problem.text(size: size) }
        return refusal.map { UploadWords.failure($0, limit: limit, size: size) }
    }

    /// "121 KB"; nil: not known.
    public func size(in context: RowContext) -> String? { size.flatMap { AttachmentRules.size($0, context) } }
}

/// What the sheet's button was drawn for. A tap brings it along, and counts only for that.
public struct SheetTap: Equatable, Sendable, Unprinted {
    let yes: SendYes?
    /// Grows with each "Send".
    let round: Int
}

/// The files that a person has chosen in a room or a thread, and the words with them, until "Send". One for each page
/// and as long-lived as its composer. The files lie in the app's caches; the words are written nowhere.
@MainActor
@Observable
public final class SendSheet {
    /// In the order in which they were chosen. The sheet is there while there is one.
    public private(set) var files: [SheetFile] = [] {
        didSet { if oldValue.isEmpty != files.isEmpty { opened() } }
    }
    /// What goes with the first file that is taken. At most `FieldRules.most`; nothing changes them while it sends.
    public private(set) var words = ""
    /// Why the server's rules do not take the words.
    public private(set) var wordsError: LocalizedText?
    /// More were chosen than are taken at once.
    public private(set) var note: LocalizedText?
    /// It cannot be closed.
    public private(set) var isSending = false
    /// The button takes no tap until then: it has got another meaning, or a "Send" has just ended.
    public private(set) var restsUntil: ContinuousClock.Instant?
    /// Nil until the room is known.
    private(set) var yes: SendYes?
    /// A page has the room open.
    private var isJoined = false
    private var round = 0

    public var isOpen: Bool { !files.isEmpty }
    /// Of the page: it lies over the messages, or does not any more.
    @ObservationIgnored var opened: @MainActor () -> Void = {}

    @ObservationIgnored private let owner: Owner
    @ObservationIgnored private var header: RoomHeader?
    @ObservationIgnored private var handle: UploadHandle? { didSet { isJoined = handle != nil } }
    @ObservationIgnored private var seats: [Int: FileSeat] = [:]
    @ObservationIgnored private var works: [Int: Task<Void, Never>] = [:]
    @ObservationIgnored private var rest: Task<Void, Never>?
    @ObservationIgnored private var lastId = 0
    /// Another one after each end of a session.
    @ObservationIgnored private var session = 0
    /// The thread went while files were on their way to the core.
    @ObservationIgnored private var isGone = false
    @ObservationIgnored private var isClosed = false

    /// What the account does for its sheets.
    struct Owner {
        let disk: any OutgoingDisk
        let cleaner: FileCleaner?
        let tracker: CallTracker
        let clock: ModelClock
        let log: @Sendable (String) -> Void
        let remove: @MainActor (URL) -> Void
        /// The core has a row of this id for the file.
        let sent: @MainActor (String, StagedFile, UploadHandle) -> Void
        /// A "Send" is about to be over.
        let allSent: @MainActor () -> Void
        /// Work on a folder that `remove` waits for.
        let work: @MainActor (Task<Void, Never>) -> Void
        /// It is done, and the thread has gone meanwhile.
        let goneMeanwhile: @MainActor () -> Void
    }

    init(_ owner: Owner) { self.owner = owner }

    // The files

    /// The person has chosen so many: their places, in their order, for the handlers of the system to fill. No more of
    /// them than the sheet has room for; `note` tells of the others. None when no page has the room open: whoever has
    /// chosen may not be signed in any more.
    public func expect(_ count: Int, from source: FileSource) -> [FileSeat] {
        guard !isClosed, isJoined else { return [] }
        let taken = max(0, min(count, AttachRules.most - files.count))
        if count > 0 { note = count > taken ? L10n.mobile_send_files_only_first(count: "\(AttachRules.most)") : nil }
        let wasOpen = isOpen
        let limit = AttachRules.limit(header)
        let seats: [FileSeat] = (0..<taken).map { _ in
            lastId += 1
            let id = lastId
            let (disk, session) = (owner.disk, session)
            let seat = FileSeat(
                disk, limit: limit,
                came: { [weak self] result, name in
                    Task { @MainActor in
                        if let self { return self.came(result, name, for: id, in: session) }
                        if case .success(let file) = result { await disk.remove(file.folder) }
                    }
                },
                moved: { [weak self] share in Task { @MainActor in self?.moved(share, for: id) } })
            files.append(SheetFile(id: id, source: source))
            self.seats[id] = seat
            return seat
        }
        if !wasOpen, isOpen, yes?.isUnencrypted == true { rests() }
        return seats
    }

    private func came(_ result: Result<StagedFile, FileProblem>, _ name: String?, for id: Int, in session: Int) {
        seats[id] = nil
        guard session == self.session, let index = index(id) else {
            if case .success(let file) = result { owner.remove(file.folder) }
            return
        }
        switch result {
        case .failure(let problem):
            files[index].given = name
            fails(id, problem)
        case .success(let file):
            files[index].staged = file
            if files[index].source.isCleaned { clean(file, id) } else { files[index].state = .ready }
        }
    }

    private func clean(_ file: StagedFile, _ id: Int) {
        set(id, .preparing(nil))
        let limit = AttachRules.limit(header)
        let moved: @Sendable (Double) -> Void = { [weak self] share in
            Task { @MainActor in self?.moved(share, for: id) }
        }
        let work = Task { [owner] in
            let result: Result<StagedFile, any Error>
            do {
                result = .success(
                    try await owner.disk.clean(file, by: owner.cleaner, limit: limit, progress: moved))
            } catch {
                result = .failure(error)
            }
            works[id] = nil
            // Taken out meanwhile: only now nobody writes there any more.
            guard let index = index(id) else { return await owner.disk.remove(file.folder) }
            switch result {
            case .success(let clean):
                files[index].staged = clean
                files[index].state = .ready
            case .failure(let error): fails(id, error as? FileProblem ?? .unreadable)
            }
        }
        works[id] = work
        owner.work(work)
    }

    private func fails(_ id: Int, _ problem: FileProblem) {
        guard let index = index(id) else { return }
        // Nothing of it can be sent.
        if let folder = files[index].staged?.folder { owner.remove(folder) }
        files[index].problem = problem
        files[index].limit = AttachRules.limit(header)
        files[index].state = .failed
        owner.log("file not taken: \(problem.name)")
    }

    private func moved(_ share: Double, for id: Int) {
        guard let index = index(id), case .preparing(let old) = files[index].state, share.isFinite else { return }
        let share = (min(max(share, 0), 1) * 100).rounded(.down) / 100
        if share != old { set(id, .preparing(share)) }
    }

    private func set(_ id: Int, _ state: SheetFile.State) { if let index = index(id) { files[index].state = state } }

    private func index(_ id: Int) -> Int? { files.firstIndex { $0.id == id } }

    /// Takes one file out, also while it is prepared. Nothing while its own call is under way.
    public func remove(_ id: Int) {
        guard let index = index(id), !files[index].isSending else { return }
        let file = files.remove(at: index)
        letGo(file)
        if files.count < AttachRules.most { note = nil }
        // The sheet goes with its last file, and the words were for that one.
        if files.isEmpty { empty() }
    }

    private func letGo(_ file: SheetFile) {
        seats.removeValue(forKey: file.id)?.end()
        if let work = works.removeValue(forKey: file.id) { return work.cancel() }
        if let folder = file.staged?.folder { owner.remove(folder) }
    }

    /// The person has closed the sheet: files and words go. False: it sends just now, and stays.
    @discardableResult
    public func close() -> Bool {
        guard !isSending else { return false }
        empty()
        return true
    }

    private func empty() {
        let all = files
        files = []
        for file in all { letGo(file) }
        (words, wordsError, note) = ("", nil, nil)
    }

    // The words

    public func type(_ text: String) {
        guard !isSending else { return }
        let text = FieldRules.cut(text, in: 0) ?? text
        guard text != words else { return }
        words = text
        wordsError = nil
    }

    // The button

    /// "Send", or "Send unencrypted".
    public var sendText: LocalizedText {
        yes?.isUnencrypted == true ? L10n.room_composer_upload_send_readable : L10n.room_composer_send
    }

    /// Over the button: why no file goes out of this room, or that they go unencrypted.
    public var warning: LocalizedText? {
        guard let yes else { return nil }
        return yes.refusal ?? (yes.isUnencrypted ? L10n.mobile_e2e_files_unencrypted : nil)
    }

    /// As it is to be drawn now.
    public var button: SheetTap { SheetTap(yes: yes, round: round) }

    /// Whether a tap would do something, but for `restsUntil`.
    public var canSend: Bool {
        guard isJoined, !isSending, let yes, yes.refusal == nil else { return false }
        return files.contains { $0.state == .ready } && !files.contains(where: \.isPreparing)
    }

    private func rests() {
        let until = owner.clock.now() + FieldTap.rest
        restsUntil = until
        rest?.cancel()
        rest = Task { [weak self, clock = owner.clock] in
            do { try await clock.wait(until) } catch { return }
            if !Task.isCancelled { self?.restsUntil = nil }
        }
    }

    // From the page

    func join(_ handle: UploadHandle) { self.handle = handle }

    /// What is under way goes on.
    func leave(_ handle: UploadHandle) {
        guard self.handle === handle else { return }
        self.handle = nil
        opened = {}
    }

    /// Each timeline has one, also while the sheet is open.
    func saw(_ header: RoomHeader) {
        guard header != self.header else { return }
        self.header = header
        let next = SendYes(header)
        guard next != yes else { return }
        let wasKnown = yes != nil
        yes = next
        if wasKnown || next.isUnencrypted { rests() }
    }

    // Sending

    /// The tap on the button, with what it was drawn for. One file goes to the core after the other. What is taken leaves
    /// the sheet; what is refused stays with why.
    public func send(_ tap: SheetTap) {
        guard canSend, tap == button, let yes, let handle, let calls = handle.calls else { return }
        if let restsUntil, owner.clock.now() < restsUntil { return }
        round += 1
        isSending = true
        wordsError = nil
        for index in files.indices { files[index].refusal = nil }
        let ids = files.filter { $0.state == .ready }.map(\.id)
        handle.begins()
        Task { [session] in
            for id in ids {
                // None any more once the session has ended.
                guard let index = index(id), let file = files[index].staged else { continue }
                files[index].isSending = true
                let isOver = await send(file, id, yes, calls, handle, session)
                if let index = self.index(id) { files[index].isSending = false }
                if isOver { break }
            }
            handle.ends()
            guard session == self.session else { return }
            owner.allSent()
            isSending = false
            if isOpen { rests() }
            if isGone { owner.goneMeanwhile() }
        }
    }

    /// True: no other one is to be tried.
    private func send(
        _ file: StagedFile, _ id: Int, _ yes: SendYes, _ calls: any RoomCalls, _ handle: UploadHandle, _ session: Int
    ) async -> Bool {
        let words = FieldRules.isBlank(words) ? nil : words
        do {
            let row = try await owner.tracker.run { try await UploadCall.send(file, words, yes, on: calls) }
            // The session has ended meanwhile, and the core's list with it.
            guard session == self.session else {
                owner.remove(file.folder)
                return true
            }
            files.removeAll { $0.id == id }
            if words != nil { self.words = "" }
            owner.sent(row, file, handle)
            return false
        } catch {
            guard session == self.session else { return true }
            return refused(error, id, hadWords: words != nil)
        }
    }

    private func refused(_ error: any Error, _ id: Int, hadWords: Bool) -> Bool {
        // The button says by now what the person did not know.
        if error is OtherMeaning { return true }
        let info = (error as? FfiError)?.info() ?? ErrorInfo(kind: .internal, reason: nil)
        owner.log("file not accepted: \(ErrorName.of(error))")
        switch info.kind {
        // The page is about to close and says it itself.
        case .notSignedIn, .accountStopped, .cancelled, .unknownRoom: return true
        case .messageTooLong where hadWords, .refused(.commandNotSent) where hadWords:
            wordsError = SendFailure.text(info, send: header?.send)
            return true
        default: break
        }
        if let index = index(id) {
            files[index].refusal = info
            files[index].limit = header?.uploadMaxBytes
        }
        return false
    }

    // How it ends

    /// The thread is not there any more: its files go, and the words are for its draft. Nil: files are on their way to
    /// the core still, and `goneMeanwhile` follows.
    func threadIsGone() -> (words: String, hadFiles: Bool)? {
        guard !isSending else {
            isGone = true
            return nil
        }
        isGone = false
        defer { empty() }
        return (words, isOpen)
    }

    /// The session has ended, or the room. True: there were files.
    @discardableResult
    func drop() -> Bool {
        defer {
            session += 1
            (isSending, isGone) = (false, false)
            empty()
        }
        return isOpen
    }

    func closes() {
        isClosed = true
        drop()
        rest?.cancel()
        (handle, header) = (nil, nil)
    }
}

extension SendSheet: CustomReflectable {
    /// `dump` would print names and words.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension FileProblem {
    /// For the log.
    var name: String {
        switch self {
        case .unreadable: "unreadable"
        case .unclean: "unclean"
        case .noRoom: "noRoom"
        case .empty: "empty"
        case .tooLarge: "tooLarge"
        }
    }
}

/// The room takes files another way than the button said: nothing was sent.
struct OtherMeaning: Error {}

/// The one place that calls `RoomCalls.sendFile`. Whether the tap still means what it said is asked here once more. To
/// be run off the main actor, by `CallTracker.run`: a snapshot copies every row.
enum UploadCall {
    static func send(
        _ file: StagedFile, _ words: String?, _ yes: SendYes, on room: any RoomCalls
    ) async throws -> String {
        let now = SendYes(room.snapshot().header)
        // What goes encrypted after all needs no yes.
        guard yes.isUnencrypted || !now.isUnencrypted, now.why == nil || now.why == yes.why else {
            throw OtherMeaning()
        }
        if let why = now.why { try await room.writeUnencrypted(why) }
        return try await room.sendFile(
            FileToSend(
                path: file.url.path, name: file.name, mime: file.type, width: file.sides?.width,
                height: file.sides?.height),
            FileOptions(text: words, description: nil, readable: now.isReadable))
    }
}
