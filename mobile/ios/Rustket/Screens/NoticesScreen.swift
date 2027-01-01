import RustketKit
import SwiftUI

/// The way from "My account" to the third-party notices.
struct NoticesLine: View {
    let open: () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        // Beside the words of the largest sizes it would break them in the middle.
        let layout =
            textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .trailing, spacing: 4))
            : AnyLayout(HStackLayout(spacing: 12))
        Button(action: open) {
            layout {
                Text(verbatim: texts.resolve(L10n.legal_third_party))
                    .whole()
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "chevron.forward")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .frame(minHeight: 44)
            .background(Color(.secondarySystemGroupedBackground), in: .rect(cornerRadius: 20))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("home.notices")
    }
}

/// The third-party notices. The text lives only as long as the page.
struct NoticesScreen: View {
    @Environment(\.texts) private var texts
    @Environment(\.notices) private var file
    @State private var state = NoticesState.loading

    var body: some View {
        ZStack {
            Color(.systemBackground).ignoresSafeArea()
            switch state {
            case .loading: LateRing()
            case .shown(let blocks): NoticesText(blocks: blocks)
            case .failed: ScreenColumn(underBar: true) { ErrorLine(sentence: L10n.app_error) }
            }
        }
        .task {
            // It runs again when the page comes back on screen.
            guard state == .loading else { return }
            state = await file?.read() ?? .failed
            if state == .failed { Say.sentence(L10n.app_error, in: texts) }
        }
        .navigationTitle(Text(verbatim: texts.resolve(L10n.legal_third_party)))
        .navigationBarTitleDisplayMode(.inline)
    }
}

private struct NoticesText: View {
    let blocks: [NoticeBlock]

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(blocks.indices, id: \.self) { index in
                    NoticeText(block: blocks[index])
                        .accessibilityIdentifier("notices.\(index)")
                        .padding(.top, index > 0 && blocks[index].joint == .paragraph ? 12 : 0)
                }
            }
            .frame(maxWidth: 560)
            .padding(.horizontal, 20)
            .padding(.vertical, 24)
            .frame(maxWidth: .infinity)
        }
        .passesUnderBar()
    }
}

private struct NoticeText: View {
    let block: NoticeBlock

    var body: some View {
        Text(verbatim: block.title ?? block.text)
            .font(block.title == nil ? .footnote : .footnote.bold())
            .frame(maxWidth: .infinity, alignment: .leading)
            .textSelection(.enabled)
            .accessibilityAddTraits(block.title == nil ? [] : .isHeader)
    }
}

/// Of a short wait nothing is shown.
private struct LateRing: View {
    @Environment(\.texts) private var texts
    @State private var isLate = false

    var body: some View {
        ZStack {
            if isLate {
                ProgressView()
                    .accessibilityLabel(Text(verbatim: texts.resolve(L10n.sidebar_thread_loading)))
                    .accessibilityIdentifier("notices.loading")
            }
        }
        .task {
            do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
            isLate = true
        }
    }
}

extension EnvironmentValues {
    /// Nil: this build has none.
    var notices: NoticesFile? {
        get { self[NoticesKey.self] }
        set { self[NoticesKey.self] = newValue }
    }
}

private struct NoticesKey: EnvironmentKey {
    static let defaultValue = NoticesFile.bundled
}
