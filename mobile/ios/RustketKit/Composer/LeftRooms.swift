import RustketCore

/// The rooms and threads of one account that were left while something of them was on its way. Each keeps its handle
/// until that has settled, at most `OutLine.longest`, or as long as the core has something there to send by itself;
/// then one message tells of what did not go out. Of a text that came back it tells before that, for the other can take
/// hours.
@MainActor
final class LeftRooms {
    @MainActor
    private final class Left {
        let opened: OpenedRoom
        let chat: Chat
        let exit: RoomExit
        /// The page was open and has said that the room is gone.
        var isSaidGone = false
        init(_ opened: OpenedRoom, _ exit: RoomExit) {
            (self.opened, self.exit) = (opened, exit)
            chat = opened.chat
        }
    }

    private var rooms: [Left] = []
    private let openPages: @MainActor (String) -> [RoomModel]
    private let named: @MainActor (String) -> String
    private let tell: @MainActor (LocalizedText) -> Void
    private let onSaidGone: @MainActor (String) -> Void
    private let threadIsGone: @MainActor (Chat) -> Void

    /// `openPages`: those on which this room or a thread of it is open again, which say it themselves. `named`: a
    /// room's name for a sentence that can stand over another workspace. `onSaidGone`: it was told that this room is
    /// gone. `threadIsGone`: what was typed in this thread needs another place.
    init(
        openPages: @escaping @MainActor (String) -> [RoomModel],
        named: @escaping @MainActor (String) -> String = { $0 }, tell: @escaping @MainActor (LocalizedText) -> Void,
        onSaidGone: @escaping @MainActor (String) -> Void = { _ in },
        threadIsGone: @escaping @MainActor (Chat) -> Void = { _ in }
    ) {
        self.openPages = openPages
        self.named = named
        self.tell = tell
        self.onSaidGone = onSaidGone
        self.threadIsGone = threadIsGone
    }

    var count: Int { rooms.count }

    /// Closes the model, and the room when nothing of it is on its way.
    func take(_ model: RoomModel) {
        guard model.writing.isWaitedFor(), let opened = model.handOver(), let exit = opened.exit else {
            return model.close()
        }
        let left = Left(opened, exit)
        rooms.append(left)
        exit.leaveRoom { [weak self, weak left] isOver in
            if let left { self?.look(left, isOver: isOver) }
        }
        opened.feed.listen(
            onTimeline: { [weak exit] in exit?.take($0) },
            onClosed: { [weak self, weak left] reason in
                guard let self, let left else { return }
                switch reason {
                case .gone: return self.gone(left)
                case .threadGone: return threadGone(left)
                case .signedOut: break
                }
                left.exit.ended(isGone: false)
                self.letGo(left)
            })
        // One handle for each page is enough, however often it is opened while a message waits.
        for old in rooms where old !== left && old.chat == left.chat {
            if exit.takeOver(old.exit) { letGo(old) }
        }
        look(left)
    }

    /// The page of the room has said that it is gone.
    func saidGone(_ rid: String) {
        for left in rooms where left.chat.rid == rid { left.isSaidGone = true }
    }

    /// The page of the thread has said that it is gone, and something of the person's with it.
    func saidGone(_ thread: Chat) {
        for left in rooms where left.chat == thread { left.isSaidGone = true }
    }

    /// The core has ended the room, as it says or a call has found, and what was on its way there and in its threads
    /// goes with it. Each handle would hear of it; it is told once.
    private func gone(_ left: Left) {
        let rid = left.chat.rid
        let all = rooms.filter { $0.chat.rid == rid }
        let name = left.exit.endOfRoom().name
        let isLost = all.contains { !$0.isSaidGone && $0.exit.endOfRoom().end != nil }
        // Before the first is closed, which the line tells the others.
        rooms.removeAll { $0.chat.rid == rid }
        for one in all {
            one.exit.ended(isGone: true)
            one.opened.close()
        }
        guard isLost, openPages(rid).isEmpty else { return }
        onSaidGone(rid)
        tell(L10n.mobile_room_left_gone(room: named(name)))
    }

