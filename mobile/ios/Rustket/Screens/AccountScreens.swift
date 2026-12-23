import RustketCore
import RustketKit
import SwiftUI

/// From the removal's begin until the next workspace takes its place.
struct RemovingScreen: View {
    let title: TextLabel?
    let app: AppModel

    var body: some View {
        ScreenColumn(background: Color(.systemGroupedBackground)) {
            WorkspaceHead(app: app) {
                ScreenTitle(title: title)
                    .accessibilityIdentifier("account.title")
            }
            BusyLine(sentence: L10n.mobile_details_busy)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("account.removing")
        }
    }
}

/// A saved account reads its token, normally in milliseconds; the sentence is the title.
struct RestoringScreen: View {
    let title: TextLabel?
    let app: AppModel
    let account: AccountModel

    @State private var offersLogout = false

    var body: some View {
        ScreenColumn(background: Color(.systemGroupedBackground)) {
            SentenceHead(title: title, app: app, account: account)
            ProgressView()
                .controlSize(.large)
                .frame(maxWidth: .infinity)
                .accessibilityHidden(true)
            // The way out when the keychain does not answer.
            if offersLogout { LogoutButton(app: app, account: account) }
        }
        .task(id: account.id) {
            do { try await Task.sleep(for: RestoreRules.logoutAfter) } catch { return }
            offersLogout = true
        }
    }
}

/// The token is there but the keychain cannot be read yet: before the first unlock after a restart of
/// the phone.
struct WaitingForSecretsScreen: View {
    let title: TextLabel?
    let app: AppModel
    let account: AccountModel
    let retry: () -> Void

    var body: some View {
        ScreenColumn(background: Color(.systemGroupedBackground)) {
            SentenceHead(title: title, app: app, account: account)
            VStack(spacing: 12) {
                SubmitButton(label: L10n.login_retry, action: retry)
                    .accessibilityIdentifier("account.retry")
                LogoutButton(app: app, account: account)
            }
        }
    }
}

/// The account stopped after an error. The core refuses a sign-out here; the menu removes the workspace.
struct FailedScreen: View {
    let title: TextLabel?
    let app: AppModel
    let account: AccountModel
    let retry: () -> Void

    var body: some View {
        ScreenColumn(background: Color(.systemGroupedBackground)) {
            SentenceHead(title: title, app: app, account: account)
            SubmitButton(label: L10n.login_retry, action: retry)
                .accessibilityIdentifier("account.retry")
        }
    }
}

/// A sentence as the title, and under it the workspace it is about.
private struct SentenceHead: View {
    let title: TextLabel?
    let app: AppModel
    let account: AccountModel

    var body: some View {
        WorkspaceHead(app: app) {
            VStack(alignment: .leading, spacing: 8) {
                ScreenTitle(title: title, font: .title3.bold())
                    .accessibilityIdentifier("account.title")
                Text(verbatim: app.label(account))
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityIdentifier("account.workspace")
            }
            // The first line stands beside the middle of the menu's symbol.
            .padding(.top, 10)
        }
    }
}

struct LogoutButton: View {
    let app: AppModel
    let account: AccountModel

    var body: some View {
        SecondaryButton(
            label: L10n.status_menu_logout, busyLabel: L10n.mobile_account_signing_out, busy: account.signingOut
        ) {
            app.leave.ask(.signOut, serverId: account.id)
        }
        .accessibilityIdentifier("home.signOut")
    }
}

/// The keychain cannot be used: the sign-in ends with the app.
struct SecretsInMemoryLine: View {
    var identifier = "workspace.memory"

    @Environment(\.texts) private var texts

    var body: some View {
        SymbolLine(
            symbol: "exclamationmark.triangle.fill", text: texts.resolve(L10n.mobile_login_secrets_memory),
            color: .primary
        )
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(identifier)
    }
}
