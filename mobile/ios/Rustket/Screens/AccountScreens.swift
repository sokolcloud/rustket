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

private struct LogoutButton: View {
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

/// Stands where the rooms will be: who is signed in where, the connection, and the ways out.
struct HomeScreen: View {
    let title: TextLabel?
    let app: AppModel
    let account: AccountModel

    @Environment(\.texts) private var texts

    var body: some View {
        ScreenColumn(background: Color(.systemGroupedBackground)) {
            VStack(alignment: .leading, spacing: 8) {
                WorkspaceHead(app: app) {
                    ScreenTitle(title: title)
                        .accessibilityIdentifier("workspace.name")
                }
                // The title is the address when the name does not tell this workspace apart.
                if app.label(account) != account.info.url {
                    AddressText(address: account.info.url)
                        .foregroundStyle(Color(.secondaryText))
                        .accessibilityIdentifier("workspace.address")
                }
                if let version = account.info.serverVersion {
                    Text(verbatim: texts.resolve(L10n.mobile_add_server_version(version: version)))
                        .font(.subheadline)
                        .foregroundStyle(Color(.secondaryText))
                        .accessibilityIdentifier("home.version")
                }
            }
            person
            ConnectionCard(account: account)
            if app.lifecycle.secretsInMemory { SecretsInMemoryLine() }
            VStack(spacing: 12) {
                LogoutButton(app: app, account: account)
                SecondaryButton(label: L10n.status_menu_remove_server, role: .destructive) {
                    app.leave.ask(.remove, serverId: account.id)
                }
                .accessibilityIdentifier("home.remove")
            }
        }
    }

    private var person: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let who = Labels.who(account.state.me, account.info) {
                Text(verbatim: texts.resolve(L10n.mobile_home_signed_in_as(user: who)))
                    .font(.headline)
                    .accessibilityIdentifier("home.user")
            }
            if let name = account.state.me?.username ?? account.info.username {
                Text(verbatim: texts.resolve(L10n.mobile_confirm_username(username: name)))
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityIdentifier("home.username")
            }
        }
    }
}

/// The connection and what the app loads, with the seconds until the next try.
private struct ConnectionCard: View {
    let account: AccountModel

    @State private var now = ContinuousClock.now

    private struct Count: Hashable {
        let since: ContinuousClock.Instant
        let runs: Bool
    }

    private var counts: Bool {
        if case .retrying = account.state.sync { return true }
        if case .reconnecting = account.state.connection { return true }
        return false
    }

    var body: some View {
        // A state may be newer than `now`: no time has passed then.
        let connection = account.connectionLine(at: now)
        VStack(alignment: .leading, spacing: 12) {
            StatusLines(line: connection)
                .accessibilityIdentifier("home.connection")
            if connection.retry {
                SecondaryButton(label: L10n.connection_retry) { account.reconnect() }
                    .accessibilityIdentifier("home.retry")
            }
            if let sync = account.syncLine(at: now) {
                StatusLines(line: sync)
                    .accessibilityIdentifier("home.sync")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(16)
        .background(Color(.secondarySystemGroupedBackground), in: .rect(cornerRadius: 20))
        .task(id: Count(since: account.stateSince, runs: counts)) {
            now = .now
            while counts {
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
                now = .now
            }
        }
    }
}

private struct StatusLines: View {
    let line: StatusLine

    @Environment(\.texts) private var texts

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: texts.resolve(line.text))
            if let detail = line.detail {
                Text(verbatim: texts.resolve(detail))
                    .font(.subheadline)
                    .foregroundStyle(Color(.secondaryText))
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// The keychain cannot be used: the sign-in ends with the app.
struct SecretsInMemoryLine: View {
    @Environment(\.texts) private var texts

    var body: some View {
        SymbolLine(
            symbol: "exclamationmark.triangle.fill", text: texts.resolve(L10n.mobile_login_secrets_memory),
            color: .primary
        )
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("workspace.memory")
    }
}
