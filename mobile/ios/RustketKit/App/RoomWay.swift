import Observation

/// The way of a link or a quote to another room, until the room is there. The newest counts.
@MainActor
@Observable
final class RoomWay {
    /// The server is asked for the room.
    private(set) var isOpening = false
    /// Of the way that runs; nil: none does.
    @ObservationIgnored private(set) var server: String?
    /// Of the last way that began.
    @ObservationIgnored private(set) var number = 0

    /// The link from outside that the last way followed, also once it is over: its message is still to be found.
    @ObservationIgnored private(set) var request: RoomRequest?

    /// The number of the way that begins, in place of any other.
    func begin(on server: String, for request: RoomRequest? = nil) -> Int {
        end()
        number += 1
        self.server = server
        self.request = request
        return number
    }

    /// It leads to a room that is at hand: nothing is waited for.
    func passes(on server: String, for request: RoomRequest) {
        _ = begin(on: server, for: request)
        end()
    }

    func isOn(_ number: Int) -> Bool { server != nil && number == self.number }

    func opens() { isOpening = true }

    /// It is there, or the person went elsewhere.
    func end() {
        server = nil
        if isOpening { isOpening = false }
    }
}

extension RoomWay: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
