import RustketKit
import SwiftUI
import UIKit

typealias MessagePictures = RowPictures<UIImage>

extension EnvironmentValues {
    /// Those of the row.
    var messagePictures: MessagePictures? {
        get { self[MessagePicturesKey.self] }
        set { self[MessagePicturesKey.self] = newValue }
    }

    /// A tap on one does what `PictureTap` says. Else the tap belongs to what is around it.
    var triesPictures: Bool {
        get { self[TriesPicturesKey.self] }
        set { self[TriesPicturesKey.self] = newValue }
    }

    /// The files of the row: what opens its pictures, and what a tap on a line does.
    var rowFiles: RowFiles? {
        get { self[RowFilesKey.self] }
        set { self[RowFilesKey.self] = newValue }
    }
}

/// The same one for the same row, as a closure would not be: else each drawing of a row would draw its pictures too.
struct RowFiles: Equatable {
    let message: String
    let acts: TimelineActs

    static func == (one: Self, other: Self) -> Bool { one.message == other.message && one.acts === other.acts }

    func place(_ number: Int) -> FilePlace { FilePlace(message: message, number: number) }

    func id(_ number: Int) -> String { "row.\(message).file.\(number)" }
}

private struct RowFilesKey: EnvironmentKey {
    static var defaultValue: RowFiles? { nil }
}

private struct MessagePicturesKey: EnvironmentKey {
    static var defaultValue: MessagePictures? { nil }
}

private struct TriesPicturesKey: EnvironmentKey {
    static let defaultValue = false
}

/// The line of a picture's file, and the picture in its place below.
struct PictureParts: View, Unprinted {
    let file: FileLook
    let picture: PictureLook

    @Environment(\.messagePictures) private var pictures
    @Environment(\.triesPictures) private var tries
    @Environment(\.rowFiles) private var files

    #if DEBUG
        /// For a test: the number of a picture that is drawn.
        static var heard: ((Int) -> Void)?
    #endif

    var body: some View {
        #if DEBUG
            let _ = Self.heard?(picture.number)
        #endif
        let look = pictures?.look(picture) ?? .loading
        let tap = tries ? PictureTap.on(look.shown, hasOriginal: picture.original != nil) : .none
        VStack(alignment: .leading, spacing: 4) {
            FileLine(file: file)
            InPlace(place: picture.place) { PlaceContent(look: look, place: picture.place, tries: tries) }
                .background(Color(.secondarySystemBackground))
                .clipShape(.rect(cornerRadius: 10))
                // For a walk alone: to VoiceOver the row is one element.
                // The place itself has the name, and the symbol in it keeps its own.
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier(files.map { "row.\($0.message).picture.\(picture.number)" } ?? "")
        }
        // With the line it is large enough for a finger, whatever the picture's place is.
        .contentShape(.rect)
        .gesture(
            TapGesture().onEnded { act(tap) }, including: tap == .none ? .subviews : .all)
    }

    private func act(_ tap: PictureTap) {
        switch tap {
        case .viewer: if let files { files.acts.openPicture(files.place(picture.number)) }
        case .retry: pictures?.again(picture)
        case .file: if let files { files.acts.tapFile(files.place(picture.number)) }
        case .none: break
        }
    }
}

/// As large as the place, whatever stands in it, and smaller only where the row is.
private struct InPlace: Layout {
    let place: PicturePlace

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let place = place.within(proposal.width ?? .infinity)
        return CGSize(width: place.width, height: place.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for view in subviews {
            view.place(
                at: CGPoint(x: bounds.midX, y: bounds.midY), anchor: .center, proposal: ProposedViewSize(bounds.size))
        }
    }
}

private struct PlaceContent: View, Unprinted {
    let look: PictureLoader<UIImage>.Look
    let place: PicturePlace
    let tries: Bool

    @Environment(\.texts) private var texts

    var body: some View {
        switch look {
        case .there(.picture(let image)):
            Image(uiImage: image)
                .resizable()
                .scaledToFit()
                .accessibilityIgnoresInvertColors()
                .comesAtOnce()
        case .failed where tries:
            Reason(symbol: "arrow.clockwise", words: texts.resolve(L10n.mobile_room_image_failed), side: side)
                .comesAtOnce()
        // A tap is not for it, so nothing asks for one.
        case .failed:
            PlaceSymbol(name: "exclamationmark.triangle", side: side).comesAtOnce()
        case .loading:
            PlaceSymbol(name: FileSymbol.picture.symbol, side: side).comesAtOnce()
        case .never, .there(.letter):
            Reason(
                symbol: FileSymbol.other.symbol, words: texts.resolve(L10n.mobile_viewer_not_a_picture), side: side
            )
            .comesAtOnce()
        }
    }

    /// Of a symbol. It grows with the place and not with the text.
    private var side: CGFloat { min(28, place.shorter * 0.6) }
}

private struct PlaceSymbol: View {
    let name: String
    let side: CGFloat

    var body: some View {
        Image(systemName: name)
            .resizable()
            .scaledToFit()
            .foregroundStyle(Color(.secondaryText))
            .frame(width: side, height: side)
    }
}

/// Why there is no picture. Its words stand there only where they have room without a cut, and no word is broken.
private struct Reason: View {
    let symbol: String
    let words: String
    let side: CGFloat

    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.legibilityWeight) private var weight

    private static let margin: CGFloat = 8

    var body: some View {
        ViewThatFits(in: .horizontal) {
            ViewThatFits(in: .vertical) {
                VStack(spacing: 6) {
                    PlaceSymbol(name: symbol, side: side)
                    Text(verbatim: words)
                        .font(.footnote)
                        .foregroundStyle(Color(.secondaryText))
                        .multilineTextAlignment(.center)
                        .whole()
                }
                .padding(Self.margin)
                PlaceSymbol(name: symbol, side: side)
            }
            .frame(idealWidth: longestWord + 2 * Self.margin)
            PlaceSymbol(name: symbol, side: side)
        }
    }

    /// The widest part of the words that no line breaks, as the language breaks its lines.
    private var longestWord: CGFloat {
        let traits = UITraitCollection { traits in
            traits.preferredContentSizeCategory = UIContentSizeCategory(textSize)
            traits.legibilityWeight = weight == .bold ? .bold : .regular
        }
        let font = UIFont.preferredFont(forTextStyle: .footnote, compatibleWith: traits)
        let all = words as CFString
        let tokens = CFStringTokenizerCreate(
            nil, all, CFRange(location: 0, length: CFStringGetLength(all)), kCFStringTokenizerUnitLineBreak, nil)
        var widest: CGFloat = 0
        while !CFStringTokenizerAdvanceToNextToken(tokens).isEmpty {
            let range = CFStringTokenizerGetCurrentTokenRange(tokens)
            let word = (words as NSString).substring(with: NSRange(location: range.location, length: range.length))
                .trimmingCharacters(in: .whitespaces)
            widest = max(widest, (word as NSString).size(withAttributes: [.font: font]).width)
        }
        return widest.rounded(.up)
    }
}
