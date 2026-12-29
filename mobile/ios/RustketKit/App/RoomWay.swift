import Observation

/// The way of a link or a quote to another room, until the room is there. The newest counts.
@MainActor
@Observable
final class RoomWay {
    /// The server is asked for the room.
    private(set) var isOpening = false
    /// Of the way that runs; nil: none does.
    private(set) var server: String?
    /// Of the last way that began, or of the wait before it.
    @ObservationIgnored private(set) var number = 0
    /// The number is that of a wait, which the way that comes of it keeps.
    @ObservationIgnored private var isAwaited = false

    /// The link from outside that the last way followed, also once it is over: its message is still to be found.
    @ObservationIgnored private(set) var request: RoomRequest?

    /// The room of a link from outside or of a notification begins to be waited for, or is not any more.
    func waits(_ on: Bool) {
        isAwaited = on
        if on { number += 1 }
    }

    /// The number of the way that begins, in place of any other.
    func begin(on server: String, for request: RoomRequest? = nil) -> Int {
        end()
        if !isAwaited { number += 1 }
        isAwaited = false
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
