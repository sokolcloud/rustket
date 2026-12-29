import Observation
import RustketCore

/// Notifications: when the system's question may come, and which accounts "My account" names.
extension AppModel {
    /// The accounts of which there is something to say.
    public var pushAccounts: [AccountModel] { accounts.filter { PushRules.isIn($0.state.phase) } }

    /// The rooms are in front and nothing of ours lies over them.
    var mayAskForNotifications: Bool {
        guard !closed, openRooms.isActive, case .home = screen else { return false }
        return leave.ask == nil && warning == nil && !isSelectingText && !isInBrowser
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
}
