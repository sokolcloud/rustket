import RustketCore
import RustketKit
import SwiftUI

/// The top of every screen of a workspace: its title, and at the right the menu of the workspaces.
struct WorkspaceHead<Title: View>: View {
    let app: AppModel
    @ViewBuilder let title: Title

    var body: some View {
        // The title first: VoiceOver lands on the first element of a new screen.
        HStack(alignment: .top, spacing: 8) {
            title
                .frame(maxWidth: .infinity, alignment: .leading)
            WorkspaceMenu(app: app)
        }
    }
}

/// The workspaces, adding one, and removing the one on screen.
struct WorkspaceMenu: View {
    let app: AppModel

    @Environment(\.texts) private var texts

    var body: some View {
        let shown = app.selectedAccount?.id
        Menu {
            Section {
                ForEach(app.accounts) { account in
                    // The system draws a toggle in a menu as a line with a check mark.
                    Toggle(isOn: Binding(get: { account.id == shown }, set: { _ in app.select(account.id) })) {
                        let label = app.label(account)
                        Text(verbatim: label)
                        // The second text is the line under the first one. The label can be the address.
                        if label != account.info.url { Text(verbatim: account.info.url) }
                    }
                }
            }
            // Without symbols: beside them the words of some languages break in three.
            Section {
                Button {
                    app.openAddServer()
                } label: {
                    Text(verbatim: texts.resolve(L10n.rail_add_server))
                }
                .accessibilityIdentifier("workspaces.add")
                if let shown {
                    Button(role: .destructive) {
                        app.leave.ask(.remove, serverId: shown)
                    } label: {
                        Text(verbatim: texts.resolve(L10n.status_menu_remove_server))
                    }
                    .disabled(app.removing.contains(shown))
                    .accessibilityIdentifier("workspaces.remove")
                }
            }
        } label: {
            Image(systemName: "rectangle.stack")
                .font(.title2)
                // As the symbols of the system's bars: larger ones take the title's room.
                .dynamicTypeSize(...DynamicTypeSize.accessibility1)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .accessibilityLabel(Text(verbatim: texts.resolve(L10n.mobile_menu_workspaces)))
        .accessibilityShowsLargeContentViewer {
            Label(texts.resolve(L10n.mobile_menu_workspaces), systemImage: "rectangle.stack")
        }
        .accessibilityIdentifier("workspaces.menu")
    }
}
