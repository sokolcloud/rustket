import RustketCore
import RustketKit
import SwiftUI

/// The scrolling column of a screen, at most as wide as a form (Android's 560).
struct ScreenColumn<Content: View>: View {
    var background = Color(.systemBackground)
    /// A bar of a navigation stack lies above: it keeps the clock clear.
    var underBar = false
    @ViewBuilder let content: Content

    @State private var covered: CGFloat = 0

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) { content }
                .environment(\.coveredBelow, covered)
                .frame(maxWidth: 560, alignment: .leading)
                .padding(.horizontal, 20)
                .padding(.vertical, 24)
                .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .onGeometryChange(for: CGFloat.self) {
            $0.safeAreaInsets.bottom
        } action: {
            covered = $0
        }
        .modifier(ClearStatusBar(ground: background, hasBar: underBar))
        // Also behind the round corners of the keyboard.
        .background { background.ignoresSafeArea() }
    }
}

extension EnvironmentValues {
    /// How much of a `ScreenColumn` lies under the keyboard and the phone's edge.
    var coveredBelow: CGFloat {
        get { self[CoveredBelowKey.self] }
        set { self[CoveredBelowKey.self] = newValue }
    }
}

private struct CoveredBelowKey: EnvironmentKey {
    static let defaultValue: CGFloat = 0
}

private struct PartHeights: PreferenceKey {
    static var defaultValue: [AnyHashable: CGFloat] { [:] }

    static func reduce(value: inout [AnyHashable: CGFloat], nextValue: () -> [AnyHashable: CGFloat]) {
        value.merge(nextValue()) { $1 }
    }
}

extension View {
    /// A part of the form that `ScrollToTyped` can bring above the keyboard.
    func part(_ part: some Hashable) -> some View {
        id(part)
            .background {
                GeometryReader {
                    Color.clear.preference(key: PartHeights.self, value: [AnyHashable(part): $0.size.height])
                }
            }
    }
}

/// Scrolls to the `part` of the form that is typed in, above the keyboard: the system brings only its line
/// of text. Where not all of it fits, the row that is typed in goes before the rest, and its line before its
/// name. For a view inside a `ScreenColumn`.
struct ScrollToTyped<Part: Hashable>: ViewModifier {
    /// Nil: nothing is typed in.
    let part: Part?
    /// The `FieldRow` that is typed in: a part within `part`, or the same one.
    let field: Part?
    let scroll: ScrollViewProxy

    @Environment(\.coveredBelow) private var covered
    @State private var column = Column()

    private struct Room: Hashable {
        let part: Part?
        let field: Part?
        let covered: CGFloat
        let height: CGFloat?
        let row: CGFloat?
    }

    func body(content: Content) -> some View {
        content.backgroundPreferenceValue(PartHeights.self) { heights in
            let height = part.flatMap { heights[$0] }
            let row = field.flatMap { heights[$0] }
            ColumnFinder(column: column)
                .accessibilityHidden(true)
                // Again with each change of the room: the system's passwords appear above the keyboard a moment
                // later, and a keyboard can become lower as well. And when the part grows: a password field does
                // with its first letter, which may come long after the last round.
                .task(id: Room(part: part, field: field, covered: covered, height: height, row: row)) {
                    guard let part, let field, let height, let row else { return }
                    // The scroll view counts with the new room only after this change of the screen.
                    var pause = Duration.milliseconds(50)
                    // The system scrolls too, when it likes, and breaks off what is under way: so until all has
                    // been at rest for a while.
                    var (last, rests) = (column.top, 0)
                    for _ in 0..<10 where rests < 3 {
                        do { try await Task.sleep(for: pause) } catch { return }
                        // Also one that pulls the keyboard down.
                        if column.isPulled { return }
                        pause = .milliseconds(400)
                        rests = column.top == last ? rests + 1 : 0
                        last = column.top
                        let room = column.room
                        withAnimation {
                            if height <= room {
                                scroll.scrollTo(part)
                            } else {
                                // Without an anchor SwiftUI brings now the one end, now the other of what does not
                                // fit. So always the same: the whole row with what follows it, or the lower end of a
                                // row that is itself too high, where the typed line is.
                                scroll.scrollTo(field, anchor: row <= room ? .top : .bottom)
                            }
                        }
                    }
                }
        }
    }
}

/// What SwiftUI of iOS 17 does not tell of the scroll view around.
@MainActor
private final class Column {
    weak var place: UIView?

