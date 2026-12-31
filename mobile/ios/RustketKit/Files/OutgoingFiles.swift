import Foundation
import RustketCore

/// One handle of a room or a thread, for its files. When its page goes it stays open in the core as long as a file of
/// ours is there, also one that has failed, or a call for one is under way: only a handle tells when a file is not
/// needed any more, and the files of a sheet go out by it.
@MainActor
final class UploadHandle {
    let chat: Chat
    /// Nil once it is let go of.
    fileprivate(set) var calls: (any RoomCalls)?
    fileprivate let news: UploadNews
    fileprivate var isLeft = false
    /// The core has told what there is.
    fileprivate var hasList = false
    /// The calls under way.
    fileprivate var works = 0
    fileprivate weak var strip: UploadStrip?
    fileprivate var look: @MainActor (UploadHandle) -> Void = { _ in }
    /// A new try of this file begins, or is taken, or refused.
    fileprivate var retried: @MainActor (Try, String) -> Void = { _, _ in }

    enum Try { case begun, taken, refused }

    fileprivate init(_ calls: any RoomCalls, _ news: UploadNews, _ strip: UploadStrip) {
        (self.calls, self.news, self.strip) = (calls, news, strip)
        chat = calls.chat
    }

    func begins() { works += 1 }

    func ends() {
        works -= 1
        look(self)
    }

    func retry(_ step: Try, _ id: String) { retried(step, id) }
}

/// The files of one account from their choice to the end of their uploads: the sheets of all pages, and the folders of
/// what the core has taken. Each folder goes with the row of its upload.
@MainActor
final class OutgoingFiles {
    private struct Sent {
        let chat: Chat
        let folder: URL
    }

    private let disk: any OutgoingDisk
    private let owner: @MainActor (OutgoingFiles, Chat) -> SendSheet.Owner
    private var sheets: [Chat: SendSheet] = [:]
    /// By the ids of the uploads.
    private var sent: [String: Sent] = [:]
    private var handles: [UploadHandle] = []
    /// The uploads that are known to have failed, by their pages. None for a page: nothing is known of it.
    private var failed: [Chat: Set<String>] = [:]
    /// Of them those that are tried again, until the core shows it.
    private var retried: Set<String> = []
    /// The folders that are being deleted or written to.
    private var works: [Int: Task<Void, Never>] = [:]
    private var lastWork = 0
    private var isClosed = false

    /// Files were not sent in this room or thread.
    var onFailed: @MainActor (Chat) -> Void = { _ in }
    /// Chosen files went without having been sent.
    var onLeft: @MainActor () -> Void = {}
    /// Something is to be moved now of a thread that is gone.
    var threadGoes: @MainActor (Chat) -> Void = { _ in }
    /// The core has taken files: its state says so by now.
    var onSent: @MainActor () -> Void = {}

    init(
        disk: any OutgoingDisk = NoOutgoing(), cleaner: FileCleaner? = nil, tracker: CallTracker, clock: ModelClock,
        log: @escaping @Sendable (String) -> Void
    ) {
        self.disk = disk
        owner = { files, chat in
            SendSheet.Owner(
                disk: disk, cleaner: cleaner, tracker: tracker, clock: clock, log: log,
                remove: { [weak files] folder in
                    if let files { files.remove(folder) } else { Task { await disk.remove(folder) } }
                },
                sent: { [weak files] in files?.took($0, $1, by: $2) }, allSent: { [weak files] in files?.onSent() },
                work: { [weak files] in files?.waits(for: $0) },
                goneMeanwhile: { [weak files] in files?.threadGoes(chat) })
        }
    }

    /// The same one for as long as the account's model.
    func sheet(_ chat: Chat) -> SendSheet {
        if let sheet = sheets[chat] { return sheet }
        let sheet = SendSheet(owner(self, chat))
        if isClosed { sheet.closes() } else { sheets[chat] = sheet }
        return sheet
    }

    /// Files that a sign-out would delete: they stand in a sheet, wait, are on their way or have failed.
    var hasFiles: Bool { !sent.isEmpty || sheets.values.contains(where: \.isOpen) }

    /// A sheet hands its files over just now.
    var isSending: Bool { sheets.values.contains(where: \.isSending) }

    // The handles

    /// A page has the room open.
    func join(_ calls: any RoomCalls, _ news: UploadNews, _ strip: UploadStrip) -> UploadHandle {
        let handle = UploadHandle(calls, news, strip)
        handle.look = { [weak self] in self?.look($0) }
        handle.retried = { [weak self, chat = handle.chat] in self?.retry($0, $1, in: chat) }
        // One is enough, but for the calls that still go out by another one.
        for old in handles where old.chat == handle.chat && old.isLeft && old.works == 0 { letGo(old) }
        handles.append(handle)
        strip.begin(handle)
        sheet(handle.chat).join(handle)
        news.listen(
            { [weak self, weak handle] in
                handle?.hasList = true
                if let handle { self?.look(handle) }
            },
            closed: { [weak self, weak handle] in if let handle { self?.closed(handle, $0) } })
        return handle
    }

    /// The page goes. Before the handle is detached, which waits then until it is let go of here.
    func leave(_ handle: UploadHandle) {
        guard handles.contains(where: { $0 === handle }), !handle.isLeft, let calls = handle.calls else { return }
        handle.isLeft = true
        let isUntold = handle.strip?.hasUntold == true
        handle.strip?.end()
        handle.strip = nil
        sheet(handle.chat).leave(handle)
        calls.beginChange()
        handle.news.isKept = true
        look(handle)
        if isUntold { onFailed(handle.chat) }
    }

