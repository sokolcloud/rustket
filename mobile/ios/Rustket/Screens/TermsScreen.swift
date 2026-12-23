import RustketCore
import RustketKit
import SwiftUI

/// The terms of use, alone in the window until they are accepted.
struct TermsScreen: View {
    let title: TextLabel?
    let terms: TermsModel

    @Environment(\.texts) private var texts
    /// How often "I agree" was tapped: the same failure again is a change, too.
    @State private var tries = 0

    private struct Seen: Equatable {
        let tries: Int
        let state: TermsState
    }

    var body: some View {
        ScreenColumn {
            VStack(alignment: .leading, spacing: 12) {
                ScreenTitle(title: title)
                    .accessibilityIdentifier("terms.title")
                Text(verbatim: texts.resolve(L10n.legal_terms_intro))
            }
            VStack(alignment: .leading, spacing: 20) {
                TermsPoint(symbol: "pencil", text: L10n.legal_terms_point_content)
                TermsPoint(symbol: "flag", text: L10n.mobile_terms_point_moderation)
                TermsPoint(symbol: "eye.slash", text: L10n.mobile_terms_point_tools)
                TermsPoint(symbol: "lock", text: L10n.mobile_terms_point_privacy)
            }
            TermsLinks(links: legalLinks())
            VStack(alignment: .leading, spacing: 12) {
                if terms.state.failed {
                    ErrorLine(sentence: L10n.mobile_terms_save_failed)
                        .accessibilityIdentifier("terms.failed")
                }
                SubmitButton(
                    label: L10n.legal_terms_accept, busyLabel: L10n.mobile_settings_saving,
                    busy: terms.state.saving
                ) {
                    tries += 1
                    terms.accept()
                }
                .accessibilityIdentifier("terms.agree")
            }
        }
        .onChange(of: Seen(tries: tries, state: terms.state)) { old, new in
            let sentence = SpokenRules.failedSave(from: old.state, to: new.state, retried: old.tries != new.tries)
            if let sentence { Say.sentence(sentence, in: texts) }
        }
    }
}

/// One point of the terms; the symbol only decorates it.
private struct TermsPoint: View {
    let symbol: String
    let text: LocalizedText

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize
    @ScaledMetric(relativeTo: .title2) private var symbolWidth = 32

    var body: some View {
        // Beside a symbol of the largest sizes no room is left for the words.
        let layout =
            textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 12))
        layout {
            Image(systemName: symbol)
                .font(.title2)
                .foregroundStyle(.tint)
                .frame(width: textSize.isAccessibilitySize ? nil : symbolWidth)
                .accessibilityHidden(true)
            Text(verbatim: texts.resolve(text))
        }
    }
}

/// The whole texts, in the browser.
private struct TermsLinks: View {
    let links: LegalLinks

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        // Links of several lines each would read as one.
        VStack(alignment: .leading, spacing: textSize.isAccessibilitySize ? 24 : 0) {
            link(L10n.legal_terms_full, links.terms)
                .accessibilityIdentifier("terms.full")
            link(L10n.legal_privacy, links.privacy)
                .accessibilityIdentifier("terms.privacy")
        }
    }

    @ViewBuilder
    private func link(_ label: LocalizedText, _ address: String) -> some View {
        if let url = URL(string: address) {
            Link(destination: url) {
                Text(verbatim: texts.resolve(label))
                    .multilineTextAlignment(.leading)
                    .frame(minWidth: 44, minHeight: 44, alignment: .leading)
                    .contentShape(.rect)
            }
        }
    }
}
