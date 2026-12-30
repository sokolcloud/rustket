import RustketCore
import RustketKit
import SwiftUI

/// The filters of the list, and the search field or why there is none.
struct ThreadListHead: View, Unprinted {
    let filter: ThreadFilter
    let block: LocalizedText?
    let model: ThreadListModel

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize
    @FocusState private var isTyped: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            // They wrap: three names beside each other have no room in every language and at every size.
            FlowLayout(spacing: 8, rowSpacing: 0) {
                ForEach(ThreadListRules.filters, id: \.self, content: choice)
            }
            if let block {
                Text(verbatim: texts.resolve(block))
                    .font(.subheadline)
                    .foregroundStyle(Color(.secondaryText))
                    .whole()
                    .padding(.vertical, 8)
                    .accessibilityIdentifier("threads.block")
                    .comesAtOnce()
            } else {
                search.comesAtOnce()
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func choice(_ filter: ThreadFilter) -> some View {
        let isChosen = filter == self.filter
        let name = texts.resolve(ThreadListRules.name(filter))
        return Button {
            model.choose(filter)
        } label: {
            // The chosen one is as wide as before: no other comes under the finger.
            Text(verbatim: name)
                .font(.subheadline.weight(.medium))
                // A long word at the largest text would be broken: it gets smaller instead.
                .lineLimit(name.split(separator: " ").count)
                .minimumScaleFactor(0.5)
                .multilineTextAlignment(.leading)
                .foregroundStyle(isChosen ? Color(.onAccent) : .primary)
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
                .frame(minWidth: 44)
                .background(
                    isChosen ? Color.accentColor : Color(.secondarySystemBackground), in: .rect(cornerRadius: 16)
                )
                .padding(.vertical, 4)
                .frame(minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isChosen ? .isSelected : [])
        .accessibilityIdentifier("threads.filter.\(filter)")
    }

    private var search: some View {
        let name = Text(verbatim: texts.resolve(L10n.room_panel_search_threads))
        return HStack(spacing: 8) {
            // Beside large words it would take the prompt's room.
            if !textSize.isAccessibilitySize {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityHidden(true)
            }
            TextField(text: Binding(get: { model.words }, set: { model.type($0) }), prompt: name) { name }
                .accessibilityLabel(name)
                .focused($isTyped)
                .submitLabel(.search)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .accessibilityIdentifier("threads.search")
            if !model.words.isEmpty {
                Button {
                    model.type(String())
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(Color(.secondaryText))
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text(verbatim: texts.resolve(L10n.search_clear)))
                .accessibilityIdentifier("threads.search.clear")
                .comesAtOnce()
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, model.words.isEmpty ? 12 : 0)
        .frame(minHeight: 44)
        .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 12))
        .contentShape(.rect)
        .onTapGesture { isTyped = true }
    }
}

/// One thread, and one element to VoiceOver. A finger's tap on it is the cell's, but for the bell.
struct ThreadRow: View, Unprinted {
    let row: ThreadListRowValue
    let model: ThreadListModel
    /// VoiceOver's double tap.
    let open: @MainActor () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    /// As beside a message.
    private static let side: CGFloat = 36

