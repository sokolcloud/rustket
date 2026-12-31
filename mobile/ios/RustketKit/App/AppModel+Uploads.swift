import Observation
import RustketCore

/// The files on their way, as far as they concern more than one page.
extension AppModel {
    /// Files are on their way or wait, on any account: the app asks the system for time when it goes to the background. When
    /// that time ends nothing has failed because of it: the lists of the core say later what is so.
    /// Also those that a sheet hands to the core just now.
    public var hasUploads: Bool {
        !closed && accounts.contains { $0.state.uploadsActive > 0 || $0.sendsFiles }
    }

    /// Of all accounts, as the core has it now.
    public var uploadsActive: Int {
        closed ? 0 : accounts.reduce(0) { $0 + Int($1.uploadsSummary()?.active ?? 0) }
    }

    /// Ends when no file is on its way any more, or the app's model, or the task that asks.
    public func uploadsAreOver() async {
        while hasUploads, !Task.isCancelled {
            let change = First<Void>()
            withObservationTracking {
                _ = hasUploads
            } onChange: {
                Task { @MainActor in change.come(()) }
            }
            uploadWaits.append(change)
            await withTaskCancellationHandler {
                await change.came()
            } onCancel: {
                Task { @MainActor in change.come(()) }
            }
            uploadWaits.removeAll { $0 === change }
        }
    }

    /// The button of a message (`ShownMessage.button`): its room or thread opens, wherever the person is.
    public func show(_ message: ShownMessage) {
        guard let target = message.target, account(target.account) != nil, !removing.contains(target.account) else {
            return messages.close(message.id)
        }
        // While a sign-in is in the browser it leads nowhere, and stays.
        guard takes("message") else { return }
        messages.close(message.id)
        // As a link that has been looked at.
        links += 1
        (answered, led) = (links, links)
        lead(to: target)
        followRequest()
    }

    func uploadFailed(_ chat: Chat, of id: String) {
        guard !closed, !removing.contains(id), let account = account(id) else { return }
        // Its own strip shows it.
        guard !(navigator.path?.server == id && places.last == .chat(chat)) else { return }
        let sentence = L10n.mobile_notice_upload_failed
        let name = account.rooms.latest.sections.lazy.flatMap(\.rooms).first { $0.rid == chat.rid }?.name
        messages.post(
            name.map { L10n.mobile_notice_in_room(room: named($0, of: id), text: sentence) } ?? sentence,
            target: PushTarget(account: id, room: chat.rid, thread: chat.thread))
    }
}
