import RustketCore
import RustketKit
import SwiftUI

/// "Notifications": the switch for every workspace, what stands in its way, and what each server says.
struct PushSection: View {
    let app: AppModel

    @Environment(\.texts) private var texts
    @Environment(\.openURL) private var openURL
    @Environment(\.dynamicTypeSize) private var textSize

    private var push: PushModel { app.push }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(verbatim: texts.resolve(L10n.settings_notifications))
                .font(.headline)
                .accessibilityAddTraits(.isHeader)
                .padding(.horizontal, 16)
            VStack(alignment: .leading, spacing: 0) {
                toggle
                if !push.isInBuild {
                    note(L10n.mobile_push_not_in_build)
                        .accessibilityIdentifier("push.missing")
                } else {
                    if let blocked = push.blocked { barrier(blocked) }
                    ForEach(app.pushAccounts) { account in
                        Divider().padding(.leading, 16)
                        lines(of: account)
                    }
                }
            }
            .background(Color(.secondarySystemGroupedBackground), in: .rect(cornerRadius: 20))
        }
    }

    private var toggle: some View {
        Toggle(isOn: Binding(get: { push.isOn ?? false }, set: { push.set(on: $0) })) {
            Text(verbatim: texts.resolve(L10n.mobile_push_switch))
                .whole()
                .padding(.vertical, 12)
                .frame(minHeight: 44)
        }
        .toggleStyle(SwitchBelowWords(isBelow: textSize.isAccessibilitySize))
        // Until it is read.
        .disabled(push.isOn == nil || !push.isInBuild)
        .padding(.horizontal, 16)
        // By ear the whole row is the switch, not its words alone.
        .contentShape(.accessibility, .rect)
        .accessibilityIdentifier("push.switch")
    }

    private func barrier(_ sentence: LocalizedText) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            note(sentence)
                .accessibilityIdentifier("push.blocked")
            SecondaryButton(label: L10n.mobile_push_open_system) {
                if let settings = URL(string: UIApplication.openNotificationSettingsURLString) { openURL(settings) }
            }
            .accessibilityIdentifier("push.settings")
            .padding(.horizontal, 16)
            .padding(.bottom, 16)
        }
    }

    private func note(_ sentence: LocalizedText) -> some View {
        Text(verbatim: texts.resolve(sentence))
            .font(.subheadline)
            .foregroundStyle(Color(.secondaryText))
            .whole()
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.bottom, 12)
    }

    private func lines(of account: AccountModel) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: app.label(account)).whole()
            ForEach(push.lines(of: account), id: \.key) { line in
                Text(verbatim: texts.resolve(line))
                    .font(.subheadline)
                    .foregroundStyle(Color(.secondaryText))
                    .whole()
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("push.account.\(account.id)")
    }
}

/// The system's switch. At the largest text it stands below its words, which beside it break inside a word.
private struct SwitchBelowWords: ToggleStyle {
    let isBelow: Bool

    /// One view that is only laid out otherwise: the words stay the same element when the text size changes.
    func makeBody(configuration: Configuration) -> some View {
        let layout =
            isBelow
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 8))
        layout {
            configuration.label
                .frame(maxWidth: .infinity, alignment: .leading)
            toggle(configuration)
                .labelsHidden()
                .padding(.bottom, isBelow ? 12 : 0)
        }
        .accessibilityRepresentation { toggle(configuration) }
    }

    private func toggle(_ configuration: Configuration) -> some View {
        Toggle(isOn: configuration.$isOn) { configuration.label }.toggleStyle(.switch)
    }
}
