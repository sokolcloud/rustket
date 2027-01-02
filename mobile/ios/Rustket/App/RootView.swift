import RustketCore
import RustketKit
import SwiftUI

struct RootView: View {
    let launch: Launch

    var body: some View {
        Group {
            switch launch.state {
            case .running(let app, let pictures):
                ScreenView(app: app, pictures: pictures)
                    .modifier(SceneLifecycle(app: app))
                    .onOpenURL { app.handleLink($0.absoluteString) }
            case .failed(let sentence):
                StartFailedScreen(title: .localized(text: sentence)) { launch.retry() }
            case .withoutCore:
                #if DEBUG
                    if let host = LaunchOptions.current.writing {
                        WritingTrial(host: host)
                    } else {
                        Color(.systemBackground)
                    }
                #else
                    Color(.systemBackground)
                #endif
            }
        }
        .environment(\.texts, launch.texts)
        // Also when it failed again, with the same sentence.
        .onChange(of: launch.retries) { Say.newScreen() }
    }
}

/// The one screen that `ScreenRules` decides on.
struct ScreenView: View {
    let app: AppModel
    let pictures: PictureLoaders

    @Environment(\.texts) private var texts
    /// How often "Retry" was tapped on a screen that it may lead back to: the start's, or an account's
    /// that failed or waits.
    @State private var retries = 0
    /// A new screen came under the sign-in window: VoiceOver hears of it when the window is gone.
    @State private var unsaid = false
    @State private var keysStop = KeysStop()

    private struct Seen: Equatable {
        let place: SpokenRules.Place
        let retries: Int
    }

    var body: some View {
        let screen = app.screen
        let account = app.selectedAccount
        let title = SpokenRules.title(
            screen, workspace: account.map(app.label), site: account?.state.login?.siteName)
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
            case .removing, .restoring, .waitingForSecrets, .login, .home, .failed:
                if let account {
                    // What was typed for one workspace never stays for another.
                    WorkspaceScreens(screen: screen, title: title, app: app, account: account) {
                        retries += 1
                        account.reconnect()
                    }
                    .id(account.id)
                    .environment(\.avatars, PictureSource(loader: pictures.avatars, server: account.id))
                    .environment(\.pictures, PictureSource(loader: pictures.messages, server: account.id))
                    .environment(\.emoji, PictureSource(loader: pictures.emoji, server: account.id))
                }
            }
        }
        .onChange(of: Seen(place: SpokenRules.place(screen), retries: retries)) {
            if app.browser.isUp { unsaid = true } else { Say.newScreen() }
        }
        .onChange(of: app.browser.isUp) {
            if !app.browser.isUp, unsaid {
                unsaid = false
                Say.newScreen()
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didReceiveMemoryWarningNotification)) { _ in
            app.memoryIsShort()
            pictures.empty()
        }
        .environment(keysStop)
        .modifier(MessageBar(messages: app.messages, covered: app.browser.isUp || app.isRoomCovered))
        .environment(\.showsMessage) { [weak app] in app?.show($0) }
        .background {
            KeysOverPage(app: app, texts: texts, stop: keysStop, number: app.keysNumber)
                .accessibilityHidden(true)
                .allowsHitTesting(false)
        }
        .modifier(LeaveDialogs(app: app))
        .modifier(LinkWarningDialog(app: app))
    }
}

/// The screens of one workspace.
private struct WorkspaceScreens: View {
    let screen: Screen
    let title: TextLabel?
    let app: AppModel
    let account: AccountModel
    let retry: () -> Void

    var body: some View {
        switch screen {
        case .removing:
            RemovingScreen(title: title, app: app)
        case .restoring:
            RestoringScreen(title: title, app: app, account: account)
        case .waitingForSecrets:
            WaitingForSecretsScreen(title: title, app: app, account: account, retry: retry)
        case .login:
            LoginScreen(title: title, app: app, account: account)
        case .home:
            HomeStack(title: title, app: app, account: account)
        case .failed:
            FailedScreen(title: title, app: app, account: account, retry: retry)
        case .starting, .startFailed, .terms, .addServer:
            EmptyView()
        }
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