    /// What was not sent by the handles of a thread that is gone, but for what its page has told.
    func end(ofGone thread: Chat) -> LeftEnd? {
        rooms.filter { $0.chat == thread && !$0.isSaidGone }.compactMap { $0.exit.endOfRoom().end }.max()
    }

    /// Only the thread is: the room, its other threads and what is on its way there stay.
    private func threadGone(_ left: Left) {
        let all = rooms.filter { $0.chat == left.chat }
        let name = left.exit.endOfRoom().name
        let end = end(ofGone: left.chat)
        rooms.removeAll { $0.chat == left.chat }
        for one in all {
            // The store hears which of its messages have failed.
            one.exit.snapshot()
            one.exit.ended(isGone: true)
            one.opened.close()
        }
        threadIsGone(left.chat)
        guard let end else { return }
        if let page = openPages(left.chat.rid).first(where: { $0.chat == left.chat }) {
            page.writing.losesWithThread(end)
        } else {
            tell(end.text(named(name)))
        }
    }

    private func look(_ left: Left, isOver: Bool = false) {
        guard rooms.contains(where: { $0 === left }) else { return }
        guard isOver || left.exit.isThrough else { return tellCameBack(left) }
        if left.exit.knowsOfEnd {
            // A call says the same when only the thread is gone: its handle hears which of the two it is.
            if left.chat.thread == nil { gone(left) }
            return
        }
        let room = left.exit.snapshot()
        // Told already: the line has heard of that timeline and has asked here. Or something waits again.
        guard rooms.contains(where: { $0 === left }), isOver || left.exit.isThrough else { return }
        let end = left.exit.end { id in openPages(left.chat.rid).contains { $0.writing.showsFailure(of: id) } }
        if isOver, end == nil, left.exit.hasWaiting { return }
        let cameBack = left.exit.takeCameBack()
        // Before this one is let go of, which the line tells the other.
        let other = rooms.last { $0 !== left && $0.chat == left.chat }
        if let end { other?.exit.inherit(end) }
        letGo(left)
        if let end, other == nil { announce(end, cameBack, in: left.chat, named: room.header.name) }
    }

    /// Once nothing of the page is on its way or in the line, by none of its handles. They stay for what waits.
    private func tellCameBack(_ left: Left) {
        guard left.exit.hasCameBack, left.exit.isSettled else { return }
        let name = left.exit.snapshot().header.name
        // Of a room that has ended the end tells.
        guard
            !rooms.contains(where: {
                $0.exit.knowsOfEnd && ($0.chat == left.chat || $0.chat == Chat(rid: left.chat.rid))
            })
        else { return }
        let all = rooms.filter { $0.chat == left.chat }.map(\.exit)
        guard all.allSatisfy(\.isSettled) else { return }
        if let end = all.compactMap({ $0.takeCameBack() }).max() { announce(end, end, in: left.chat, named: name) }
    }

    /// A page has the rows itself. Of a text it hears here: it may lie under another page.
    private func announce(_ end: LeftEnd, _ cameBack: LeftEnd?, in chat: Chat, named name: String) {
        guard let page = openPages(chat.rid).first(where: { $0.chat == chat }) else {
            return tell(end.text(named(name)))
        }
        if let cameBack { page.writing.cameBack(cameBack) }
    }

    private func letGo(_ left: Left) {
        guard let index = rooms.firstIndex(where: { $0 === left }) else { return }
        rooms.remove(at: index)
        left.opened.close()
    }

    /// Whoever wrote there is not signed in any more, or the account ends: nothing is waited for or told.
    func drop() {
        let all = rooms
        rooms = []
        for left in all { left.opened.close() }
    }
}

extension LeftRooms: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
