import Observation
import RustketCore

/// The models of the rooms on the path of the shown workspace, one for each room. One lives as long as its room
/// is there, also under another page.
@MainActor
@Observable
final class OpenRooms {
    private var models: [String: RoomModel] = [:]
    @ObservationIgnored private var server: String?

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

    func close() { follow(nil) { _ in nil } }
}

extension OpenRooms: CustomReflectable {
    /// `dump` would print the rooms' ids.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