    private var view: UIScrollView? {
        sequence(first: place, next: { $0?.superview }).lazy.compactMap { $0 as? UIScrollView }.first
    }

    var top: CGFloat? { view?.contentOffset.y }

    /// What nothing lies over.
    var room: CGFloat {
        view.map { $0.bounds.height - $0.adjustedContentInset.top - $0.adjustedContentInset.bottom } ?? 0
    }

    /// By a finger, or still on its way after one.
    var isPulled: Bool { view.map { $0.isTracking || $0.isDragging || $0.isDecelerating } ?? false }
}

private struct ColumnFinder: UIViewRepresentable {
    let column: Column

    func makeUIView(context: Context) -> UIView {
        let place = UIView()
        place.isUserInteractionEnabled = false
        column.place = place
        return place
    }

    func updateUIView(_ place: UIView, context: Context) {}
}

/// Keeps what is scrolled out of the clock. From iOS 27 on the system blurs it there itself; iOS 26
/// does so only below a bar.
private struct ClearStatusBar: ViewModifier {
    let ground: Color
    let hasBar: Bool

    func body(content: Content) -> some View {
        if #available(iOS 27, *) {
            content
        } else if hasBar {
            content.passesUnderBar()
        } else {
            content.safeAreaInset(edge: .top, spacing: 0) {
                Color.clear
                    .frame(height: 0)
                    .background(ground, ignoresSafeAreaEdges: .top)
            }
        }
    }
}

/// The heading of a screen, by `SpokenRules.title`; its first element, where VoiceOver lands.
struct ScreenTitle: View {
    let title: TextLabel?
    var font = Font.largeTitle.bold()

    @Environment(\.texts) private var texts

    var body: some View {
        if let title {
            Text(verbatim: texts.resolve(title))
                .font(font)
                .accessibilityAddTraits(.isHeader)
        }
    }
}

/// The button a screen is there for, over the whole width. While `busy` it is the same view with
/// another text, not disabled, so that VoiceOver and a keyboard keep their place; a tap does nothing.
struct SubmitButton: View {
    let label: LocalizedText
    var busyLabel: LocalizedText?
    var busy = false
    var enabled = true
    let action: () -> Void

    private var usable: Bool { enabled || busy }

    var body: some View {
        Button {
            if !busy { action() }
        } label: {
            WideLabel(text: busy ? busyLabel ?? label : label, busy: busy, ring: Color(.onAccent))
                .fontWeight(.semibold)
                .foregroundStyle(usable ? Color(.onAccent) : Color.secondary)
        }
        .buttonStyle(.borderedProminent)
        .wideButton()
        .disabled(!usable)
    }
}

/// Another way on from a screen, under its `SubmitButton`; busy as that one is.
struct SecondaryButton: View {
    let label: LocalizedText
    var busyLabel: LocalizedText?
    var busy = false
    var enabled = true
    var role: ButtonRole?
    /// On a sheet: at half height the system draws its own ground there not at all (seen on iOS 26.5 and 27.3).
    var hasOwnGround = false
    let action: () -> Void

    var body: some View {
        if hasOwnGround {
            button.buttonStyle(OwnGround()).disabled(!enabled && !busy)
        } else {
            button.buttonStyle(.bordered).wideButton().disabled(!enabled && !busy)
        }
    }

    private var button: some View {
        Button(role: role) {
            if !busy { action() }
        } label: {
            let text = WideLabel(text: busy ? busyLabel ?? label : label, busy: busy)
            // The system's red is too pale for words on its own tint.
            if role == .destructive {
                // The system dims only words in a colour of its own.
                text.foregroundStyle(Color(.errorText)).opacity(enabled || busy ? 1 : 0.4)
            } else if hasOwnGround {
                text.foregroundStyle(Color.accentColor).opacity(enabled || busy ? 1 : 0.4)
            } else {
                text
            }
        }
    }
}

/// As the system's large bordered button, on a ground that lets nothing through.
private struct OwnGround: ButtonStyle {
    @Environment(\.dynamicTypeSize) private var textSize

    func makeBody(configuration: Configuration) -> some View {
        let shape = Self.shape(textSize.isAccessibilitySize)
        configuration.label
            .multilineTextAlignment(.center)
            .padding(.horizontal, 20)
            .padding(.vertical, 14)
            .frame(minHeight: 50)
            .background(Color(.buttonGround), in: shape)
            .contentShape(shape)
            .opacity(configuration.isPressed ? 0.6 : 1)
    }

