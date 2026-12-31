import RustketCore
import RustketKit
import SwiftUI

extension RowFiles {
    @MainActor
    func state(of file: MessageFile) -> DownloadState { acts.files?.state(of: file) ?? .idle }

    @MainActor
    func sound(_ number: Int) -> SoundModel.Phase? { acts.files?.sound(at: place(number)) }

    @MainActor
    func isPreparing(_ number: Int) -> Bool { acts.files?.isPreparing(place(number)) == true }

    /// What is said of a file that does not simply stand there.
    struct Words: Equatable, Unprinted {
        let text: LocalizedText
        /// Room is kept for these.
        var longest: LocalizedText?
        var isError = false
        /// A tap may end otherwise.
        var retries = false
    }

    @MainActor
    func words(_ file: MessageFile) -> Words? {
        if isPreparing(file.number) { return Words(text: FileWords.preparing) }
        switch state(of: file) {
        case .running:
            let state = state(of: file)
            return acts.context.flatMap { context in
                FileWords.progress(state, in: context).map {
                    Words(text: $0, longest: FileWords.longest(state, in: context))
                }
            }
        case .failed(let why): return Words(text: why.text, isError: true, retries: why.mayPass)
        case .idle, .there:
            return sound(file.number) == .failed ? Words(text: SoundModel.words, isError: true) : nil
        }
    }
}

/// The line of a file: its name, and what is known of it. That of a file which can be loaded is a button over its whole
/// width; a sound has its player below. A picture takes the tap with what stands under its line.
struct FileLine: View, Unprinted {
    let file: FileLook

    @Environment(\.rowFiles) private var files
    /// Not in a quote, nor in a covered row.
    @Environment(\.triesPictures) private var tries

    #if DEBUG
        /// For a test: the number of a file whose line is drawn.
        static var heard: ((Int) -> Void)?
    #endif

    var body: some View {
        #if DEBUG
            let _ = file.file.map { Self.heard?($0.number) }
        #endif
        if tries, let files, files.acts.files != nil, let whole = file.file {
            if file.picture != nil {
                FileCard { FileWordsLine(file: file, live: Live(files: files, file: whole)).cardInsets() }
            } else {
                button(Live(files: files, file: whole))
            }
        } else {
            FileCard { FileWordsLine(file: file, live: nil).cardInsets() }
        }
    }

    private func button(_ live: Live) -> some View {
        FileCard {
            VStack(alignment: .leading, spacing: 0) {
                Button {
                    live.files.acts.tapFile(live.place)
                } label: {
                    FileWordsLine(file: file, live: live)
                        .cardInsets(bottom: live.file.kind == .audio ? 0 : 8)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier(live.id)
                if live.file.kind == .audio, let model = live.files.acts.files {
                    SoundBar(files: model, place: live.place)
                        .anchorPreference(key: SoundPlaces.self, value: .bounds) {
                            [SoundPlaces.Place(number: live.file.number, title: file.spokenTitle, bounds: $0)]
                        }
                        .padding(.horizontal, 12)
                        .padding(.bottom, 8)
                }
            }
        }
        // As wide whatever is said in it.
        .frame(maxWidth: 440, alignment: .leading)
    }

    /// A file with its row.
    struct Live {
        let files: RowFiles
        let file: MessageFile

        var place: FilePlace { files.place(file.number) }
        var id: String { files.id(file.number) }
    }
}

private struct FileCard<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        content
            .font(.subheadline)
            .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 10))
    }
}

extension View {
    /// Within the part of the card that is touched.
    fileprivate func cardInsets(bottom: CGFloat = 8) -> some View {
        padding(.horizontal, 12).padding(.top, 8).padding(.bottom, bottom)
    }
}

private struct FileWordsLine: View, Unprinted {
    let file: FileLook
    let live: FileLine.Live?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            FileSign(symbol: file.symbol, live: live)
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    if file.lock != nil {
                        Image(systemName: "lock")
                            .imageScale(.small)
                            .foregroundStyle(Color(.secondaryText))
                            .comesAtOnce()
                    }
                    Text(verbatim: file.title.name()).fontWeight(.medium).whole()
                }
                if let live {
                    FileDetails(details: file.details, live: live)
                } else if let details = file.details {
                    QuietWords(text: details).comesAtOnce()
                }
            }
            .multilineTextAlignment(.leading)
            .whole()
        }
    }
}

