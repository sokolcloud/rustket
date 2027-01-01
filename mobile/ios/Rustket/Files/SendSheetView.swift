import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// The sheet with the files that were chosen, over all of the room's page.
final class SendPage: HostedPage {
    /// The person has pulled it down.
    var pulledDown: () -> Void = {}
    var look = SendLook()

    override func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        pulledDown()
    }
}

/// The files that were chosen, the words with them, and "Send".
struct SendSheetView: View, Unprinted {
    let sheet: SendSheet
    let look: SendLook
    /// How a size is written.
    let sizes: RowContext?
    /// The sheet is to be closed by "Cancel" alone.
    let holds: (Bool) -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.verticalSizeClass) private var height
    /// What stands in the field: the sheet can take less of it.
    @State private var words = ""
    @FocusState private var isTyped: Bool
    /// When a file came or went: the cross of another one may stand under the finger now.
    @State private var changedAt: ContinuousClock.Instant?

    /// Else the words and the button would leave the files no room.
    private var isPinned: Bool { !textSize.isAccessibilitySize && height != .compact }

    /// A pull at the sheet would lose files or words.
    private var isHeld: Bool {
        sheet.isSending || !sheet.words.isEmpty || sheet.files.contains { $0.state != .failed }
    }

    var body: some View {
        let _ = look.follow(sheet)
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    if let note = look.note {
                        SymbolLine(symbol: "info.circle", text: texts.resolve(note), color: Color(.secondaryText))
                            .accessibilityElement(children: .combine)
                            .accessibilityIdentifier("send.note")
                    }
                    ForEach(Array(look.files.enumerated()), id: \.element.id) { index, file in
                        SendFileRow(
                            file: file, isUnderWay: look.isUnderWay(file), number: index + 1, sizes: sizes
                        ) { remove(file.id) }
                    }
                    if !isPinned { end.padding(.top, 16) }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .frame(maxWidth: 560)
                .frame(maxWidth: .infinity)
            }
            .scrollDismissesKeyboard(.interactively)
            .scrollBounceBehavior(.basedOnSize)
            .passesUnderBar()
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if isPinned {
                    end
                        .padding(.horizontal, 16)
                        .padding(.vertical, 12)
                        .frame(maxWidth: 560)
                        .frame(maxWidth: .infinity)
                        .background { Color(.systemBackground).ignoresSafeArea() }
                        .overlay(alignment: .top) { Divider() }
                }
            }
            .background { Color(.systemBackground).ignoresSafeArea() }
            .navigationTitle(Text(verbatim: texts.resolve(L10n.mobile_send_files_title)))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button {
                        sheet.close()
                    } label: {
                        Text(verbatim: texts.resolve(L10n.room_composer_cancel))
                    }
                    .disabled(look.isBusy)
                    .accessibilityIdentifier("send.cancel")
                }
            }
        }
        .onAppear { (words, changedAt) = (sheet.words, RestClock.now()) }
        .onChange(of: words) { _, new in
            if look.isLocked(sheet) {
                if new != look.words { words = look.words }
                return
            }
            sheet.type(new)
            // Not the same again: a word that is being composed would end.
            if sheet.words != new { words = sheet.words }
        }
        .onChange(of: look.words) { _, new in if new != words { words = new } }
        .onChange(of: isHeld, initial: true) { _, new in holds(new) }
        .onChange(of: look.files.map(\.id)) { changedAt = RestClock.now() }
        // Also of one that has failed before the sheet was there.
        .onChange(of: problem, initial: true) { _, new in if let new { Say.sentence(new, in: texts) } }
        .onChange(of: sheet.note, initial: true) { _, new in if let new { Say.sentence(new, in: texts) } }
    }

    /// What is told by ear: why the words, or the first file that cannot go, stay here.
    private var problem: LocalizedText? {
        sheet.wordsError ?? sizes.flatMap { sizes in sheet.files.lazy.compactMap { $0.why(in: sizes) }.first }
    }

    private func remove(_ id: Int) {
        if let changedAt, RestClock.now() - changedAt < QuestionGate.delay { return }
        look.remove(id, from: sheet)
    }

    private var end: some View {
        VStack(alignment: .leading, spacing: 12) {
            let name = Text(verbatim: texts.resolve(L10n.room_composer_upload_message_hint))
            TextField(text: $words, prompt: name.foregroundStyle(Color(.secondaryText)), axis: .vertical) { name }
                .accessibilityLabel(name)
                .lineLimit(1...FieldRules.mostLines)
                .focused($isTyped)
                .padding(.horizontal, 16)
                .padding(.vertical, 11)
                .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 22))
                .overlay { RoundedRectangle(cornerRadius: 22).stroke(Color(.fieldBorder)) }
                // All of what is drawn as the field takes the tap: its text alone is 22 points high.
                .contentShape(.rect)
                .onTapGesture { if !look.isLocked(sheet) { isTyped = true } }
                .accessibilityIdentifier("send.words")
            if let why = look.wordsError { ErrorLine(sentence: why) }
            if let warning = look.warning {
                SymbolLine(symbol: "lock.open", text: texts.resolve(warning), color: Color(.errorText))
                    .font(.footnote)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("send.warning")
            }
            // As the button is drawn: a tap that comes after a change counts for nothing.
            let tap = sheet.button
            SubmitButton(label: look.sendText, busy: look.isBusy, enabled: look.canSend) {
                if !look.isOver { sheet.send(tap) }
            }
            .accessibilityIdentifier("send.go")
        }
    }
}

