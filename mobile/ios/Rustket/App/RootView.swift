import RustketCore
import RustketKit
import SwiftUI

struct RootView: View {
    let launch: Launch

    var body: some View {
        Group {
            switch launch.state {
            case .running(let app):
                ScreenView(app: app)
                    .modifier(SceneLifecycle(app: app))
                    .onOpenURL { app.handleLink($0.absoluteString) }
            case .failed(let sentence):
                StartFailedScreen(title: .localized(text: sentence)) { launch.retry() }
            }
        }
        .environment(\.texts, launch.texts)
        // Also when it failed again, with the same sentence.
        .onChange(of: launch.retries) { Say.newScreen() }
    }
}

/// The one screen that `ScreenRules` decides on.
private struct ScreenView: View {
    let app: AppModel
    /// How often the failed start was tried again: when it fails at once, the screen is the same.
    @State private var retries = 0

    private struct Seen: Equatable {
        let place: SpokenRules.Place
        let retries: Int
    }

    var body: some View {
        let screen = app.screen
        let title = SpokenRules.title(screen, workspace: app.selectedAccount?.info.name)
        Group {
            switch screen {
            case .starting:
                StartingScreen(title: title)
            case .startFailed:
                StartFailedScreen(title: title) {
                    retries += 1
                    app.lifecycle.retryStart()
                }
            case .terms:
                TermsScreen(title: title, terms: app.terms)
            case .addServer(let cancellable):
                AddServerScreen(title: title, app: app, cancellable: cancellable)
            // One branch: a change among them is no new screen.
            case .restoring, .waitingForSecrets, .login, .home, .failed:
                WorkspaceScreen(title: title, address: app.selectedAccount?.info.url)
            }
        }
        .onChange(of: Seen(place: SpokenRules.place(screen), retries: retries)) { Say.newScreen() }
    }
}

extension EnvironmentValues {
    /// The app's texts in the language it shows.
    var texts: Texts {
        get { self[TextsKey.self] }
        set { self[TextsKey.self] = newValue }
    }
}

private struct TextsKey: EnvironmentKey {
    static let defaultValue = Texts(directory: KitFiles.strings, language: .en) { _ in }
}
