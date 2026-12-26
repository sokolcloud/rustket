import RustketCore
import RustketKit
import SwiftUI

/// Says above the rooms that they are not live, and why. Plain text: the connection's voice is `HomeStack`'s.
struct ConnectionStrip: View, Unprinted {
    let lines: [StatusLine]
    let retry: () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        let offer = lines.firstIndex(where: \.retry)
        VStack(alignment: .leading, spacing: 4) {
            ForEach(lines.indices, id: \.self) { number in
                if number == offer {
                    // By the text's size, not by what fits: a countdown would move the button about.
                    let layout =
                        textSize.isAccessibilitySize
                        ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
                        : AnyLayout(HStackLayout(spacing: 12))
                    layout {
                        words(number)
                        Button(action: retry) {
                            Text(verbatim: texts.resolve(L10n.connection_retry))
                                .fontWeight(.semibold)
                                .frame(minWidth: 44, minHeight: 44)
                                .contentShape(.rect)
                        }
                        .buttonStyle(.borderless)
                        .accessibilityIdentifier("strip.retry")
                    }
                    .comesAtOnce()
                } else {
                    words(number)
                }
            }
        }
        .font(.subheadline)
        .padding(.horizontal, 16)
        .padding(.vertical, 6)
        // On the strip's own ground, up behind the bar.
        .background(Color(.secondarySystemBackground), ignoresSafeAreaEdges: [.top, .horizontal])
    }

    private func words(_ number: Int) -> some View {
        let line = lines[number]
        // In the middle, as the button is: a shorter sentence stands together with its countdown.
        return ZStack(alignment: .leading) {
            // Holds the room of the reason that joins the sentence at the second attempt.
            if let room = line.textRoom {
                words(room, line).hidden().accessibilityHidden(true)
            }
            words(line.text, line)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("strip.\(number)")
        .comesAtOnce()
    }

    private func words(_ sentence: LocalizedText, _ line: StatusLine) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: texts.resolve(sentence))
            if let detail = line.detail {
                ZStack(alignment: .topLeading) {
                    // Holds the room of the longest countdown: the strip has one height from try to try.
                    if let room = line.detailRoom {
                        Text(verbatim: texts.resolve(room))
                            .monospacedDigit()
                            .hidden()
                            .accessibilityHidden(true)
                    }
                    Text(verbatim: texts.resolve(detail))
                        .monospacedDigit()
                        .foregroundStyle(Color(.secondaryText))
                        .comesAtOnce()
                }
            }
        }
    }
}

extension AccountModel {
    func stripLines(in language: TextLanguage, savedRows: Bool = false) -> [StatusLine] {
        let formats = RoomFormats(language)
        return strip.lines(savedRows: savedRows) { formats.saved($0, now: .now) }
    }

    /// "Retry now" was tapped.
    func retryConnection(in texts: Texts) {
        reconnect()
        said.tapped()
        Say.sentence(L10n.connection_connecting, in: texts)
    }
}
