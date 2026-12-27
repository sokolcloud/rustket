import RustketCore
import RustketKit
import SwiftUI

/// "Add a workspace": the address, the server that was found there, and adding it.
struct AddServerScreen: View {
    let title: TextLabel?
    let app: AppModel
    /// There is a workspace to go back to.
    let cancellable: Bool

    @Environment(\.texts) private var texts
    @FocusState private var typing: Bool
    /// Where VoiceOver is sent when the button under it goes away.
    @AccessibilityFocusState private var stop: SpokenRules.Stop?
    /// VoiceOver is sent to what a link asks for.
    @AccessibilityFocusState private var atNotice: Bool
    /// How often "Connect" was used: the same error again is a change, too.
    @State private var tries = 0

    private struct Seen: Equatable {
        let tries: Int
        let phase: AddServerPhase
        let notice: LocalizedText?
    }

    private var model: AddServerModel { app.addServer }

    /// What is scrolled to.
    private enum Part { case notice, form, field, error, card }

    var body: some View {
        ScrollViewReader { scroll in
            ScreenColumn(background: Color(.systemGroupedBackground)) {
                VStack(alignment: .leading, spacing: 8) {
                    ScreenTitle(title: title)
                        .accessibilityIdentifier("addServer.title")
                    if !isFound { Text(verbatim: texts.resolve(L10n.add_server_subtitle)) }
                }
                // One branch for the form: in one of its own for the probe the button would be another
                // view, and VoiceOver and a keyboard would lose their place.
                if case .found(let info, let adding) = model.phase {
                    found(info, adding: adding)
                } else {
                    if let notice = model.linkNotice {
                        SymbolLine(symbol: "info.circle.fill", text: texts.resolve(notice), color: .primary)
                            .accessibilityElement(children: .combine)
                            .accessibilityIdentifier("addServer.notice")
                            .accessibilityFocused($atNotice)
                            .id(Part.notice)
                    }
                    form(error: error, probing: model.phase == .probing)
                        .modifier(
                            ScrollToTyped(
                                part: typing ? Part.form : nil, field: typing ? Part.field : nil, scroll: scroll))
                }
            }
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: Seen(tries: tries, phase: model.phase, notice: model.linkNotice)) { old, new in
                if new.notice != nil, new.notice != old.notice {
                    // A link came while this screen was there: what it changed begins here.
                    Task { atNotice = true }
                    withAnimation { scroll.scrollTo(Part.notice, anchor: .top) }
                } else {
                    follow(SpokenRules.next(from: old.phase, to: new.phase))
                    show(new.phase, scroll)
                }
            }
        }
    }

    // The address

    private func form(error: LocalizedText?, probing: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                AddressField(
                    address: Binding(get: { model.address }, set: { model.setAddress($0) }),
                    typing: $typing, submit: { connect(byReturnKey: true) }
                )
                .disabled(probing)
                .accessibilityIdentifier("addServer.address")
                .accessibilityFocused($stop, equals: .field)
                .part(Part.field)
                if let error {
                    ErrorLine(sentence: error)
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("addServer.error")
                        .accessibilityFocused($stop, equals: .error)
                        .id(Part.error)
                }
                // The field has it as its hint.
                Text(verbatim: texts.resolve(L10n.add_server_url_help))
                    .font(.footnote)
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityHidden(true)
                SubmitButton(
                    label: L10n.add_server_connect, busyLabel: L10n.mobile_add_server_probing,
                    busy: probing, enabled: !isBlank
                ) {
                    connect(byReturnKey: false)
                }
                .accessibilityIdentifier("addServer.connect")
                .padding(.top, 8)
            }
            // Room between the button and the keyboard, or "Cancel".
            .padding(.bottom, 12)
            .part(Part.form)
            if probing || cancellable {
                SecondaryButton(label: L10n.add_server_cancel) {
                    if probing { model.back() } else { app.back() }
                }
                .accessibilityIdentifier("addServer.cancel")
            }
        }
    }

    private var error: LocalizedText? {
        if case .edit(let error, _) = model.phase { error } else { nil }
    }

    private var isFound: Bool {
        if case .found = model.phase { true } else { false }
    }

    private var isBlank: Bool { model.address.allSatisfy(\.isWhitespace) }

    private func connect(byReturnKey: Bool) {
        typing = false
        tries += 1
        model.probe()
        // The button that says so is under the finger only when it was tapped.
        if byReturnKey, model.phase == .probing { Say.sentence(L10n.mobile_add_server_probing, in: texts) }
    }

    // The server found there

    @ViewBuilder
    private func found(_ info: ServerCandidateInfo, adding: Bool) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: info.siteName)
                .font(.title2.bold())
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("addServer.found")
                .accessibilityFocused($stop, equals: .found)
            AddressText(address: info.url)
            Text(
                verbatim: texts.resolve(
                    info.version.map { L10n.mobile_add_server_version(version: $0) }
                        ?? L10n.mobile_add_server_version_unknown)
            )
            .font(.subheadline)
            .foregroundStyle(Color(.secondaryText))
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(16)
        .background(Color(.secondarySystemGroupedBackground), in: .rect(cornerRadius: 20))
        .id(Part.card)
        VStack(alignment: .leading, spacing: 12) {
            if let existing = info.existingServerId {
                let sentence = texts.resolve(L10n.add_server_duplicate)
                SymbolLine(symbol: "info.circle.fill", text: sentence, color: .primary)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(SpokenRules.about(info.siteName, sentence))
                    .accessibilityIdentifier("addServer.duplicate")
                    .accessibilityFocused($stop, equals: .duplicate)
                    .padding(.bottom, 4)
                SubmitButton(label: L10n.mobile_add_server_open_existing) { app.select(existing) }
                    .accessibilityIdentifier("addServer.open")
            } else {
                SubmitButton(
                    label: L10n.deeplink_add_server_confirm, busyLabel: L10n.mobile_settings_saving, busy: adding
                ) {
                    model.add()
                }
                .accessibilityIdentifier("addServer.add")
            }
            if !adding {
                SecondaryButton(label: L10n.login_back) { model.back() }
                    .accessibilityIdentifier("addServer.back")
            }
        }
    }

    // After a change

    private func follow(_ next: SpokenRules.Next?) {
        switch next {
        case .go(let place)?:
            // The place may only appear with this change.
            Task { stop = place }
        case .say(let sentence)?:
            Say.sentence(sentence, in: texts)
        case nil:
            break
        }
    }

    /// Brings the answer into view, where it does not all fit at a large text size.
    private func show(_ phase: AddServerPhase, _ scroll: ScrollViewProxy) {
        switch phase {
        case .edit(error: .some, _): withAnimation { scroll.scrollTo(Part.error) }
        case .found(_, adding: false): withAnimation { scroll.scrollTo(Part.card, anchor: .top) }
        default: break
        }
    }
}

private struct AddressField: View {
    @Binding var address: String
    let typing: FocusState<Bool>.Binding
    let submit: () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        FieldRow(name: L10n.add_server_url_label) {
            typing.wrappedValue = true
        } field: {
            TextField(text: $address, prompt: Text(verbatim: texts.resolve(L10n.add_server_url_placeholder))) {
                Text(verbatim: texts.resolve(L10n.add_server_url_label))
            }
            .keyboardType(.URL)
            .textContentType(.URL)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .submitLabel(.go)
            .focused(typing)
            .onSubmit(submit)
            .accessibilityLabel(Text(verbatim: texts.resolve(L10n.add_server_url_label)))
            .accessibilityHint(Text(verbatim: texts.resolve(L10n.add_server_url_help)))
        }
    }
}
