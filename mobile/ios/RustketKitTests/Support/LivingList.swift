import Foundation
import Observation
import RustketCore

@testable import RustketKit

/// A list that lays out by itself, as SwiftUI does, whenever the model draws.
@MainActor
final class LivingList {
    let list: ScreenList
    private let room: RoomModel
    private var isOver = false
    /// Every message that stood on screen in a settled layout.
    private(set) var stood: Set<String> = []
    /// At the end it follows what comes.
    var follows = true

    init(_ list: ScreenList) {
        self.list = list
        room = list.room
        watch()
    }

    func end() { isOver = true }

    func lay() {
        list.lay()
        stood.formUnion(list.shown)
    }

    private func watch() {
        withObservationTracking {
            _ = room.view.number
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self, !self.isOver else { return }
                self.watch()
                if self.follows { self.list.toEnd() }
                self.lay()
            }
        }
    }
}

/// Whether the core, told so in one of the viewings, has taken the message of the time `at` for seen: it marks the room
/// in that same moment. `times`: of every message it holds.
func isCovered(_ at: Int64, by viewings: [[String]], times: [String: Int64]) -> Bool {
    viewings.contains { told in
        let told = told.compactMap { times[$0] }
        guard let first = told.min(), let last = told.max() else { return false }
        return first <= at && at <= last
    }
}