    private static func shape(_ isLarge: Bool) -> AnyShape {
        if isLarge { return AnyShape(.rect(cornerRadius: 20)) }
        if #available(iOS 26, *) { return AnyShape(.capsule) }
        return AnyShape(.rect(cornerRadius: 12))
    }
}

/// The words of a wide button, with a ring beside them while it is busy.
private struct WideLabel: View {
    let text: LocalizedText
    let busy: Bool
    var ring: Color?

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        let layout = textSize.isAccessibilitySize ? AnyLayout(VStackLayout()) : AnyLayout(HStackLayout(spacing: 8))
        layout {
            if busy {
                // The size of the text: the button keeps its height.
                ProgressView()
                    .controlSize(.regular)
                    .tint(ring)
                    .accessibilityHidden(true)
            }
            Text(verbatim: texts.resolve(text))
        }
        .frame(maxWidth: .infinity)
    }
}

extension View {
    fileprivate func wideButton() -> some View { modifier(WideButton()) }
}

private struct WideButton: ViewModifier {
    @Environment(\.dynamicTypeSize) private var textSize

    func body(content: Content) -> some View {
        content
            .controlSize(.large)
            // The corners of a capsule cut into a label of several lines.
            .buttonBorderShape(textSize.isAccessibilitySize ? .roundedRectangle(radius: 20) : .automatic)
    }
}

/// The address of a server; alone it would be spelled out to VoiceOver without a word of what it is.
struct AddressText: View {
    let address: String

    @Environment(\.texts) private var texts

    var body: some View {
        Text(verbatim: address)
            .accessibilityLabel(Text(verbatim: texts.resolve(L10n.add_server_url_label)))
            .accessibilityValue(Text(verbatim: address))
    }
}

/// A sentence with a symbol that says what kind it is, for the eye only.
struct SymbolLine: View {
    let symbol: String
    let text: String
    let color: Color

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: symbol)
                .accessibilityHidden(true)
            Text(verbatim: text).whole()
        }
        .foregroundStyle(color)
    }
}

struct ErrorLine: View {
    let sentence: LocalizedText

    @Environment(\.texts) private var texts

    var body: some View {
        SymbolLine(symbol: "exclamationmark.circle.fill", text: texts.resolve(sentence), color: Color(.errorText))
    }
}

/// A sentence beside a ring, while something is under way.
struct BusyLine: View {
    let sentence: LocalizedText

    @Environment(\.texts) private var texts

    var body: some View {
        HStack(spacing: 12) {
            ProgressView()
                .accessibilityHidden(true)
            Text(verbatim: texts.resolve(sentence)).whole()
        }
    }
}

/// A field with its name above it, as a row of a form; the whole row takes the tap. The field says its
/// name itself, as its `accessibilityLabel`.
struct FieldRow<Field: View>: View {
    let name: LocalizedText
    /// Puts the cursor into the field.
    let focus: () -> Void
    @ViewBuilder let field: Field

    @Environment(\.texts) private var texts

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: texts.resolve(name))
                .font(.subheadline)
                .accessibilityHidden(true)
            field
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .background(Color(.secondarySystemGroupedBackground), in: .rect(cornerRadius: 20))
        .contentShape(.rect)
        .onTapGesture(perform: focus)
    }
}

extension View {
    /// Before iOS 26 the bar looks at a list only when it knows it: the lists here lie deeper than it looks, and
    /// their lines would pass under a bar without a ground. From iOS 26 on every list has the bar's own edge.
    func barWithGround() -> some View { modifier(BarWithGround()) }

    /// As the one of `UIScrollView`.
    func passesUnderBar() -> some View { modifier(PassesUnderBar()) }
}

extension UIScrollView {
    /// By itself iOS 26 only dims what passes under a bar: words could be read through its title, and a photo turned the
    /// title white. iOS 27 gives the bar a ground by itself.
    func passesUnderBar() {
        if #available(iOS 27, *) { return }
        if #available(iOS 26, *) { topEdgeEffect.style = .hard }
    }
}

private struct PassesUnderBar: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 27, *) {
            content
        } else if #available(iOS 26, *) {
            content.scrollEdgeEffectStyle(.hard, for: .top)
        } else {
            content
        }
    }
}

private struct BarWithGround: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content
        } else {
            content.toolbarBackground(.visible, for: .navigationBar)
        }
    }
}
