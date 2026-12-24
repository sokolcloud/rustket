import RustketCore
import RustketKit
import SwiftUI

/// What the rows are drawn with beside their rooms.
struct RowDrawing: Equatable {
    let now: Date
    let formats: RoomFormats
    /// Whether what is known of people is up to date.
    let presence: Bool
}

/// One line of the room list, a header or a room, and one element to VoiceOver. It keeps no state: a cell
/// shows one line after another.
struct RoomLine: View, Unprinted {
    let item: RoomItem
    let drawing: RowDrawing
    /// VoiceOver's double tap. A finger's tap is the cell's.
    let act: @MainActor () -> Void

    var body: some View {
        switch item {
        case .header(let header):
            HeaderLine(header: header, act: act)
        case .room(let row, _):
            RowLine(row: row, look: RowRules.look(row, presence: drawing.presence), drawing: drawing, act: act)
        }
    }
}

private struct HeaderLine: View, Unprinted {
    let header: SectionHeader
    let act: @MainActor () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        let spoken = SectionRules.spoken(header, texts: texts)
        HStack(spacing: 8) {
            // The title stands where it is when the section is folded.
            Image(systemName: "chevron.down")
                .hidden()
                .overlay { Image(systemName: header.folded ? "chevron.right" : "chevron.down") }
                .font(.footnote.weight(.semibold))
            Text(verbatim: texts.resolve(header.title))
                .font(.subheadline.weight(header.mark == nil ? .medium : .bold))
                .frame(maxWidth: .infinity, alignment: .leading)
            switch header.mark {
            case .count(let badge)?: Pill(badge: badge)
            case .dot(let tone, _)?: Dot(tone: tone)
            case nil: EmptyView()
            }
        }
        .foregroundStyle(header.mark == nil ? Color(.secondaryText) : .primary)
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, minHeight: 44)
        .spokenLine(
            spoken, hint: texts.resolve(header.folded ? L10n.sidebar_menu_expand : L10n.sidebar_menu_collapse),
            traits: [.isButton, .isHeader], act: act
        )
        .accessibilityIdentifier("section.\(header.id)")
    }
}

private struct RowLine: View, Unprinted {
    let row: RoomRow
    let look: RowLook
    let drawing: RowDrawing
    let act: @MainActor () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        let isLarge = textSize.isAccessibilitySize
        let time = row.lastActivityMs.map {
            texts.resolve(drawing.formats.row(Date(timeIntervalSince1970: Double($0) / 1000), now: drawing.now))
        }
        // A blank keeps the line's height.
        let preview = row.preview.map { texts.resolve($0.text) } ?? " "
        HStack(alignment: isLarge ? .firstRow : .center, spacing: 12) {
            Avatar(name: row.name, kind: look.kind, address: row.avatarUrl, presence: look.presence)
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    RoomName(name: row.name, look: look, lines: isLarge ? 3 : 2)
                    if !isLarge, let time { words(time) }
                }
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: preview)
                        .font(.subheadline)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if let badge = look.badge {
                        Pill(badge: badge)
                    } else if let tone = look.dot {
                        Dot(tone: tone)
                    }
                }
                if isLarge, let time { words(time) }
            }
            .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
        }
        .foregroundStyle(look.bold ? .primary : Color(.secondaryText))
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, minHeight: 60)
        .spokenLine(
            RowRules.spoken(row, look, time: time, texts: texts), hint: texts.resolve(L10n.sidebar_thread_open_room),
            traits: .isButton, act: act
        )
        .accessibilityIdentifier("room.\(row.rid)")
    }

    private func words(_ time: String) -> some View {
        Text(verbatim: time)
            .font(.footnote)
            .foregroundStyle(Color(.secondaryText))
            .layoutPriority(1)
            .comesAtOnce()
    }
}

extension VerticalAlignment {
    private enum FirstRow: AlignmentID {
        static func defaultValue(in context: ViewDimensions) -> CGFloat { context[VerticalAlignment.center] }
    }

    /// The middle of the first row of a room's name, and of anything else its own middle.
    fileprivate static let firstRow = VerticalAlignment(FirstRow.self)
}

/// A room's name between the symbol of its kind and its quiet marks. Each text stands in a view of its own:
/// a name written from right to left does not turn the others.
struct RoomName: View, Unprinted {
    let name: String
    let look: RowLook
    /// Half a capital letter.
    @ScaledMetric(relativeTo: .body) private var half: CGFloat = 6
    /// Nil: whole.
    let lines: Int?
    var font = Font.body

    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        // Beside large marks no letter of the name would have room.
        let layout =
            textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 4))
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Image(systemName: look.kind.symbol)
                .imageScale(.small)
            layout {
                Text(verbatim: name)
                    .fontWeight(look.bold ? .bold : nil)
                    .lineLimit(lines)
                    .multilineTextAlignment(.leading)
                if !look.marks.isEmpty {
                    marks
                }
            }
        }
        .font(font)
        .frame(maxWidth: .infinity, alignment: .leading)
        .alignmentGuide(.firstRow) { [half] in $0[.firstTextBaseline] - half }
    }

    private var marks: some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            ForEach(look.marks, id: \.self) { mark in
                Image(systemName: mark.symbol)
                    .imageScale(.small)
                    .foregroundStyle(Color(.secondaryText))
                    .comesAtOnce()
            }
        }
        // All five fit into a row 375 points wide; a small phone with a zoomed display has 320.
        .dynamicTypeSize(...DynamicTypeSize.accessibility3)
        .comesAtOnce()
    }
}

/// The whole number, never "99+".
private struct Pill: View {
    let badge: Badge

    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let colors = BadgePalette.of(badge.tone, dark: scheme == .dark)
        let count = String(badge.count)
        Text(verbatim: count)
            .font(.caption.bold())
            .monospacedDigit()
            .foregroundStyle(Color(rgb: colors.content))
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(Color(rgb: colors.background), in: .capsule)
            .layoutPriority(1)
            .comesAtOnce()
    }
}

private struct Dot: View {
    let tone: BadgeTone

    @Environment(\.colorScheme) private var scheme
    @ScaledMetric private var side: CGFloat = 10

    var body: some View {
        Circle()
            .fill(Color(rgb: BadgePalette.of(tone, dark: scheme == .dark).background))
            .frame(width: side, height: side)
            .comesAtOnce()
    }
}

extension View {
    /// For what can come into a line that is shown already: SwiftUI would fade it in, but in a cell that
    /// changes along with the screen it never gets to the end, and the view stays invisible.
    func comesAtOnce() -> some View { transition(.identity) }

    fileprivate func spokenLine(
        _ spoken: Spoken, hint: String, traits: AccessibilityTraits, act: @escaping @MainActor () -> Void
    ) -> some View {
        // The whole line, not only its words.
        contentShape(.accessibility, .rect)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: spoken.label))
            .accessibilityValue(Text(verbatim: spoken.value))
            .accessibilityHint(Text(verbatim: hint))
            .accessibilityAddTraits(traits)
            .accessibilityAction { act() }
    }
}
