import RustketCore
import RustketKit
import SwiftUI

/// What is told to the workspace's moderators.
struct ReportSheet: View, Unprinted {
    let report: ReportModel
    let close: () -> Void

    @Environment(\.texts) private var texts
    @State private var hold = ReportFieldHold()
    @State private var rests = false

    var body: some View {
        SheetFrame(closeName: L10n.room_timeline_cancel, closes: !report.isSending, close: close) {
            ScrollViewReader { scroll in
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        // The bar would cut a long name.
                        Text(verbatim: texts.resolve(report.title))
                            .font(.title2.bold())
                            .whole()
                            .accessibilityAddTraits(.isHeader)
                        Text(verbatim: texts.resolve(report.body)).whole()
                        field
                        if let said = report.said { line(said).comesIntoSight(scroll) }
                        SubmitButton(
                            label: L10n.room_timeline_report_send, busyLabel: L10n.mobile_report_sending,
                            busy: report.isSending, enabled: report.maySend && !rests
                        ) {
                            if hold.field?.finish() != false { report.send() }
                        }
                        .accessibilityIdentifier("report.send")
                    }
                    .frame(maxWidth: 560, alignment: .leading)
                    .padding(20)
                    .frame(maxWidth: .infinity)
                }
                // Not interactively: with each drag UIKit says anew that the keyboard has come, and the field then
                // scrolls back to its cursor. Behind a long text nobody would reach "Send".
                .scrollDismissesKeyboard(.immediately)
                .brings(report.said, scroll)
            }
        }
        // After one that failed a second tap on "Send" would send it once more.
        .rests($rests, afterChangeOf: report.isSending) { $0 }
    }

    private var field: some View {
        let name = texts.resolve(L10n.room_timeline_report_placeholder)
        return VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: name)
                .font(.subheadline)
                .whole()
                .accessibilityHidden(true)
            ReportFieldView(model: report, name: name, isReadOnly: report.isSending, hold: hold)
                .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 12))
                .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Color(.fieldBorder)) }
            if let left = report.left {
                Text(verbatim: texts.resolve(L10n.mobile_report_left(n: String(left))))
                    .font(.footnote)
                    .whole()
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityIdentifier("report.left")
            }
        }
    }

    private func line(_ said: ReportLine) -> some View {
        Group {
            if said.isUnsure {
                SymbolLine(symbol: "questionmark.circle.fill", text: texts.resolve(said.text), color: Color(.label))
            } else {
                ErrorLine(sentence: said.text)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("report.said")
    }
}