    var body: some View {
        let bell = model.bell(of: row)
        drawn(bell)
            .padding(.leading, 16)
            .padding(.trailing, 8)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 60, alignment: .leading)
            // One letter can carry hundreds of marks and would be drawn over the rows around it.
            .clipShape(.rect)
            .contentShape(.accessibility, .rect)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: row.spoken))
            .accessibilityValue(
                Text(verbatim: bell?.isBusy == true ? texts.resolve(L10n.mobile_details_busy) : String())
            )
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { open() }
            .accessibilityActions {
                // SwiftUI hands them to VoiceOver from the last to the first (seen on iOS 27.3).
                ForEach(row.actions.indices.reversed(), id: \.self) { index in
                    let action = row.actions[index]
                    Button {
                        switch action.kind {
                        case .open: open()
                        case .ring(let entry): model.ring(entry, of: row.id)
                        }
                    } label: {
                        Text(verbatim: action.name)
                    }
                }
            }
            .accessibilityIdentifier("threads.row.\(row.id)")
    }

    @ViewBuilder private func drawn(_ bell: ThreadBell?) -> some View {
        if textSize.isAccessibilitySize {
            // Beside the avatar large words would have no room: only the name stands there.
            VStack(alignment: .leading, spacing: 6) {
                if row.author != nil {
                    HStack(alignment: .top, spacing: 12) {
                        face
                        head
                    }
                    .comesAtOnce()
                }
                words
                HStack(spacing: 8) {
                    Spacer(minLength: 0)
                    dot
                    choices(bell)
                }
            }
        } else {
            HStack(alignment: .top, spacing: 12) {
                face
                VStack(alignment: .leading, spacing: 4) {
                    head
                    words
                }
                .frame(maxWidth: .infinity, minHeight: Self.side, alignment: .leading)
                VStack(spacing: 0) {
                    choices(bell)
                    dot
                }
            }
            .alignmentGuide(.listRowSeparatorLeading) { [side = Self.side] in $0[.leading] + side + 12 }
        }
    }

    @ViewBuilder private var face: some View {
        if let author = row.author {
            Avatar(name: author.name, kind: .direct, address: author.avatarUrl ?? "", side: Self.side)
                .comesAtOnce()
        } else {
            // Nothing is known of the thread but the text that waits in it.
            Image(systemName: "bubble.left.and.bubble.right")
                .imageScale(.small)
                .foregroundStyle(Color(.secondaryText))
                .frame(width: Self.side, height: Self.side)
                .accessibilityHidden(true)
                .comesAtOnce()
        }
    }

    @ViewBuilder private var head: some View {
        if let author = row.author {
            FlowLayout(spacing: 6, rowSpacing: 0) {
                Text(verbatim: author.name.name())
                    .font(.subheadline.bold())
                    .lineLimit(textSize.isAccessibilitySize ? 3 : 2)
                    .multilineTextAlignment(.leading)
                if let time = row.time {
                    Text(verbatim: time)
                        .font(.footnote)
                        .foregroundStyle(Color(.secondaryText))
                        .comesAtOnce()
                }
            }
            .comesAtOnce()
        }
    }

    @ViewBuilder private var words: some View {
        // As the rooms' previews; at large sizes that would be a handful of words.
        let lines = textSize.isAccessibilitySize ? 4 : 2
        if let preview = row.preview {
            Text(verbatim: preview)
                .font(.subheadline)
                .lineLimit(lines)
                .multilineTextAlignment(.leading)
                .comesAtOnce()
        }
        if let mark = row.mark {
            SymbolLine(
                symbol: mark.symbol, text: row.waits ?? texts.resolve(RowRules.markText(mark)),
                color: Color(mark == .notSent ? .errorText : .secondaryText)
            )
            .font(.subheadline)
            .lineLimit(lines)
            .multilineTextAlignment(.leading)
            .comesAtOnce()
        }
        if row.replies != nil || row.followers != nil { details.comesAtOnce() }
    }

    private var details: some View {
        FlowLayout(rowSpacing: 2) {
            if let followers = row.followers { FollowerFaces(followers: followers).comesAtOnce() }
            if let replies = row.replies {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: "bubble.left").imageScale(.small)
                    Text(verbatim: replies).fontWeight(.semibold).whole()
                }
                .foregroundStyle(Color.accentColor)
                .comesAtOnce()
            }
            if let last = row.lastReply { Text(verbatim: last).comesAtOnce() }
        }
        .font(.footnote)
        .multilineTextAlignment(.leading)
        .foregroundStyle(Color(.secondaryText))
    }

    @ViewBuilder private var dot: some View {
        if let unread = row.unread { Dot(tone: unread.tone) }
    }

    @ViewBuilder private func choices(_ bell: ThreadBell?) -> some View {
        if let bell {
            Group {
                if bell.isBusy {
                    // It keeps the finger: the row under it would open the thread.
                    Button {
                    } label: {
                        BellSymbol(bell: bell, side: 44)
                    }
                    .opacity(0.45)
                    .comesAtOnce()
                } else {
                    BellChoices(bell: bell, side: 44) { model.ring($0, of: row.id) }.comesAtOnce()
                }
            }
            .buttonStyle(.borderless)
            .foregroundStyle(Color.accentColor)
            .accessibilityIdentifier("threads.row.\(row.id).bell")
            .comesAtOnce()
        }
    }
}

private struct FollowerFaces: View, Unprinted {
    let followers: ThreadFollowers

    var body: some View {
        HStack(spacing: 2) {
            ForEach(followers.faces.indices, id: \.self) { index in
                let face = followers.faces[index]
                NamelessFace(address: face.avatarUrl, ground: face.ground, side: 18)
            }
            if let words = followers.more ?? (followers.faces.isEmpty ? followers.count : nil) {
                Text(verbatim: words).whole()
            }
        }
    }
}

/// What stands after the rows, or alone in their place.
struct ThreadListEnd: View, Unprinted {
    let footer: ThreadListFooter
    let retry: @MainActor () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        Group {
            switch footer {
            case .none: EmptyView()
            case .loading:
                BusyLine(sentence: L10n.room_timeline_loading)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("threads.loading")
                    .comesAtOnce()
            case .empty:
                Text(verbatim: texts.resolve(L10n.room_panel_no_threads))
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityIdentifier("threads.empty")
                    .comesAtOnce()
            case .error(let why), .failed(let why):
                VStack(spacing: 4) {
                    ErrorLine(sentence: L10n.mobile_thread_list_failed)
                    Text(verbatim: texts.resolve(why))
                        .font(.subheadline)
                        .foregroundStyle(Color(.secondaryText))
                        .whole()
                    TimelineButton(text: L10n.room_panel_retry, act: retry)
                        .accessibilityIdentifier("threads.retry")
                }
                .comesAtOnce()
            }
        }
        .multilineTextAlignment(.center)
        .padding(16)
        .frame(maxWidth: .infinity, minHeight: 76)
    }
}
