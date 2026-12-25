import Observation
import RustketCore

/// "Mark rooms as read": one choice for all workspaces. A change holds at once; the core saves it.
@MainActor
@Observable
public final class ReadRuleModel {
    /// Opening a room marks it; else seeing its first unread message does. Nil until the core has started and it
    /// is read.
    public private(set) var marksOnOpen: Bool?

    @ObservationIgnored private let tracker: CallTracker
    /// Nil once closed: the core ends only with its last reference.
    @ObservationIgnored private var calls: (any CoreCalls)?
    /// Changed and not handed over yet: of a burst the last.
    @ObservationIgnored private var unsaved: Bool?
    @ObservationIgnored private var isSaving = false

    init(calls: any CoreCalls, tracker: CallTracker) {
        self.calls = calls
        self.tracker = tracker
    }

    /// Does nothing before it is read.
    public func set(marksOnOpen on: Bool) {
        guard calls != nil, let marksOnOpen, marksOnOpen != on else { return }
        self.marksOnOpen = on
        unsaved = on
        guard !isSaving else { return }
        isSaving = true
        Task {
            while let calls, let next = unsaved {
                unsaved = nil
                try? await tracker.run { calls.setMarkReadOnOpen(next) }
            }
            isSaving = false
        }
    }

    /// Once the core has started: before that it answers with the default.
    func read() {
        Task {
            guard let calls else { return }
            let read = try? await tracker.run { calls.markReadOnOpen() }
            if self.calls != nil { marksOnOpen = read }
        }
    }

    func close() {
        calls = nil
        unsaved = nil
    }
}
