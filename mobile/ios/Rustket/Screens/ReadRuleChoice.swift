import RustketCore
import RustketKit
import SwiftUI

/// "Mark rooms as read", for every workspace. It looks like the choices of `DisplaySheet`, which stand in a form.
struct ReadRuleChoice: View {
    let rule: ReadRuleModel

    @Environment(\.texts) private var texts

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: texts.resolve(L10n.mobile_settings_read_rule))
                    .font(.headline)
                    .accessibilityAddTraits(.isHeader)
                Text(verbatim: texts.resolve(L10n.mobile_settings_read_rule_scope))
                    .font(.footnote)
                    .foregroundStyle(Color(.secondaryText))
            }
            .padding(.horizontal, 16)
            VStack(spacing: 0) {
                row(L10n.mobile_settings_read_rule_on_seen, marksOnOpen: false)
                    .accessibilityIdentifier("readrule.seen")
                Divider().padding(.leading, 16)
                row(L10n.mobile_settings_read_rule_on_open, marksOnOpen: true)
                    .accessibilityIdentifier("readrule.open")
            }
            .background(Color(.secondarySystemGroupedBackground), in: .rect(cornerRadius: 20))
        }
        // Until it is read.
        .disabled(rule.marksOnOpen == nil)
    }

    private func row(_ name: LocalizedText, marksOnOpen on: Bool) -> some View {
        let isChosen = rule.marksOnOpen == on
        return Button {
            rule.set(marksOnOpen: on)
        } label: {
            HStack(spacing: 12) {
                Text(verbatim: texts.resolve(name))
                    .multilineTextAlignment(.leading)
                    .whole()
                Spacer(minLength: 0)
                // Its place is there without it: no word moves when it comes.
                Image(systemName: "checkmark")
                    .fontWeight(.semibold)
                    .foregroundStyle(.tint)
                    .opacity(isChosen ? 1 : 0)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isChosen ? .isSelected : [])
    }
}
