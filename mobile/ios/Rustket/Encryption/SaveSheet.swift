import RustketCore
import RustketKit
import SwiftUI

/// The person is shown the encryption password that this phone made, and says that it is saved. `KeysOver` asks once more.
struct SaveSheet: View, Unprinted {
    let model: SaveModel
    /// The password goes when the app ends.
    let isInMemory: @MainActor () -> Bool
    let close: () -> Void

    /// What has come last, and is brought into sight.
    private enum Said: Hashable {
        case unread(Int)
        case unsaved(Int)
        case copied(Int)
        case pictured(Int)
    }

    @Environment(\.texts) private var texts
    @Environment(\.isSceneCaptured) private var isCaptured
    @State private var said: Said?
    @State private var rests = false
    /// Of the words, for the empty box while they are away; before they were there about three lines.
    @State private var height: CGFloat?
    @ScaledMetric(relativeTo: .body) private var first: CGFloat = 66

    var body: some View {
        SheetFrame(closes: model.mayClose, closeId: "save.close", close: close) {
            ScrollViewReader { scroll in
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        // The bar would cut it.
                        Text(verbatim: texts.resolve(L10n.e2e_save_password_title))
                            .font(.title2.bold())
                            .whole()
                            .accessibilityAddTraits(.isHeader)
                        Text(verbatim: texts.resolve(L10n.e2e_save_password_body)).whole()
                        if isInMemory() {
                            memory
                        } else {
                            Text(verbatim: texts.resolve(L10n.mobile_e2e_only_here))
                                .whole()
                                .accessibilityIdentifier("save.here")
                        }
                        words(scroll)
                        copy(scroll)
                        buttons(scroll)
                    }
                    .frame(maxWidth: 560, alignment: .leading)
                    .padding(20)
                    .frame(maxWidth: .infinity)
                }
                .brings(said, scroll)
            }
        }
        .background {
            SceneFront { model.seen($0) }.accessibilityHidden(true)
        }
        .onChange(of: isCaptured, initial: true) { _, isCaptured in model.hides(isCaptured) }
        .onChange(of: model.unread) { _, new in if let new { tell(new, .unread(new.number)) } }
        .onChange(of: model.unsaved) { _, new in if let new { tell(new, .unsaved(new.number)) } }
        .onChange(of: model.copies) { _, number in
            said = .copied(number)
            Say.sentence(L10n.e2e_copied, in: texts)
        }
        .onChange(of: model.pictures) { _, number in
            said = .pictured(number)
            Say.sentence(L10n.mobile_e2e_screenshot_taken, in: texts)
        }
        // A second tap would try the same once more.
        .rests($rests, afterChangeOf: model.isBusy) { $0 }
    }

    private func tell(_ failure: SaveModel.Failure, _ said: Said) {
        self.said = said
        Say.words([failure.text, failure.why].map(texts.resolve).joined(separator: " "), in: texts)
    }

    /// Only the newest one: there is one place that comes into sight.
    @ViewBuilder
    private func line(_ one: Said, _ scroll: ScrollViewProxy, @ViewBuilder _ content: () -> some View) -> some View {
        if said == one { content().comesIntoSight(scroll) } else { content() }
    }

    private var memory: some View {
        VStack(alignment: .leading, spacing: 8) {
            SecretsInMemoryLine(identifier: "save.memory")
            Text(verbatim: texts.resolve(L10n.mobile_composer_kept_until_closed))
                .fontWeight(.semibold)
                .whole()
                .accessibilityIdentifier("save.memory.goes")
        }
    }

    @ViewBuilder
    private func words(_ scroll: ScrollViewProxy) -> some View {
        Group {
            if let secret = model.secret {
                SecretWords(
                    secret: secret, id: "save.words", measured: { height = $0 }, inSight: model.inSight,
                    pictured: model.pictured
                ) { model.seen(false) }
            } else {
                Color.clear.accessibilityHidden(true)
            }
        }
        .frame(maxWidth: .infinity, minHeight: height ?? first, alignment: .topLeading)
        .padding(12)
        .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 12))
        if let waits = model.waits { grey(waits).accessibilityIdentifier("save.waits") }
        if let unread = model.unread {
            line(.unread(unread.number), scroll) { failed(unread).accessibilityIdentifier("save.unread") }
            SecondaryButton(label: L10n.e2e_retry, action: model.readAgain)
                .accessibilityIdentifier("save.again")
        }
        if model.pictures > 0 {
            line(.pictured(model.pictures), scroll) {
                SymbolLine(
                    symbol: "exclamationmark.triangle.fill", text: texts.resolve(L10n.mobile_e2e_screenshot_taken),
                    color: Color(.errorText)
                )
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("save.pictured")
            }
        }
    }

    @ViewBuilder
    private func copy(_ scroll: ScrollViewProxy) -> some View {
        grey(L10n.mobile_e2e_copy_stays).accessibilityIdentifier("save.stays")
        SecondaryButton(label: L10n.e2e_copy, enabled: model.takesTap) {
            if let words = model.copy() { Clipboard.put(words, lasts: SaveModel.copyLasts) }
        }
        .accessibilityIdentifier("save.copy")
        if model.isCopied {
            line(.copied(model.copies), scroll) {
                grey(L10n.e2e_copied).accessibilityIdentifier("save.copied")
            }
        }
    }

    @ViewBuilder
    private func buttons(_ scroll: ScrollViewProxy) -> some View {
        if let unsaved = model.unsaved {
            line(.unsaved(unsaved.number), scroll) { failed(unsaved).accessibilityIdentifier("save.unsaved") }
        }
        SubmitButton(
            label: model.unsaved == nil ? L10n.e2e_i_saved : L10n.e2e_retry, busyLabel: L10n.mobile_settings_saving,
            busy: model.isBusy, enabled: model.takesSaved && !rests
        ) {
            if !rests { model.saved() }
        }
        .accessibilityIdentifier("save.done")
        SecondaryButton(label: L10n.e2e_later, enabled: model.mayClose, action: close)
            .accessibilityIdentifier("save.later")
    }

    private func failed(_ failure: SaveModel.Failure) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ErrorLine(sentence: failure.text)
            grey(failure.why)
        }
        .accessibilityElement(children: .combine)
    }

    private func grey(_ text: LocalizedText) -> some View {
        Text(verbatim: texts.resolve(text))
            .font(.subheadline)
            .foregroundStyle(Color(.secondaryText))
            .whole()
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}
