import RustketCore
import RustketKit
import SwiftUI

/// A workspace's rooms and what is open over them.
struct HomeStack: View {
    let title: TextLabel?
    let app: AppModel
    let account: AccountModel

    @Environment(\.texts) private var texts
    @AccessibilityFocusState private var onTitle: Bool
    @State private var hasLanded = false
    @State private var stop = PersonStop()

    var body: some View {
        let connection = account.said.key(account.state)
        // Nothing here may read what changes with a way to a message (`WayLine.swift`).
        PageStack(path: path) {
            RoomListScreen(app: app, account: account, onTitle: $onTitle)
                .wayLine(app, of: account)
        } page: { place in
            Group {
                switch place {
                case .chat(let chat): RoomScreen(app: app, account: account, chat: chat).id(chat)
                case .threads(let rid): ThreadListScreen(app: app, account: account, rid: rid).id(rid)
                case .account: AccountScreen(title: title, app: app, account: account)
                case .notices: NoticesScreen()
                }
            }
            .wayLine(app, of: account, at: place)
        }
        .environment(stop)
        .background { WayVoice(app: app, account: account) }
        .background { PersonOverPage(app: app, account: account, stop: stop) }
        // On screen it is seen where it was done, by ear nowhere: also when the room has gone meanwhile.
        .onChange(of: account.lastDone?.number) { heard, _ in
            let new = account.lastDones.filter { $0.number > heard ?? 0 }
            if new.count == 1 { return Say.sentence(new[0].said, in: texts) }
            // Of two announcements in one turn only one may be spoken.
            Say.words(new.map { texts.resolve($0.said) }.joined(separator: ", "), in: texts)
        }
        // A new screen begins at its title, which stands behind the menu in the bar. Once: after a page
        // VoiceOver goes back to the row by itself.
        .task(id: app.browser.isUp) {
            guard !app.browser.isUp, !hasLanded else { return }
            hasLanded = true
            onTitle = true
        }
        // The connection's one voice.
        .task(id: connection) {
            guard let wait = connection.wait else { return }
            do { try await Task.sleep(for: wait) } catch { return }
            if let sentence = account.said.next(connection) { Say.sentence(sentence, in: texts) }
        }
    }

    private var path: Binding<[HomePlace]> {
        Binding(
            // A stack that is going does not show the next workspace's places.
            get: { app.selectedAccount?.id == account.id ? app.places : [] },
            set: { app.setPath($0, for: account.id) })
    }
}
