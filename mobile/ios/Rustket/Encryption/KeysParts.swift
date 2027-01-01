import RustketCore
import RustketKit
import SwiftUI

/// What can be done about the encryption keys over the rooms.
struct KeysActs: Unprinted {
    var open: @MainActor () -> Void = {}
    var retry: @MainActor () -> Void = {}
    var later: @MainActor () -> Void = {}
}

/// A button of a room that opens a page about the encryption password.
struct KeysButton: Equatable, Unprinted {
    let words: LocalizedText
    let takesTap: Bool
}

extension KeysButton {
    /// Beside why nothing can be written; nil: there is nothing to open.
    @MainActor
    init?(_ header: RoomHeader?, _ keys: EncryptionModel) {
        guard let page = ComposerLine.opens(header, keys) else { return nil }
        self.init(words: EncryptionRules.action(page), takesTap: keys.takesTap)
    }
}

struct KeysButtonView: View, Unprinted {
    let button: KeysButton
    let id: String
    let act: @MainActor () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        Button(action: act) {
            Text(verbatim: texts.resolve(button.words))
                .fontWeight(.semibold)
                .whole()
                .multilineTextAlignment(.leading)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.borderless)
        .disabled(!button.takesTap)
        .accessibilityIdentifier(id)
    }
}

/// Over the rooms, as one of the list's lines.
struct EncryptionBannerView: View, Unprinted {
    let banner: EncryptionBanner
    var acts = KeysActs()

    @Environment(\.texts) private var texts

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 8) {
                words
                if banner.hasLater { cross }
            }
            if let action = banner.action {
                KeysButtonView(
                    button: KeysButton(words: action, takesTap: banner.takesTap), id: "rooms.keys.act",
                    act: banner.opens == nil ? acts.retry : acts.open
                )
                .padding(.leading, 16)
            }
        }
        .padding(.bottom, banner.action == nil ? 12 : 0)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 16))
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        // Else the first line has the size of the ground for VoiceOver.
        .accessibilityElement(children: .contain)
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 2) {
            SymbolLine(symbol: "key.fill", text: texts.resolve(banner.text), color: Color(.label))
            if let detail = banner.detail {
                Text(verbatim: texts.resolve(detail))
                    .foregroundStyle(Color(.secondaryText))
                    .whole()
            }
        }
        .font(.subheadline)
        .padding(.top, 12)
        .padding(.leading, 16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("rooms.keys")
    }

    private var cross: some View {
        let name = texts.resolve(L10n.e2e_later)
        return Button(action: acts.later) {
            Image(systemName: "xmark")
                .foregroundStyle(Color(.secondaryText))
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.borderless)
        .accessibilityLabel(Text(verbatim: name))
        .accessibilityShowsLargeContentViewer { Label(name, systemImage: "xmark") }
        .accessibilityIdentifier("rooms.keys.later")
    }
}

/// "End-to-end encryption" in "My account".
struct EncryptionSection: View {
    let app: AppModel
    let account: AccountModel

    @Environment(\.texts) private var texts

    var body: some View {
        let keys = account.encryption
        VStack(alignment: .leading, spacing: 8) {
            Text(verbatim: texts.resolve(L10n.e2e_account_title))
                .font(.headline)
                .accessibilityAddTraits(.isHeader)
                .padding(.horizontal, 16)
            VStack(alignment: .leading, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: texts.resolve(keys.words)).whole()
                    if let why = keys.row?.detail {
                        Text(verbatim: texts.resolve(why))
                            .font(.subheadline)
                            .foregroundStyle(Color(.secondaryText))
                            .whole()
                    }
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("home.keys")
                if let row = keys.row, let action = row.action {
                    SecondaryButton(label: action, enabled: row.takesTap) {
                        if row.opens == nil { keys.retry() } else { app.openKeys(of: account.id) }
                    }
                    .accessibilityIdentifier("home.keys.act")
                }
                if keys.isInsecure { InsecureLine() }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(16)
            .background(Color(.secondarySystemGroupedBackground), in: .rect(cornerRadius: 20))
        }
    }
}
