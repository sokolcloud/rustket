import Observation
import RustketCore

/// How the lists of all workspaces are shown. A change holds at once; the core saves it.
@MainActor
@Observable
public final class RoomPrefsModel {
    /// Nil until the core has started and they are read.
    public private(set) var prefs: RoomListPrefs?

    @ObservationIgnored private let tracker: CallTracker
    /// Nil once closed: the core ends only with its last reference.
    @ObservationIgnored private var calls: (any CoreCalls)?
    /// Changed and not handed over yet: of a burst the last.
    @ObservationIgnored private var unsaved: RoomListPrefs?
    @ObservationIgnored private var isSaving = false

    init(calls: any CoreCalls, tracker: CallTracker) {
        self.calls = calls
        self.tracker = tracker
    }

    /// Does nothing before they are read.
    public func set(_ change: (inout RoomListPrefs) -> Void) {
        guard calls != nil, var next = prefs else { return }
        change(&next)
        guard next != prefs else { return }
        prefs = next
        unsaved = next
        guard !isSaving else { return }
        isSaving = true
        Task {
            while let calls, let next = unsaved {
                unsaved = nil
                try? await tracker.run { calls.setRoomListPrefs(next) }
            }
            isSaving = false
        }
    }

    /// Once the core has started: before that it answers with the defaults.
    func read() {
        Task {
            guard let calls else { return }
            let read = try? await tracker.run { calls.roomListPrefs() }
            if self.calls != nil { prefs = read }
        }
    }

    func close() {
        calls = nil
        unsaved = nil
    }
}
