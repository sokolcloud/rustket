import Observation
import RustketCore

/// The models of the rooms on the path of the shown workspace, one for each room. One lives as long as its room
/// is there, also under another page.
@MainActor
@Observable
final class OpenRooms {
    private var models: [String: RoomModel] = [:]
    @ObservationIgnored private var server: String?
    @ObservationIgnored private var rids: [String] = []
    /// The scene is active, which it is not under a pull of Notification Center either.
    private(set) var isActive = false
    @ObservationIgnored private var watch = 0
    /// A room that was opened before its place is there.
    @ObservationIgnored private var early: OpenedRoom?
    /// Those that the list has not had since they were opened by a link: that it lacks them says nothing.
    @ObservationIgnored private var unlisted: Set<String> = []

    func model(_ rid: String) -> RoomModel? { models[rid] }

    /// Closes the rooms that have left the path and opens those that are new there. `make` gives nil where no
    /// room can be opened. `leave` closes a room of this workspace, or keeps it while something of it is on its way.
    func follow(
        _ path: HomePath?, make: (String) -> RoomModel?,
        leave: (String, RoomModel) -> Void = { $1.close() }
    ) {
        let rids = (path?.places ?? []).compactMap { if case .room(let rid) = $0 { rid } else { nil } }
        let isSame = path?.server == server
        for (rid, model) in models where !isSame || !rids.contains(rid) {
            models[rid] = nil
            if let server { leave(server, model) } else { model.close() }
        }
        server = path?.server
        self.rids = rids
        unlisted.formIntersection(models.keys)
        for rid in rids where models[rid] == nil {
            let model = make(rid)
            // One that had ended by then has left the path while it was made.
            if self.rids.contains(rid), self.server == path?.server { models[rid] = model } else { model?.close() }
        }
    }

    /// Runs `move`, which gives this room a place. When that place has a room already, or there is none, the new
    /// one is let go of: a room is never open twice.
    func bring(_ opened: OpenedRoom?, _ move: () -> Void) {
        early = opened
        move()
        early?.close()
        early = nil
    }

    /// The room of `bring`, for the model that is made for it.
    func takeEarly(_ rid: String) -> OpenedRoom? {
        guard let opened = early, opened.calls.rid() == rid else { return nil }
        early = nil
        unlisted.insert(rid)
        return opened
    }

    func isUnlisted(_ rid: String) -> Bool { unlisted.contains(rid) }

    func listHas(_ rid: String) { unlisted.remove(rid) }

    /// What was looked for in a room under another page is not any more, and nothing of it lies over that page.
    func covered(by top: HomePlace?) {
        for (rid, model) in models where top != .room(rid: rid) {
            model.reading.stopSeek()
            model.closeOver()
        }
    }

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

    /// Whether a room is in front may have changed.
    func refresh() {
        for model in models.values {
            model.reading.refresh()
            model.writing.refresh()
        }
    }

    /// What lies over a room comes and goes in models that know nothing of rooms. `front` reads it.
    func follow(front: @escaping @MainActor @Sendable () -> String?) {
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
