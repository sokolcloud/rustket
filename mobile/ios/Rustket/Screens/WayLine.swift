import RustketKit
import SwiftUI

// While a link or a quote is followed. A page that comes or goes can end its way in the same frame. If the view with
// the stack read the way, SwiftUI would drop that page: "bound path tried to update multiple times per frame". So only
// these small views read it.

extension View {
    /// Under the bar of the page of `place`, over what stands there; nil: of the rooms.
    func wayLine(_ app: AppModel, of account: AccountModel, at place: HomePlace? = nil) -> some View {
        modifier(WayLine(app: app, account: account, place: place))
    }
}

extension AppModel {
    /// The places are those of the workspace on screen.
    fileprivate func isOnTheWay(in account: AccountModel) -> Bool { isOnTheWay && selectedAccount?.id == account.id }
}

private struct WayLine: ViewModifier {
    let app: AppModel
    let account: AccountModel
    let place: HomePlace?

    @Environment(\.texts) private var texts

    func body(content: Content) -> some View {
        let isShown = app.isOnTheWay(in: account) && app.places.last == place
        content.overlay(alignment: .top) {
            if isShown {
                SearchingBar(height: 3)
                    .allowsHitTesting(false)
                    .accessibilityLabel(Text(verbatim: texts.resolve(L10n.room_timeline_loading)))
                    .accessibilityIdentifier("way")
                    .transition(.identity)
            }
        }
    }
}

/// Says once for each way that it goes on, whether to a room, to its message or both. Of a short one it says nothing.
struct WayVoice: View {
    let app: AppModel
    let account: AccountModel

    @Environment(\.texts) private var texts
    @Environment(\.scenePhase) private var phase
    @State private var said = 0

    var body: some View {
        let way = app.isOnTheWay(in: account) ? app.wayNumber : nil
        Color.clear
            .accessibilityHidden(true)
            .task(id: way) {
                guard let way, way != said else { return }
                do { try await RestClock.wait(RestClock.now() + .seconds(1)) } catch { return }
                guard phase == .active else { return }
                said = way
                Say.sentence(L10n.room_timeline_loading, in: texts)
            }
    }
}