private struct SendFileRow: View, Unprinted {
    let file: SheetFile
    let isUnderWay: Bool
    let number: Int
    let sizes: RowContext?
    let remove: () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    private var id: String { "send.file.\(number)" }

    var body: some View {
        HStack(alignment: textSize.isAccessibilitySize ? .top : .center, spacing: 12) {
            let layout =
                textSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8)) : AnyLayout(HStackLayout(spacing: 12))
            layout {
                SendPicture(file: file)
                words.frame(maxWidth: .infinity, alignment: .leading)
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier(id)
            if isUnderWay {
                ProgressView().frame(width: 44, height: 44)
            } else {
                Button(action: remove) {
                    Image(systemName: "xmark.circle.fill")
                        .font(.title3)
                        .imageScale(.medium)
                        .foregroundStyle(Color(.secondaryText))
                        .frame(width: 44, height: 44)
                        .contentShape(.rect)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(Text(verbatim: texts.resolve(name)))
                .accessibilityIdentifier("\(id).remove")
            }
        }
        .padding(.vertical, 4)
        .comesAtOnce()
    }

    /// Of the cross. A file that is not here yet has no name to say.
    private var name: LocalizedText {
        file.name.map { L10n.mobile_send_files_remove(name: $0) } ?? L10n.room_composer_cancel
    }

    @ViewBuilder private var words: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let name = file.name {
                Text(verbatim: name).lineLimit(3).truncationMode(.middle).accessibilityLabel(Text(verbatim: name))
            }
            if let why = sizes.flatMap(file.why) {
                ErrorLine(sentence: why).font(.footnote)
            }
            switch file.state {
            case .preparing(let share):
                grey(texts.resolve(L10n.mobile_send_files_preparing))
                if let share { ProgressView(value: share).accessibilityHidden(true) }
            case .ready:
                if let size = sizes.flatMap(file.size) { grey(size) }
            case .failed: EmptyView()
            }
        }
    }

    private func grey(_ text: String) -> some View {
        Text(verbatim: text).whole().font(.footnote).foregroundStyle(Color(.secondaryText))
    }
}

/// The file itself as a small picture, or a symbol for what it is.
private struct SendPicture: View, Unprinted {
    let file: SheetFile

    @Environment(\.displayScale) private var scale
    @State private var picture: UIImage?

    private static let side: CGFloat = 56

    var body: some View {
        ZStack {
            if let picture {
                Image(uiImage: picture)
                    .resizable()
                    .scaledToFill()
                    .accessibilityIgnoresInvertColors()
            } else {
                Image(systemName: file.symbol.symbol)
                    .resizable()
                    .scaledToFit()
                    .frame(width: 26, height: 26)
                    .foregroundStyle(Color(.secondaryText))
            }
        }
        .frame(width: Self.side, height: Self.side)
        .background(Color(.secondarySystemBackground))
        .clipShape(.rect(cornerRadius: 10))
        .accessibilityHidden(true)
        .task(id: file.picture) {
            guard let url = file.picture else {
                picture = nil
                return
            }
            // Its longer side: a wide one is a little coarse, and takes no more memory than any other.
            picture = await Pictures.small(url, pixels: Int(Self.side * 2 * scale))
        }
    }
}
