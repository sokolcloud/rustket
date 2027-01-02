import RustketCore
import RustketKit
import SwiftUI

/// As high and as wide as a finger needs.
private let finger = SheetFrame<EmptyView>.finger

/// All that can be done with a message, as a sheet: whole where the system's menu had to open without the core's part.
struct MenuSheet: View, Unprinted {
    enum Choice: Unprinted {
        case entry(MenuEntry)
        /// By its number.
        case share(Int)
        case quick(QuickReaction)
        case picker
    }

    let list: MenuList
    let choose: (Choice) -> Void
    let close: () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        SheetFrame(title: L10n.room_timeline_more, close: close) {
            List {
                ForEach(list.sections.indices, id: \.self) { index in
                    Section { rows(list.sections[index]) }
                }
                if list.isWaiting {
                    Section { BusyLine(sentence: L10n.mobile_details_busy).frame(minHeight: finger) }
                }
                if let failure = list.failure {
                    Section { ErrorLine(sentence: failure).frame(minHeight: finger) }
                }
            }
        }
    }

    @ViewBuilder
    private func rows(_ section: MenuList.Section) -> some View {
        switch section {
        case .quick(let reactions):
            EmojiGrid(emoji: reactions, id: "quick", pick: { choose(.quick($0)) }, more: { choose(.picker) })
        case .entries(let entries):
            ForEach(entries, id: \.self) { entry in
                row(
                    entry.name, entry.symbol, "\(entry)",
                    color: entry.isDestructive ? Color(.errorText) : .primary, .entry(entry))
            }
        case .files(let files):
            ForEach(files, id: \.number) { file in
                row(file.share, MenuEntry.shareSymbol, "shareFile.\(file.number)", .share(file.number))
            }
        }
    }

    private func row(
        _ name: LocalizedText, _ symbol: String, _ id: String, color: Color = .primary, _ choice: Choice
    ) -> some View {
        Button {
            choose(choice)
        } label: {
            Group {
                let name = Text(verbatim: texts.resolve(name)).whole()
                // Beside a picture the largest words would be torn.
                if textSize.isAccessibilitySize {
                    name
                } else {
                    Label {
                        name
                    } icon: {
                        Image(systemName: symbol)
                    }
                }
            }
            .foregroundStyle(color)
            .frame(maxWidth: .infinity, minHeight: finger, alignment: .leading)
            .contentShape(.rect)
        }
        .accessibilityIdentifier("menu.\(id)")
    }
}

/// All emoji to react with, in their groups.
struct PickerSheet: View, Unprinted {
    /// Those of `PickerRules.groups`, with what the person has given.
    let groups: [(title: LocalizedText, emoji: [QuickReaction])]
    let pick: (QuickReaction) -> Void
    let close: () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        SheetFrame(title: L10n.room_timeline_act_react, close: close) {
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(groups.indices, id: \.self) { index in
                        Text(verbatim: texts.resolve(groups[index].title))
                            .font(.headline)
                            .whole()
                            .padding(.top, 8)
                            .accessibilityAddTraits(.isHeader)
                        EmojiGrid(emoji: groups[index].emoji, id: "emoji.\(index)", pick: pick)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 16)
            }
        }
    }
}

/// Who reacted, and with what.
struct ReactedSheet: View, Unprinted {
    let model: ReactedModel
    let state: MessageState?
    /// Nobody can react in the room, or not to this message: a head is no button.
    let canReact: () -> Bool
    let tap: (ReactionChip) -> Void
    /// Opens the card of a person, by their user name.
    let card: (String) -> Void
    let close: () -> Void

    @Environment(\.texts) private var texts
    /// The upper one on screen stays where it is when another answer comes.
    @State private var top: String?

    private enum Line: Identifiable, Unprinted {
        case head(Int, ReactedGroup)
        /// `id`: the same person can be listed twice, and two reactions can show one emoji.
        case person(ReactedGroup.Person, id: String)
        case more(Int, id: String)

        var id: String {
            switch self {
            case .head(_, let group): "h \(group.chip.id)"
            case .person(_, let id), .more(_, let id): id
            }
        }
    }

