import RustketCore
import RustketKit
import SwiftUI

/// The place in a sound, its time and its length. As high whether the sound plays or was never started.
struct SoundBar: View, Unprinted {
    let files: RoomFiles
    let place: FilePlace

    /// So often the time is drawn.
    static let pause: TimeInterval = 0.25

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize
    /// Under the finger.
    @State private var pulled: Double?

    #if DEBUG
        /// For a test: it was drawn.
        static var heard: (() -> Void)?
    #endif

    var body: some View {
        let phase = files.sound(at: place)
        let length = files.length(at: place)
        let isOpen = phase == .playing || phase == .paused
        TimelineView(.animation(minimumInterval: Self.pause, paused: phase != .playing)) { _ in
            #if DEBUG
                let _ = Self.heard?()
            #endif
            let now = pulled ?? files.position(at: place)
            let layout =
                textSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 10))
            layout {
                Slider(
                    value: Binding(get: { length == nil ? 0 : min(now, length ?? 0) }, set: { pulled = $0 }),
                    in: 0...(length ?? 1)
                ) { isPulling in
                    if !isPulling { letGo() }
                }
                .disabled(length == nil)
                .frame(minWidth: 80, minHeight: 44)
                .accessibilityIdentifier(isOpen ? "player.place" : "")
                ZStack(alignment: .trailing) {
                    // The room of the longest time.
                    Text(verbatim: words(length ?? 0, of: length)).hidden()
                    if isOpen {
                        Text(verbatim: words(now, of: length))
                            .accessibilityIdentifier("player.time")
                            .comesAtOnce()
                    }
                }
                .font(.footnote.monospacedDigit())
                .foregroundStyle(Color(.secondaryText))
            }
        }
    }

    private func letGo() {
        if let pulled { files.seek(at: place, to: pulled) }
        pulled = nil
    }

    private func words(_ position: Double, of length: Double?) -> String {
        SoundTimes.shown(position, of: length).map(texts.resolve) ?? SoundTimes.digits(position)
    }
}

/// Where the players of a row lie.
struct SoundPlaces: PreferenceKey {
    struct Place: Unprinted {
        let number: Int
        let title: String
        let bounds: Anchor<CGRect>
    }

    static var defaultValue: [Place] { [] }

    static func reduce(value: inout [Place], nextValue: () -> [Place]) { value += nextValue() }
}

/// The players of a row for VoiceOver, which has the row as one element.
struct SoundEars: View, Unprinted {
    let places: [SoundPlaces.Place]
    let files: RowFiles

    var body: some View {
        if !places.isEmpty {
            GeometryReader { room in
                ForEach(places, id: \.number) { place in
                    let frame = room[place.bounds]
                    if let model = files.acts.files {
                        SoundEar(files: model, place: files.place(place.number), title: place.title) {
                            files.acts.tapFile(files.place(place.number))
                        }
                        .frame(width: frame.width, height: frame.height)
                        .accessibilityIdentifier("\(files.id(place.number)).player")
                        .position(x: frame.midX, y: frame.midY)
                    }
                }
            }
            .allowsHitTesting(false)
        }
    }
}

/// One player as an element: a double tap plays, a swipe up or down goes to another place.
struct SoundEar: View, Unprinted {
    let files: RoomFiles
    let place: FilePlace
    let title: String
    let tap: () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        let phase = files.sound(at: place)
        TimelineView(.animation(minimumInterval: 1, paused: phase != .playing)) { _ in
            Color.clear
                .contentShape(.accessibility, .rect)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(Text(verbatim: [texts.resolve(name(phase)), title].joined(separator: ", ")))
                .accessibilityValue(Text(verbatim: value(phase)))
                .accessibilityAddTraits(.isButton)
                .accessibilityAction { tap() }
                // Also before it plays: another element would lose VoiceOver.
                .accessibilityAdjustableAction(step)
        }
    }

    private func name(_ phase: SoundModel.Phase?) -> LocalizedText {
        FileWords.tap(.audio, .idle, phase, isPreparing: files.isPreparing(place))
    }

    private func value(_ phase: SoundModel.Phase?) -> String {
        guard let phase else { return "" }
        var words = [FileWords.state(phase).map(texts.resolve)].compactMap { $0 }
        if phase == .playing || phase == .paused {
            let (now, length) = (files.position(at: place), files.length(at: place))
            let said = SoundTimes.words(now, in: texts)
            words.append(
                length.map {
                    texts.resolve(L10n.mobile_audio_time(length: SoundTimes.words($0, in: texts), position: said))
                } ?? said)
        }
        return words.joined(separator: ", ")
    }

    private func step(_ way: AccessibilityAdjustmentDirection) {
        guard let length = files.length(at: place) else { return }
        let by = SoundTimes.step(length)
        switch way {
        case .increment: files.seek(at: place, to: files.position(at: place) + by)
        case .decrement: files.seek(at: place, to: files.position(at: place) - by)
        @unknown default: break
        }
    }
}
