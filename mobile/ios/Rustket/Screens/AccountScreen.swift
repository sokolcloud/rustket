import RustketCore
import RustketKit
import SwiftUI

/// "My account", over the rooms: who is signed in where, the connection, and the ways out.
struct AccountScreen: View {
    let title: TextLabel?
    let app: AppModel
    let account: AccountModel

    @Environment(\.texts) private var texts
    @Environment(\.notices) private var notices

    var body: some View {
        ScreenColumn(background: Color(.systemGroupedBackground), underBar: true) {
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
            if app.showsSecretsInMemory { SecretsInMemoryLine() }
            EncryptionSection(app: app, account: account)
            ReadRuleChoice(rule: app.readRule)
            PushSection(app: app)
            Text(verbatim: texts.resolve(L10n.mobile_room_only_reading))
                .font(.footnote)
                .foregroundStyle(Color(.secondaryText))
                .accessibilityIdentifier("home.missing")
            if notices != nil { NoticesLine { app.openNotices() } }
            VStack(spacing: 12) {
                LogoutButton(app: app, account: account)
                SecondaryButton(label: L10n.status_menu_remove_server, role: .destructive) {
                    app.leave.ask(.remove, serverId: account.id)
                }
                .accessibilityIdentifier("home.remove")
            }
            AppVersionLine()
        }
        .navigationTitle(Text(verbatim: texts.resolve(L10n.account_title)))
        .navigationBarTitleDisplayMode(.inline)
    }

    private var person: some View {
        let who = Labels.who(account.state.me, account.info)
        return HStack(spacing: 12) {
            Avatar(name: who ?? app.label(account), kind: .direct, address: account.state.me?.avatarUrl ?? "")
            names(who)
        }
    }

    private func names(_ who: String?) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if let who {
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

/// Which build of the app this is, for a report. A long press copies it.
private struct AppVersionLine: View {
    var body: some View {
        Text(verbatim: AppVersion.line(Bundle.main.infoDictionary ?? [:]))
            .font(.footnote)
            .foregroundStyle(Color(.secondaryText))
            .textSelection(.enabled)
            .frame(maxWidth: .infinity)
            .accessibilityIdentifier("home.build")
    }
}

/// The connection and what the app loads, with the seconds until the next try.
private struct ConnectionCard: View {
    let account: AccountModel

    @Environment(\.texts) private var texts
    @State private var now = ContinuousClock.now

    private struct Count: Hashable {
        let since: ContinuousClock.Instant
        let runs: Bool
    }

    private var counts: Bool {
        if case .retrying = account.state.sync { return true }
        if case .reconnecting(_, .some, _) = account.state.connection { return true }
        return false
    }

    var body: some View {
        // A state may be newer than `now`: no time has passed then.
        let connection = account.connectionLine(at: now)
        VStack(alignment: .leading, spacing: 12) {
            StatusLines(line: connection)
                .accessibilityIdentifier("home.connection")
            if connection.retry {
                SecondaryButton(label: L10n.connection_retry) { account.retryConnection(in: texts) }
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