private struct QuietWords: View, Unprinted {
    let text: String

    var body: some View {
        Text(verbatim: text).font(.footnote).foregroundStyle(Color(.secondaryText))
    }
}

/// The symbol of a file; in its place, and no larger, a ring while the file loads. Drawn anew with each word of it.
private struct FileSign: View, Unprinted {
    let symbol: FileSymbol
    let live: FileLine.Live?

    var body: some View {
        let state = live.map { $0.files.state(of: $0.file) }
        let sound = live.flatMap { $0.files.sound($0.file.number) }
        ZStack {
            // All of them: the names beside it do not move.
            ForEach([symbol.symbol, "play.fill", "pause.fill"], id: \.self) { Image(systemName: $0).hidden() }
            if case .running? = state {
                LoadingRing(share: state.flatMap(FileWords.share)).comesAtOnce()
            } else if sound == .loading || live.map({ $0.files.isPreparing($0.file.number) }) == true {
                LoadingRing(share: nil).comesAtOnce()
            } else {
                Image(systemName: name(sound))
                    .foregroundStyle(isPlayer ? Color.accentColor : Color(.secondaryText))
                    .comesAtOnce()
            }
        }
    }

    private var isPlayer: Bool { live != nil && symbol == .audio }

    private func name(_ sound: SoundModel.Phase?) -> String {
        isPlayer ? sound == .playing ? "pause.fill" : "play.fill" : symbol.symbol
    }
}

/// With the sign of what a tap does.
private struct LoadingRing: View {
    /// Nil: not known. It turns then.
    let share: Double?

    @ScaledMetric(relativeTo: .subheadline) private var side: CGFloat = 20

    var body: some View {
        // The place is that of the symbol: it may be drawn a little over it.
        Color.clear.frame(width: 1, height: 1).overlay {
            ZStack {
                Circle().stroke(Color(.separator), lineWidth: 2)
                if let share {
                    Circle().trim(from: 0, to: max(0.03, share))
                        .stroke(Color.accentColor, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                        .rotationEffect(.degrees(-90))
                        .comesAtOnce()
                } else {
                    TurningArc().comesAtOnce()
                }
                RoundedRectangle(cornerRadius: 1).fill(Color.accentColor).frame(width: side * 0.3, height: side * 0.3)
            }
            .frame(width: side, height: side)
        }
    }
}

private struct TurningArc: View {
    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30)) { time in
            let turn = time.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1)
            Circle().trim(from: 0, to: 0.25)
                .stroke(Color.accentColor, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                .rotationEffect(.degrees(turn * 360))
        }
    }
}

/// The line under the name: what is known of the file, or how it stands. One line of it is always there, and while the
/// file loads as many as its longest words need, so no word of them moves anything; where the words need more than that
/// (large text, why it failed) the list holds its place.
struct FileDetails: View, Unprinted {
    let details: String?
    let live: FileLine.Live

    @Environment(\.texts) private var texts

    #if DEBUG
        /// For a test: this one was drawn.
        static var heard: (() -> Void)?
    #endif

    var body: some View {
        #if DEBUG
            let _ = Self.heard?()
        #endif
        let words = live.files.words(live.file)
        ZStack(alignment: .topLeading) {
            Text(verbatim: words?.longest.map(texts.resolve) ?? FileWords.blank)
                .font(.footnote.monospacedDigit())
                .hidden()
            if let words {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: texts.resolve(words.text))
                        .font(.footnote.monospacedDigit())
                        .foregroundStyle(words.isError ? Color(.errorText) : Color(.secondaryText))
                        .whole()
                    if words.retries {
                        Text(verbatim: texts.resolve(L10n.room_timeline_retry))
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(Color.accentColor)
                            .comesAtOnce()
                    }
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("\(live.id).state")
                .comesAtOnce()
            } else if let details {
                QuietWords(text: details).comesAtOnce()
            }
        }
    }
}

extension FileSymbol {
    var symbol: String {
        switch self {
        case .picture: return "photo"
        case .audio: return "waveform"
        case .video: return "play.rectangle"
        case .other: return "doc"
        }
    }
}