    /// The core has ended the handle. An open page tells of it itself, and the list of a room is empty by then. That of
    /// a thread is not.
    private func closed(_ handle: UploadHandle, _ reason: RoomClosedReason) {
        handle.strip?.roomEnds()
        guard handle.isLeft, handles.contains(where: { $0 === handle }) else { return }
        guard reason == .threadGone else {
            handle.hasList = true
            return look(handle)
        }
        threadGoes(handle.chat)
    }

    private func letGo(_ handle: UploadHandle) {
        handles.removeAll { $0 === handle }
        handle.news.close()
        if handle.isLeft { handle.calls?.endChange() }
        handle.calls = nil
    }

    /// The core has a list for this handle, which may be newer than the one that was told of.
    private func look(_ handle: UploadHandle) {
        guard handles.contains(where: { $0 === handle }), let calls = handle.calls else { return }
        let chat = handle.chat
        guard handle.hasList else {
            // An empty list would say nothing yet.
            if handle.isLeft, handle.works == 0, !sent.values.contains(where: { $0.chat == chat }) { letGo(handle) }
            return
        }
        let rows = calls.uploads()
        let there = Set(rows.map(\.id))
        for (id, file) in sent where file.chat == chat && !there.contains(id) {
            sent[id] = nil
            remove(file.folder)
        }
        // The strip of an open page counts what is new.
        if !handle.isLeft || !handles.contains(where: { $0.chat == chat && !$0.isLeft && $0.hasList }) {
            let nowFailed = Set(rows.filter(\.isFailed).map(\.id))
            let known = failed[chat]
            failed[chat] = nowFailed
            retried.subtract(there.subtracting(nowFailed))
            let new = known.map { nowFailed.subtracting($0) } ?? []
            handle.strip?.show(rows, failed: new)
            if !new.isEmpty { onFailed(chat) }
        }
        let isNeeded = rows.contains { !$0.isFailed } || sent.values.contains { $0.chat == chat }
        // The one of a page tells as much.
        let isLast = !handles.contains { $0 !== handle && $0.chat == chat }
        if handle.isLeft, handle.works == 0, !isLast || !isNeeded { letGo(handle) }
    }

    private func took(_ id: String, _ file: StagedFile, by handle: UploadHandle) {
        guard !isClosed else { return remove(file.folder) }
        sent[id] = Sent(chat: handle.chat, folder: file.folder)
        // A small one can be there already: `UploadHandle.ends` looks again.
        handle.hasList = true
    }

    private func retry(_ step: UploadHandle.Try, _ id: String, in chat: Chat) {
        switch step {
        case .begun: retried.insert(id)
        case .refused: retried.remove(id)
        // It has failed again before anybody saw it on its way: that is another failure.
        case .taken: if retried.remove(id) != nil { failed[chat]?.remove(id) }
        }
    }

    /// `AccountNotice.uploadFailed`: nobody had the room or the thread open.
    func failedUnseen(_ chat: Chat) {
        failed[chat] = nil
        onFailed(chat)
    }

    // What goes

    /// Of a room that nobody has open only the whole list says that it is gone. What the core has of one that is only
    /// hidden stays.
    func listed(_ rids: Set<String>) {
        let open = Set(handles.lazy.filter { !$0.isLeft || $0.works > 0 }.map(\.chat.rid))
        for rid in Set(sheets.keys.map(\.rid)).subtracting(rids).subtracting(open) { dropSheets(of: rid) }
    }

    /// The room is not there any more, nor its threads.
    func roomIsGone(_ rid: String) {
        dropSheets(of: rid)
        for (id, file) in sent where file.chat.rid == rid {
            sent[id] = nil
            remove(file.folder)
        }
        for chat in failed.keys where chat.rid == rid { failed[chat] = nil }
        letGoOfLeft { $0.rid == rid }
    }

    private func letGoOfLeft(_ isMeant: (Chat) -> Bool = { _ in true }) {
        for handle in handles where handle.isLeft && isMeant(handle.chat) { letGo(handle) }
    }

    private func dropSheets(of rid: String) {
        var hadFiles = false
        for (chat, sheet) in sheets where chat.rid == rid && sheet.drop() { hadFiles = true }
        if hadFiles { onLeft() }
    }

    /// The words of the sheet of a thread that is gone; its files go. Nil: there are none, or not yet (`threadGoes`).
    func threadIsGone(_ thread: Chat) -> String? {
        guard let end = sheets[thread]?.threadIsGone() else { return nil }
        for (id, file) in sent where file.chat == thread {
            sent[id] = nil
            remove(file.folder)
        }
        letGoOfLeft { $0 == thread }
        if end.hadFiles { onLeft() }
        return FieldRules.isBlank(end.words) ? nil : end.words
    }

    /// Whoever has chosen them is not signed in any more, or the workspace is being left.
    func drop() {
        for sheet in sheets.values { sheet.drop() }
        for file in sent.values { remove(file.folder) }
        (sent, failed, retried) = ([:], [:], [])
        letGoOfLeft()
    }

    func close() {
        isClosed = true
        drop()
        for sheet in sheets.values { sheet.closes() }
        sheets = [:]
        for handle in handles { letGo(handle) }
    }

    // The folders

    private func remove(_ folder: URL) { waits(for: Task { [disk] in await disk.remove(folder) }) }

    private func waits(for work: Task<Void, Never>) {
        lastWork += 1
        works[lastWork] = Task { [weak self, lastWork] in
            await work.value
            self?.works[lastWork] = nil
        }
    }

    /// No folder is being written to or deleted any more.
    func idle() async { while let work = works.values.first { await work.value } }
}

extension OutgoingFiles: CustomReflectable {
    /// `dump` would print the rooms.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension UploadHandle: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
