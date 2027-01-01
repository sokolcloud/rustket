import RustketCore
import RustketKit
import SwiftUI

/// The card of a person: `CardModel.rows` in their order.
struct CardSheet: View, Unprinted {
    let card: CardModel
    let app: AppModel
    let close: () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize
    @State private var rests = false

    /// What decides where a button stands.
    private struct Stand: Equatable {
        let hasPerson, hasFailure, hasSaid: Bool
        let actions: [MemberAction]
    }

    var body: some View {
        let rows = card.rows
        // How something ended stands above what can be done, or last where nothing can.
        let end = rows.firstIndex { $0 == .actions || $0 == .report } ?? rows.endIndex
        // Beside a large "Close" the bar would cut it, and the name says as much.
        SheetFrame(title: textSize.isAccessibilitySize ? nil : L10n.room_panel_user_info, close: close) {
            ScrollViewReader { scroll in
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        if let person = card.person { parts(rows[..<end], person) }
                        if let said = card.said { line(said).comesIntoSight(scroll) }
                        if let person = card.person { parts(rows[end...], person) }
                        if card.person == nil {
                            if card.isReading { ring.frame(maxWidth: .infinity).padding(.vertical, 24) }
                            if let failure = card.failure { failed(failure) }
                        }
                    }
                    .frame(maxWidth: 560, alignment: .leading)
                    .padding(20)
                    .frame(maxWidth: .infinity)
                }
                .brings(card.said, scroll)
            }
        }
        .rests($rests, afterChangeOf: stand) { $0.hasPerson || $0.hasFailure }
    }

    private var stand: Stand {
        Stand(
            hasPerson: card.person != nil, hasFailure: card.failure != nil, hasSaid: card.said != nil,
            actions: card.offers.map(\.action))
    }

    private var ring: some View {
        ProgressView()
            .accessibilityLabel(Text(verbatim: texts.resolve(L10n.mobile_details_busy)))
            .accessibilityIdentifier("card.ring")
    }

    @ViewBuilder private func failed(_ failure: CardFailure) -> some View {
        ErrorLine(sentence: failure.text)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("card.failure")
        if failure.offersRetry {
            SecondaryButton(
                label: L10n.login_retry, enabled: card.mayRetry && !rests, hasOwnGround: true
            ) {
                card.retry()
            }
            .accessibilityIdentifier("card.retry")
        }
    }

    private func line(_ said: CardLine) -> some View {
        Group {
            if said.isError {
                ErrorLine(sentence: said.text)
            } else {
                SymbolLine(symbol: "checkmark.circle.fill", text: texts.resolve(said.text), color: Color(.label))
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("card.said")
    }

    private func parts(_ rows: ArraySlice<CardRow>, _ person: PersonCard) -> some View {
        ForEach(Array(rows), id: \.self) { part($0, person) }
    }

    @ViewBuilder private func part(_ row: CardRow, _ person: PersonCard) -> some View {
        switch row {
        case .avatar:
            HStack(alignment: .top) {
                Avatar(
                    name: person.name, kind: .direct, address: person.avatarUrl, presence: person.status, side: 64)
                Spacer()
                // Where it moves nothing.
                if card.isReading { ring }
            }
        case .name:
            Text(NameDrawing.unhyphenated(person.name))
                .font(.title2.bold())
                .whole()
                .accessibilityLabel(Text(verbatim: person.name))
                .accessibilityAddTraits(.isHeader)
        case .username:
            Text(NameDrawing.unhyphenated(person.handle))
                .whole()
                .foregroundStyle(Color(.secondaryText))
                .accessibilityLabel(Text(verbatim: person.handle))
        case .status: PresenceLine(person: person)
        case .roles: RoleLine(roles: person.roles)
        case .time: LocalTimeLine(person: person)
        case .bio:
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: texts.resolve(L10n.room_panel_bio))
                    .font(.subheadline)
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityAddTraits(.isHeader)
                BioText(text: person.bio ?? "")
            }
        case .message:
            SubmitButton(label: L10n.mobile_card_message, enabled: !rests) { app.write(to: card) }
                .accessibilityIdentifier("card.message")
        case .actions:
            VStack(spacing: 8) {
                ForEach(card.offers, id: \.action) { offer in
                    let isBusy = card.underWay == offer.action
                    SecondaryButton(
                        label: offer.label, busy: isBusy, enabled: card.takesTap && !rests,
                        role: offer.isDestructive ? .destructive : nil, hasOwnGround: true
                    ) {
                        card.choose(offer.action)
                    }
                    .accessibilityValue(Text(verbatim: isBusy ? texts.resolve(L10n.mobile_details_busy) : String()))
                    .accessibilityIdentifier("card.action.\(offer.action)")
                }
            }
        case .report:
            SecondaryButton(
                label: L10n.moderation_act_report_user, enabled: card.takesTap && !rests, role: .destructive,
                hasOwnGround: true
            ) {
                app.report(from: card)
            }
            .accessibilityIdentifier("card.report")
        }
    }
}

/// A name that has no room in one line is broken at any letter. For words of a language the system would put a hyphen
/// there, and it takes names for such: then it reads as another name.
private enum NameDrawing {
    static func unhyphenated(_ name: String) -> AttributedString {
        var text = AttributedString(name)
        text.languageIdentifier = "und"
        return text
    }
}

/// The presence in words beside its colour, and what the person says of themselves.
private struct PresenceLine: View, Unprinted {
    let person: PersonCard

    @Environment(\.texts) private var texts
    @ScaledMetric(relativeTo: .body) private var dot: CGFloat = 10

