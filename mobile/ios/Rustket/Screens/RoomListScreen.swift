import RustketCore
import RustketKit
import SwiftUI

/// One workspace's rooms, under a bar with its name, the workspaces' menu and one's own avatar.
struct RoomListScreen: View {
    let app: AppModel
    let account: AccountModel
    let onTitle: AccessibilityFocusState<Bool>.Binding

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.scenePhase) private var phase
    /// Read again every minute and at each return.
    @State private var now = RowClock.now
    @State private var stripHeight: CGFloat = 0

    var body: some View {
        let isLarge = textSize.isAccessibilitySize
        let hasStrip = account.strip.isShown
        let head = ListRules.head(memoryOnly: account.rooms.showsSecretsInMemory, strip: hasStrip, large: isLarge)
        // The strip lies over the area, and what it covers does not count as seen: no row moves when it comes.
        let covered = hasStrip && !isLarge ? stripHeight : 0
        area(head, covered: covered)
            .overlay(alignment: .top) {
                if hasStrip, !isLarge {
                    StripOverRooms(account: account)
                        .onGeometryChange(for: CGFloat.self) {
                            $0.size.height
                        } action: {
                            stripHeight = $0
                        }
                }
            }
            .navigationTitle(Text(verbatim: app.label(account)))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { bar }
            .onChange(of: app.showsSecretsInMemory, initial: true) { _, isInMemory in
                account.rooms.offer(secretsInMemory: isInMemory)
            }
            .task(id: phase) {
                guard phase == .active else { return }
                while !Task.isCancelled {
                    now = RowClock.now
                    do { try await Task.sleep(for: .seconds(60)) } catch { return }
                }
            }
    }

    @ViewBuilder
    private func area(_ head: [HeadPart], covered: CGFloat) -> some View {
        switch account.rooms.content {
        case .rooms:
            RoomCollection(
                head: head.map(line), items: account.rooms.shown.items,
                drawing: RowDrawing(
                    now: now, formats: RoomFormats(texts.language, zone: RowClock.zone),
                    presence: account.showsPresence),
                covered: covered, texts: texts, rooms: account.rooms, retry: retry, act: act
            )
            .ignoresSafeArea()
        case .loading, .searching:
            WithoutRooms(head: head.map(line), covered: covered, retry: retry) {
                VStack(spacing: 16) {
                    ProgressView()
                        .controlSize(.large)
                        .accessibilityHidden(true)
                    Text(verbatim: texts.resolve(L10n.app_loading_rooms))
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("rooms.loading")
            }
            .onHold { account.rooms.touch($0) }
        case .noRooms, .nothingFound:
            WithoutRooms(head: head.map(line), covered: covered, retry: retry) {
                Text(verbatim: texts.resolve(L10n.sidebar_no_rooms))
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityIdentifier("rooms.empty")
            }
            .onHold { account.rooms.touch($0) }
        }
    }

    private func line(_ part: HeadPart) -> HeadLine {
        switch part {
        case .strip: return .strip(account.stripLines(in: texts.language))
        case .secrets: return .secrets
        }
    }

    private func retry() { account.retryConnection(in: texts) }

    private func act(_ item: RoomItem) {
        guard app.showsRooms(of: account.id) else { return }
        switch item {
        case .header(let header): account.rooms.toggle(header.id)
        case .room(let row, _): app.open(.room(rid: row.rid))
        }
    }

    /// The bar's own button style is 36 points high too.
    private var menu: some View {
        WorkspaceMenu(app: app).menuStyle(.button).buttonStyle(.plain)
    }

    @ToolbarContentBuilder private var bar: some ToolbarContent {
        ToolbarItem(placement: .principal) {
            Text(verbatim: app.label(account))
                .font(.headline)
                .lineLimit(2)
                .multilineTextAlignment(.center)
                // The bar does not grow.
                .dynamicTypeSize(...DynamicTypeSize.xxLarge)
                .accessibilityLabel(
                    Text(verbatim: SpokenRules.rooms(workspace: app.label(account), texts: texts))
                )
                .accessibilityAddTraits(.isHeader)
                .accessibilityFocused(onTitle)
                .accessibilityIdentifier("rooms.title")
        }
        if #available(iOS 26, *) {
            // Without the bar's glass: in the dark it makes the avatar's letter too pale, and around the menu it
            // leaves a tap only the middle 36 points of the height.
            ToolbarItem(placement: .topBarLeading) { menu }.sharedBackgroundVisibility(.hidden)
            ToolbarItem(placement: .topBarTrailing) { AccountButton(app: app, account: account) }
                .sharedBackgroundVisibility(.hidden)
        } else {
            ToolbarItem(placement: .topBarLeading) { menu }
            ToolbarItem(placement: .topBarTrailing) { AccountButton(app: app, account: account) }
        }
    }
}

/// Reads the lines by itself: a countdown does not draw the rooms again.
private struct StripOverRooms: View {
    let account: AccountModel

    @Environment(\.texts) private var texts

    var body: some View {
        ConnectionStrip(lines: account.stripLines(in: texts.language)) { account.retryConnection(in: texts) }
    }
}

/// One's own avatar, which leads to "My account".
private struct AccountButton: View {
    let app: AppModel
    let account: AccountModel

    @Environment(\.texts) private var texts

    var body: some View {
        // Never "Invisible": that the person chose it is not known here.
        let status = account.showsPresence ? account.state.me?.status : nil
        let name = Labels.who(account.state.me, account.info) ?? app.label(account)
        let label = texts.resolve(
            status.map { L10n.mobile_account_open(status: RowRules.presenceText($0)) } ?? L10n.account_title)
        Button {
            app.open(.account)
        } label: {
            Avatar(name: name, kind: .direct, presence: status, side: 30)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityShowsLargeContentViewer { Label(label, systemImage: "person.crop.circle") }
        .accessibilityIdentifier("rooms.account")
    }
}

/// The area without a list: what stands at its top, and one thing in the middle.
private struct WithoutRooms<Content: View>: View, Unprinted {
    let head: [HeadLine]
    let covered: CGFloat
    let retry: () -> Void
    @ViewBuilder let content: Content

    var body: some View {
        GeometryReader { area in
            ScrollView {
                VStack(spacing: 0) {
                    ForEach(head) { HeadLineView(line: $0, retry: retry) }
                    content
                        .multilineTextAlignment(.center)
                        .padding(24)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
                .frame(minHeight: max(0, area.size.height - covered))
            }
            .contentMargins(.top, covered, for: .scrollContent)
            .scrollBounceBehavior(.basedOnSize)
        }
    }
}

/// What can stand above the rooms, scrolling with them.
enum HeadLine: Equatable, Identifiable, Unprinted {
    case strip([StatusLine])
    case secrets

    var id: HeadPart {
        switch self {
        case .strip: return .strip
        case .secrets: return .secrets
        }
    }
}

struct HeadLineView: View, Unprinted {
    let line: HeadLine
    let retry: () -> Void

    var body: some View {
        switch line {
        case .strip(let lines):
            ConnectionStrip(lines: lines, retry: retry)
                // Else the first line has the size of the ground for VoiceOver.
                .accessibilityElement(children: .contain)
                // Beside a turned phone's screen edges the line ends before them, its ground does not.
                .background {
                    Color(.secondarySystemBackground)
                        .padding(.horizontal, -100)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
        case .secrets:
            SecretsInMemoryLine(identifier: "rooms.secrets")
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
        }
    }
}
