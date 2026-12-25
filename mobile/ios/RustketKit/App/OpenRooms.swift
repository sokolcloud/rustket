import Observation
import RustketCore

/// The models of the rooms on the path of the shown workspace, one for each room. One lives as long as its room
/// is there, also under another page.
@MainActor
@Observable
final class OpenRooms {
    private var models: [String: RoomModel] = [:]
    @ObservationIgnored private var server: String?
    /// The scene is active, which it is not under a pull of Notification Center either.
    private(set) var isActive = false
    @ObservationIgnored private var watch = 0

    func model(_ rid: String) -> RoomModel? { models[rid] }

    /// Closes the rooms that have left the path and opens those that are new there. `make` gives nil where no
    /// room can be opened.
    func follow(_ path: HomePath?, make: (String) -> RoomModel?) {
        let rids = (path?.places ?? []).compactMap { if case .room(let rid) = $0 { rid } else { nil } }
        let isSame = path?.server == server
        for (rid, model) in models where !isSame || !rids.contains(rid) {
            model.close()
            models[rid] = nil
        }
        server = path?.server
        for rid in rids where models[rid] == nil { models[rid] = make(rid) }
    }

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
        for model in models.values { model.reading.refresh() }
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
