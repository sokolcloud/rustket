import Observation
import RustketCore

/// The models of the rooms, the threads and the lists of threads on the path of the shown workspace, one for each page.
/// One lives as long as its page is there, also under another one.
@MainActor
@Observable
final class OpenRooms {
    private var models: [Chat: RoomModel] = [:]
    /// By their rooms.
    private var lists: [String: ThreadListModel] = [:]
    @ObservationIgnored private var server: String?
    @ObservationIgnored private var chats: [Chat] = []
    @ObservationIgnored private var rids: [String] = []
    /// The scene is active, which it is not under a pull of Notification Center either.
    private(set) var isActive = false
    @ObservationIgnored private var watch = 0
    /// A room that was opened before its place is there.
    @ObservationIgnored private var early: OpenedRoom?
    /// The message by which a thread is asked for that gets a place.
    @ObservationIgnored private var opener: String?
    /// Those that the list has not had since they were opened by a link: that it lacks them says nothing.
    @ObservationIgnored private var unlisted: Set<Chat> = []

    func model(_ chat: Chat) -> RoomModel? { models[chat] }

    func threads(of rid: String) -> ThreadListModel? { lists[rid] }

    var allThreads: [ThreadListModel] { Array(lists.values) }

    /// Closes the rooms that have left the path and opens those that are new there. `make` gives nil where no
    /// room can be opened; `makeThreads` is asked once the list's room has its model. `leave` closes a room of this
    /// workspace, or keeps it while something of it is on its way.
    func follow(
        _ path: HomePath?, make: (Chat) -> RoomModel?,
        makeThreads: (String) -> ThreadListModel? = { _ in nil },
        leave: (String, RoomModel) -> Void = { $1.close() }
    ) {
        let chats = (path?.places ?? []).compactMap { if case .chat(let chat) = $0 { chat } else { nil } }
        let rids = (path?.places ?? []).compactMap { if case .threads(let rid) = $0 { rid } else { nil } }
        let isSame = path?.server == server
        for (rid, list) in lists where !isSame || !rids.contains(rid) {
            lists[rid] = nil
            list.close()
        }
        for (chat, model) in models where !isSame || !chats.contains(chat) {
            models[chat] = nil
            if let server { leave(server, model) } else { model.close() }
        }
        server = path?.server
        (self.chats, self.rids) = (chats, rids)
        unlisted.formIntersection(models.keys)
        for chat in chats where models[chat] == nil {
            let model = make(chat)
            // One that had ended by then has left the path while it was made.
            if self.chats.contains(chat), self.server == path?.server { models[chat] = model } else { model?.close() }
        }
        for rid in rids where lists[rid] == nil && self.rids.contains(rid) && self.server == path?.server {
            lists[rid] = makeThreads(rid)
        }
    }

    /// Runs `move`, which gives this room a place. When that place has a room already, or there is none, the new
    /// one is let go of: a room is never open twice. `opener`: as for `RoomModel`, of a thread on top.
    func bring(_ opened: OpenedRoom?, by opener: String? = nil, _ move: () -> Void) {
        early = opened
        self.opener = opener
        move()
        early?.close()
        early = nil
        self.opener = nil
    }

    /// Of `bring`, for the thread that is made.
    func opener(of chat: Chat) -> String? { chat.thread == nil ? nil : opener }

    /// The room of `bring`, for the model that is made for it.
    func takeEarly(_ chat: Chat) -> OpenedRoom? {
        guard let opened = early, opened.chat == chat else { return nil }
        early = nil
        unlisted.insert(chat)
        return opened
    }

    func isUnlisted(_ rid: String) -> Bool { unlisted.contains { $0.rid == rid } }

    func listHas(_ rid: String) { unlisted = unlisted.filter { $0.rid != rid } }

    /// What was looked for in a room under another page is not any more, nothing of it lies over that page, a sound of
    /// it ends, and a file that is loading opens nothing afterwards.
    func covered(by top: HomePlace?) {
        for (chat, model) in models where top != .chat(chat) {
            model.reading.stopSeek()
            model.closeOver()
            model.files.leaves()
        }
        // The end of a touch that has opened another page never comes.
        for (rid, list) in lists where top != .threads(rid: rid) { list.letGo() }
    }

    /// The app goes to the background: nor may the end of a touch come then.
    func letGoOfLists() { for list in lists.values { list.letGo() } }

    func keysChanged() { for model in models.values { model.keysChanged() } }

    /// A question of the app comes.
    func closeOvers() { for model in models.values { model.closeOver() } }

    func close() {
        watch += 1
        follow(nil) { _ in nil }
    }

    func scene(isActive: Bool) {
        if self.isActive != isActive { self.isActive = isActive }
        refresh()
    }

    /// The app came to the front or went to the background.
    func scene(inFront: Bool) { for model in models.values { model.viewer?.scene(inFront: inFront) } }

    func memoryIsShort() { for model in models.values { model.viewer?.memoryIsShort() } }

    /// Whether a room is in front may have changed.
    func refresh() {
        for model in models.values {
            model.reading.refresh()
            model.writing.refresh()
            model.uploads.refresh()
        }
    }

    /// What lies over a room comes and goes in models that know nothing of rooms. `front` reads it.
    func follow(front: @escaping @MainActor @Sendable () -> Chat?) {
        watch += 1
        let number = watch
        withObservationTracking {
            _ = front()
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self, self.watch == number else { return }
                self.refresh()
                self.follow(front: front)
            }
        }
    }
}

extension OpenRooms: CustomReflectable {
    /// `dump` would print the rooms' ids.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
