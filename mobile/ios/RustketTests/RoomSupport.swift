@testable import RustketKit

extension RoomListModel {
    /// Of no account.
    static func alone() -> RoomListModel {
        RoomListModel(
            strip: StripModel(clock: .system),
            filter: FilterSender(calls: FakeAccount(), tracker: CallTracker(), clock: .system))
    }
}
