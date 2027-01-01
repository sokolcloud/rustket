import RustketCore
import RustketKit
import SwiftUI

/// "Room list display": how the lists of all workspaces are sorted and named. Each change holds at once.
struct DisplaySheet: View {
    let prefs: RoomPrefsModel

    @Environment(\.texts) private var texts
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    toggle(L10n.settings_group_by_type, \.groupsByType)
                        .accessibilityIdentifier("display.group-by-type")
                    toggle(L10n.settings_unread_on_top, \.unreadFirst)
                        .accessibilityIdentifier("display.unread-first")
                }
                choices(L10n.sidebar_menu_sort, PrefsRules.sorts, \.order, text: PrefsRules.text, id: Self.id)
                choices(L10n.settings_names, PrefsRules.names, \.names, text: PrefsRules.text, id: Self.id)
            }
            .passesUnderBar()
            .navigationTitle(Text(verbatim: texts.resolve(L10n.mobile_rooms_view_title)))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button {
                        dismiss()
                    } label: {
                        Text(verbatim: texts.resolve(L10n.app_close))
                    }
                    .accessibilityIdentifier("display.close")
                }
            }
        }
        // The rooms behind it show what a choice does. Half a screen of the largest text has no whole choice.
        .presentationDetents(textSize.isAccessibilitySize ? [.large] : [.medium, .large])
    }

    private func toggle(_ name: LocalizedText, _ field: WritableKeyPath<RoomListPrefs, Bool>) -> some View {
        Toggle(isOn: binding(field, else: false)) { Text(verbatim: texts.resolve(name)) }
    }

    /// One of several, each with a row of its own.
    private func choices<Choice: Hashable>(
        _ name: LocalizedText, _ all: [Choice], _ field: WritableKeyPath<RoomListPrefs, Choice>,
        text: @escaping (Choice) -> LocalizedText, id: @escaping (Choice) -> String
    ) -> some View {
        Section {
            Picker(selection: binding(field, else: all[0])) {
                ForEach(all, id: \.self) { choice in
                    Text(verbatim: texts.resolve(text(choice)))
                        .accessibilityIdentifier(id(choice))
                }
            } label: {
                Text(verbatim: texts.resolve(name))
            }
            .pickerStyle(.inline)
            .labelsHidden()
        } header: {
            Text(verbatim: texts.resolve(name))
        }
    }

    /// The sheet opens only once the choices are read.
    private func binding<Value>(
        _ field: WritableKeyPath<RoomListPrefs, Value>, else unread: Value
    ) -> Binding<Value> {
        Binding(
            get: { prefs.prefs?[keyPath: field] ?? unread },
            set: { value in prefs.set { $0[keyPath: field] = value } })
    }

    static func id(_ sort: RoomSort) -> String {
        switch sort {
        case .activity: return "display.newest"
        case .activityAsc: return "display.oldest"
        case .alphabetical: return "display.alphabetical"
        }
    }

    static func id(_ names: NameMode) -> String {
        switch names {
        case .server: return "display.server-names"
        case .real: return "display.real-names"
        case .usernames: return "display.usernames"
        }
    }
}