    var body: some View {
        FlowLayout(spacing: 8, rowSpacing: 2) {
            HStack(spacing: 6) {
                Circle()
                    .fill(Color(rgb: AvatarRules.dot(person.status)))
                    .frame(width: dot, height: dot)
                    .accessibilityHidden(true)
                Text(verbatim: texts.resolve(RowRules.presenceText(person.status)))
            }
            if let text = person.statusText, !text.isEmpty {
                Text(verbatim: text).foregroundStyle(Color(.secondaryText))
            }
        }
        .accessibilityElement(children: .combine)
    }
}

private struct RoleLine: View, Unprinted {
    let roles: [RoleChip]

    @Environment(\.texts) private var texts

    var body: some View {
        FlowLayout(spacing: 6, rowSpacing: 6) {
            ForEach(roles, id: \.id) { role in
                Text(verbatim: texts.resolve(role.label))
                    .font(.subheadline)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 4)
                    .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 10))
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// Moves on with the minutes, while somebody can see it.
private struct LocalTimeLine: View, Unprinted {
    let person: PersonCard

    @Environment(\.texts) private var texts
    @Environment(PersonStop.self) private var stop: PersonStop?
    @State private var now = RowClock.now

    var body: some View {
        let formats = RoomFormats(texts.language, zone: RowClock.zone, phone: RowClock.region)
        Text(verbatim: person.localTime(now, formats.rows).map(texts.resolve) ?? String())
            .whole()
            .accessibilityIdentifier("card.time")
            .task(id: stop?.isActive) {
                guard stop?.isActive != false else { return }
                while !Task.isCancelled {
                    now = RowClock.now
                    let wait = PersonCard.nextMinute(after: now).timeIntervalSince(now)
                    do { try await Task.sleep(for: .seconds(max(wait, 0.05))) } catch { return }
                }
            }
    }
}

/// Text of which a part can be selected.
private struct BioText: UIViewRepresentable, Unprinted {
    let text: String

    func makeUIView(context: Context) -> SelectableText {
        let view = SelectableText(staysHere: false)
        view.isScrollEnabled = false
        view.backgroundColor = .clear
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.accessibilityIdentifier = "card.bio"
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    func updateUIView(_ view: SelectableText, context: Context) { if view.text != text { view.text = text } }

    func sizeThatFits(_ size: ProposedViewSize, uiView: SelectableText, context: Context) -> CGSize? {
        guard let width = size.width, width.isFinite, width > 0 else { return nil }
        let height = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        return CGSize(width: width, height: height.rounded(.up))
    }
}

extension View {
    /// `isResting` for a while after `key` has changed: a second tap is not for the button that has come to the place
    /// of the first one's. `when`: for which old ones.
    func rests<Key: Equatable>(
        _ isResting: Binding<Bool>, afterChangeOf key: Key, when: @escaping (Key) -> Bool = { _ in true }
    ) -> some View {
        modifier(RestAfterChange(isResting: isResting, key: key, when: when))
    }
}

private struct RestAfterChange<Key: Equatable>: ViewModifier {
    @Binding var isResting: Bool
    let key: Key
    let when: (Key) -> Bool

    @State private var turn = 0

    func body(content: Content) -> some View {
        content
            .onChange(of: key) { old, _ in
                guard when(old) else { return }
                isResting = true
                turn += 1
            }
            .task(id: turn) {
                guard turn > 0 else { return }
                do { try await RestClock.wait(RestClock.now() + QuestionGate.delay) } catch { return }
                isResting = false
            }
    }
}

/// The line of a sheet that says how something has ended.
private enum SaidLine: Hashable {
    case place

    /// At the largest text it can be higher than the screen: its beginning is what is read first.
    static func show(_ scroll: ScrollViewProxy, _ textSize: DynamicTypeSize) {
        withAnimation { scroll.scrollTo(Self.place, anchor: textSize.isAccessibilitySize ? .top : nil) }
    }
}

extension View {
    /// Of the scroll view: a new `said` comes into sight. Its line has `comesIntoSight`.
    func brings(_ said: (some Equatable)?, _ scroll: ScrollViewProxy) -> some View {
        modifier(BringsSaid(said: said, scroll: scroll))
    }

    func comesIntoSight(_ scroll: ScrollViewProxy) -> some View { modifier(StaysInSight(scroll: scroll)) }
}

private struct BringsSaid<Said: Equatable>: ViewModifier {
    let said: Said?
    let scroll: ScrollViewProxy

    @Environment(\.dynamicTypeSize) private var textSize

    func body(content: Content) -> some View {
        content.onChange(of: said) { _, said in if said != nil { SaidLine.show(scroll, textSize) } }
    }
}

/// Again when the phone was turned, if it was in sight before.
private struct StaysInSight: ViewModifier {
    let scroll: ScrollViewProxy

    private struct Stand: Equatable {
        let width: CGFloat
        let isSeen: Bool
    }

    @Environment(\.dynamicTypeSize) private var textSize
    @State private var stand: Stand?

    func body(content: Content) -> some View {
        content
            .id(SaidLine.place)
            .onGeometryChange(for: Stand.self) { line in
                let page = line.bounds(of: .scrollView) ?? .zero
                return Stand(width: page.width, isSeen: page.intersects(CGRect(origin: .zero, size: line.size)))
            } action: { new in
                let old = stand
                stand = new
                if let old, old.width != new.width, old.isSeen { SaidLine.show(scroll, textSize) }
            }
    }
}
