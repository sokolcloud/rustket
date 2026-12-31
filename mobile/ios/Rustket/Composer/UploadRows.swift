import RustketKit
import SwiftUI

/// What the strip over the composer asks of its owner, by a file's id.
@MainActor
struct UploadActs {
    enum Act { case cancel, retry, discard }

    /// How much of one has gone; nil: the file is not there any more.
    var share: (String) -> UploadShare? = { _ in nil }
    /// "42%", in the app's language.
    var percent: (Int) -> String = { _ in String() }
    var act: (Act, String) -> Void = { _, _ in }
}

/// The files on their way and those that did not get there, one under the other.
struct UploadRows: View, Unprinted {
    let rows: [ComposerValue.Upload]
    let acts: UploadActs

    var body: some View {
        VStack(spacing: 0) {
            ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                UploadRowView(row: row, number: index + 1, acts: acts)
            }
        }
        .frame(maxWidth: .infinity)
    }
}

/// The same in its place, which can have less room than all of them.
struct UploadArea: View, Unprinted {
    let rows: [ComposerValue.Upload]
    let acts: UploadActs

    var body: some View {
        ScrollView { UploadRows(rows: rows, acts: acts) }
            .scrollBounceBehavior(.basedOnSize)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("uploads")
    }
}

private struct UploadRowView: View, Unprinted {
    let row: ComposerValue.Upload
    let number: Int
    let acts: UploadActs

    @Environment(\.dynamicTypeSize) private var textSize

    private var id: String { "upload.\(number)" }

    var body: some View {
        // Words for buttons take a line of their own at the largest sizes, a cross never.
        let isUnder = textSize.isAccessibilitySize && row.shows == .failed && row.busy == nil
        let layout =
            isUnder
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 8))
        layout {
            words
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier(id)
            buttons
        }
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .comesAtOnce()
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 2) {
            if row.shows == .progress {
                UploadWay(name: name, share: acts.share(row.id), percent: acts.percent)
            } else {
                name
            }
            if let text = row.text {
                if row.shows == .failed {
                    SymbolLine(symbol: "exclamationmark.circle.fill", text: text, color: Color(.errorText))
                } else {
                    grey(text)
                }
            }
            if let behind = row.behind { grey(behind) }
        }
        .font(.footnote)
        .padding(.vertical, 6)
    }

    /// One can be very long. By ear it is whole.
    private var name: some View {
        Text(verbatim: row.name).lineLimit(2).truncationMode(.middle).accessibilityLabel(Text(verbatim: row.name))
    }

    private func grey(_ text: String) -> some View {
        Text(verbatim: text).whole().foregroundStyle(Color(.secondaryText))
    }

    @ViewBuilder private var buttons: some View {
        if let busy = row.busy {
            ProgressView()
                .frame(width: 44, height: 44)
                .accessibilityLabel(Text(verbatim: busy))
        } else if row.shows == .failed {
            HStack(spacing: 4) {
                if let retry = row.retry { button(retry, "retry", .retry) }
                button(row.end, "discard", .discard)
            }
            // At the edge of the words when it stands under them.
            .padding(.leading, textSize.isAccessibilitySize ? -8 : 0)
        } else {
            Button {
                acts.act(.cancel, row.id)
            } label: {
                Image(systemName: "xmark")
                    .font(.body.weight(.medium))
                    .imageScale(.small)
                    .foregroundStyle(Color(.secondaryText))
                    .frame(width: 44, height: 44)
                    .contentShape(.rect)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(Text(verbatim: row.end.spoken))
            .accessibilityIdentifier("\(id).cancel")
        }
    }

    private func button(_ words: ComposerValue.Upload.Button, _ name: String, _ act: UploadActs.Act) -> some View {
        Button {
            acts.act(act, row.id)
        } label: {
            Text(verbatim: words.text).whole().font(.footnote.weight(.semibold))
                .padding(.horizontal, 8)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.borderless)
        .accessibilityLabel(Text(verbatim: words.spoken))
        .accessibilityIdentifier("\(id).\(name)")
    }
}

/// The name over its bar: all that is drawn anew when more of the file has gone.
private struct UploadWay<Name: View>: View {
    let name: Name
    let share: UploadShare?
    let percent: (Int) -> String

    var body: some View {
        #if DEBUG
            let _ = UploadsDrawn.note()
        #endif
        let done = share?.percent
        VStack(alignment: .leading, spacing: 6) {
            name
            ProgressView(value: Double(done ?? 0), total: 100)
                .accessibilityHidden(true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityValue(Text(verbatim: done.map(percent) ?? String()))
    }
}

#if DEBUG
    /// For a test: how often the lines of files on their way were drawn.
    @MainActor
    enum UploadsDrawn {
        static var count = 0

        static func note() { count += 1 }
    }
#endif