    var body: some View {
        SheetFrame(title: L10n.room_timeline_reactions_title, close: close) {
            switch model.phase {
            case .loading:
                ProgressView()
                    .controlSize(.large)
                    .accessibilityLabel(Text(verbatim: texts.resolve(L10n.mobile_details_busy)))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            case .ready(let groups, _) where groups.isEmpty:
                grey(texts.resolve(L10n.room_timeline_reactions_empty))
                    .padding(20)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            case .ready(let groups, let more):
                list(lines(groups, more: more))
            case .failed(let why):
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        ErrorLine(sentence: why)
                        TimelineButton(text: L10n.room_timeline_retry) { model.retry() }
                            .accessibilityIdentifier("reacted.retry")
                    }
                    .padding(20)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
    }

    private func grey(_ words: String) -> some View {
        Text(verbatim: words).foregroundStyle(Color(.secondaryText)).whole()
    }

    private func list(_ lines: [Line]) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(lines) { line in
                    switch line {
                    case .head(let index, let group): head(group, index)
                    case .person(let person, _):
                        if person.username.isEmpty {
                            row(person)
                        } else {
                            Button {
                                card(person.username)
                            } label: {
                                row(person)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .contentShape(.rect)
                            }
                            .buttonStyle(.plain)
                            .accessibilityHint(Text(verbatim: texts.resolve(L10n.room_panel_user_info)))
                        }
                    case .more(let count, _):
                        grey(texts.resolve(L10n.mobile_room_more_reactions(count: String(count))))
                            .frame(minHeight: finger)
                    }
                }
            }
            .scrollTargetLayout()
            .padding(.horizontal, 20)
            .padding(.bottom, 16)
        }
        .scrollPosition(id: $top, anchor: .top)
    }

    private func lines(_ groups: [ReactedGroup], more: Int) -> [Line] {
        var lines: [Line] = []
        for (index, group) in groups.enumerated() {
            let head = Line.head(index, group)
            lines.append(head)
            var seen: [String: Int] = [:]
            for person in group.people {
                let count = seen[person.username, default: 0]
                seen[person.username] = count + 1
                lines.append(.person(person, id: "p\(count) \(person.username) \(head.id)"))
            }
            if group.morePeople > 0 { lines.append(.more(group.morePeople, id: "m \(head.id)")) }
        }
        if more > 0 { lines.append(.more(more, id: "m")) }
        return lines
    }

    @ViewBuilder
    private func head(_ group: ReactedGroup, _ index: Int) -> some View {
        let chip = group.chip
        let isBusy = state?.isUnderWay(chip) == true
        let words = HStack(alignment: .firstTextBaseline, spacing: 8) {
            ReactionEmoji(chip: chip, style: .title2).font(.title2).showsEmoji()
            Text(verbatim: chip.count).font(.headline.monospacedDigit())
        }
        Group {
            if canReact() {
                Button {
                    tap(chip)
                } label: {
                    words
                        .padding(.horizontal, 12)
                        .frame(minWidth: finger, minHeight: finger)
                        .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 12))
                        .overlay {
                            if chip.isMine {
                                RoundedRectangle(cornerRadius: 12).strokeBorder(Color.accentColor, lineWidth: 1.5)
                            }
                        }
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .opacity(isBusy ? 0.45 : 1)
                .disabled(isBusy)
                .accessibilityHint(
                    Text(
                        verbatim: texts.resolve(
                            chip.isMine
                                ? L10n.mobile_room_quick_reaction_given(emoji: chip.emoji)
                                : L10n.mobile_room_quick_reaction(emoji: chip.emoji))))
            } else {
                words
                    .frame(minHeight: finger)
                    .accessibilityElement(children: .ignore)
            }
        }
        .accessibilityLabel(Text(verbatim: texts.resolve(chip.spoken)))
        .accessibilityAddTraits(.isHeader)
        .accessibilityIdentifier("reacted.\(index)")
        .padding(.top, 12)
    }

    private func row(_ person: ReactedGroup.Person) -> some View {
        HStack(spacing: 12) {
            Avatar(name: person.name, kind: .direct, address: person.avatarUrl, side: 32)
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: person.name.isEmpty ? person.username : person.name).whole()
                if !person.name.isEmpty, person.name != person.username {
                    grey(person.username).font(.footnote)
                }
            }
        }
        .frame(minHeight: finger)
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }
}
