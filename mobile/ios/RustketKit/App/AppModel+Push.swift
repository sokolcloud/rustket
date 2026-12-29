import Observation
import RustketCore

/// Notifications: when the system's question may come, which accounts "My account" names, where a tap leads, and which
/// room the person sees.
extension AppModel {
    /// The accounts of which there is something to say.
    public var pushAccounts: [AccountModel] { accounts.filter { PushRules.isIn($0.state.phase) } }

    /// The rooms are in front and nothing of ours lies over them.
    var mayAskForNotifications: Bool {
        guard !closed, openRooms.isActive, case .home = screen else { return false }
        return leave.ask == nil && warning == nil && !isRoomCovered && !isInBrowser
    }

    /// What holds the question back ends in many places, some of which know nothing of it: a question of ours, a page
    /// over the rooms. The end of a sign-in in the browser, which not all of it shows, comes by `settle`.
    func followAsking() {
        withObservationTracking {
            _ = mayAskForNotifications
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self, !self.closed else { return }
                self.push.askIfDue()
                self.followAsking()
            }
        }
    }

    /// The room or the thread before the person's eyes while nothing leads elsewhere; nil: none.
    var roomSeen: SeenRoom? {
        guard roomRequest == nil, way.server == nil, let chat = chatInFront, let server = navigator.path?.server,
            let reading = openRooms.model(chat)?.reading, reading.isSeen
        else { return nil }
        let isCaughtUp = account(server)?.rooms.latest.caughtUp == true
        return SeenRoom(server: server, chat: chat, showsAll: reading.showsAll && isCaughtUp)
    }

    /// What it depends on changes in many places.
    func followSeen() {
        let seen = withObservationTracking {
            roomSeen
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self, !self.closed else { return }
                self.followSeen()
            }
        }
        push.sees(seen)
    }

    /// The person has opened a notification. It goes the way of a link from outside, and of all of them the last one
    /// wins. Nothing of it is logged.
    func tapped(_ tap: DeliveredPush) {
        guard takes("notification") else { return }
        links += 1
        Task { [links] in await follow(tap, number: links) }
    }

    private func follow(_ tap: DeliveredPush, number: Int) async {
        defer {
            answered = max(answered, number)
            followRequest()
        }
        // Both may have changed before the start.
        guard await lifecycle.untilStarted(), takes("notification") else { return }
        let note = await push.note(tap.userInfo)
        let known = accounts.map(\.id).filter { !removing.contains($0) }
        // Without a target the app is only opened, and nothing moves.
        guard !closed, number > led, let note,
            let target = PushRules.target(
                account: note.accountId, room: note.roomId, thread: note.threadId, accounts: known),
            takes("notification")
        else { return }
        led = number
        lead(to: target)
    }

    /// A thread's notification opens its room.
    private func lead(to target: PushTarget) {
        var request = target.room.map { RoomRequest(server: target.account, room: $0) }
        if let request, stays(for: request) { return }
        dropRequest()
        let isKept = keepsPage(for: request)
        request?.isUnderPage = isKept
        if !isKept { turn(to: target.account) }
        guard selectedAccount?.id == target.account else { return }
        // Only the whole list tells whether the room is there.
        selectedAccount?.rooms.closeSearch()
        roomRequest = request
    }
}
