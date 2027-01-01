import RustketCore
import RustketKit
import SwiftUI

/// The person enters the encryption password.
struct UnlockSheet: View, Unprinted {
    let model: UnlockModel
    let close: () -> Void

    @Environment(\.texts) private var texts
    @State private var hold = SecretFieldHold()
    @State private var rests = false
    @State private var isShown = false

    var body: some View {
        SheetFrame(closeName: L10n.e2e_later, closeId: "unlock.later", close: close) {
            ScrollViewReader { scroll in
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        // The bar would cut it.
                        Text(verbatim: texts.resolve(L10n.e2e_enter_password_title))
                            .font(.title2.bold())
                            .whole()
                            .accessibilityAddTraits(.isHeader)
                        Text(verbatim: texts.resolve(L10n.e2e_enter_password_body)).whole()
                        if model.isInsecure { InsecureLine() }
                        field
                        if let line = model.line { ended(line).comesIntoSight(scroll) }
                        if model.isCleared {
                            grey(L10n.mobile_profile_cleared).accessibilityIdentifier("unlock.cleared")
                        }
                        SubmitButton(
                            label: L10n.e2e_enable_encryption, busyLabel: L10n.mobile_e2e_checking_password,
                            busy: model.isBusy, enabled: model.takesTap && !rests, action: unlock
                        )
                        .accessibilityIdentifier("unlock.send")
                        if let waits = model.waits { waiting(waits) }
                    }
                    .frame(maxWidth: 560, alignment: .leading)
                    .padding(20)
                    .frame(maxWidth: .infinity)
                }
                // As on the page of a report: interactively the field would scroll back to its cursor.
                .scrollDismissesKeyboard(.immediately)
                .brings(model.line, scroll)
            }
        }
        .onChange(of: model.line) { _, line in
            guard let line else { return }
            let words = [line.text, line.why, line.hint].compactMap { $0 }.map(texts.resolve)
            Say.words(words.joined(separator: " "), in: texts)
        }
        .onChange(of: model.empties) { isShown = false }
        // A second tap would check the same once more.
        .rests($rests, afterChangeOf: model.isBusy) { $0 }
    }

    private func unlock() { if !rests { model.unlock() } }

    private var field: some View {
        VStack(alignment: .leading, spacing: 4) {
            SecretFieldRow(
                name: texts.resolve(L10n.e2e_password_label), id: "unlock.field", empties: model.empties,
                isResting: model.isBusy, hold: hold, edited: { model.edit($0) }, sent: unlock)
            Button {
                isShown.toggle()
            } label: {
                let name = isShown ? L10n.mobile_profile_hide_password : L10n.mobile_profile_show_password
                Text(verbatim: texts.resolve(name))
                    .whole()
                    .multilineTextAlignment(.leading)
                    .frame(minHeight: 44)
                    .contentShape(.rect)
            }
            .buttonStyle(.borderless)
            .accessibilityIdentifier("unlock.show")
            if isShown, !model.isEmpty {
                SecretWords(secret: model.secret, id: "unlock.words") { isShown = false }
            }
        }
    }

    private func ended(_ line: UnlockModel.Line) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ErrorLine(sentence: line.text)
            ForEach([line.why, line.hint].compactMap { $0 }, id: \.key) { grey($0) }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("unlock.said")
    }

    /// Why the button is off.
    private func waiting(_ words: LocalizedText) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            grey(words)
            if let why = model.whyWaits { grey(why) }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("unlock.waits")
    }

    private func grey(_ text: LocalizedText) -> some View {
        Text(verbatim: texts.resolve(text))
            .font(.subheadline)
            .foregroundStyle(Color(.secondaryText))
            .whole()
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// The keys and the password travel without HTTPS.
struct InsecureLine: View {
    @Environment(\.texts) private var texts

    var body: some View {
        SymbolLine(
            symbol: "exclamationmark.triangle.fill", text: texts.resolve(L10n.e2e_insecure_server),
            color: Color(.errorText)
        )
        .font(.subheadline)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("keys.insecure")
    }
}
