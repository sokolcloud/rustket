import SwiftUI

/// A thin bar that says something is on its way. The system's bar without a value is an empty track that
/// stands still.
struct SearchingBar: View {
    /// There is no connection: nothing is on its way.
    var waits = false
    var height: CGFloat = 4

    @Environment(\.accessibilityReduceMotion) private var reducesMotion
    @Environment(\.scenePhase) private var phase

    var body: some View {
        let isStill = waits || reducesMotion || phase != .active
        TimelineView(.animation(paused: isStill)) { time in
            GeometryReader { area in
                let width = area.size.width
                let part = width * 0.4
                // From wholly outside to wholly outside, in a second and a half.
                let way = time.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.5) / 1.5
                Capsule()
                    .fill(.tint)
                    .frame(width: part)
                    .offset(x: isStill ? (width - part) / 2 : -part + (width + part) * way)
            }
        }
        .frame(height: height)
        .background(Color(.quaternarySystemFill), ignoresSafeAreaEdges: [])
        .clipped()
        // Else VoiceOver's frame is as wide as what runs through the bar.
        .contentShape(.accessibility, .rect)
        .accessibilityElement(children: .ignore)
    }
}
