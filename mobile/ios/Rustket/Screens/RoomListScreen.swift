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
    @Environment(\.avatars) private var avatars
    @Environment(LowerBars.self) private var lowerBars: LowerBars?
    /// Read again every minute and at each return.
    @State private var now = RowClock.now
    @State private var stripHeight: CGFloat = 0
    @State private var isDisplayOpen = false

    var body: some View {
        let isLarge = textSize.isAccessibilitySize
        let hasStrip = account.strip.isShown
        let head = ListRules.head(
            memoryOnly: account.rooms.showsSecretsInMemory, strip: hasStrip, encryption: account.rooms.banner != nil,
            large: isLarge)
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
            .barWithGround()
            .toolbar { bar }
            .modifier(RoomSearch(rooms: account.rooms, isCovered: { isCovered }))
            .sheet(isPresented: $isDisplayOpen) { DisplaySheet(prefs: app.roomPrefs) }
            // Nobody would see under the sheet what a link brings.
            .onChange(of: app.places) { isDisplayOpen = false }
            .onChange(of: app.warning?.id) { isDisplayOpen = false }
            .onChange(of: app.messages.current?.id) { _, message in
                if message != nil { isDisplayOpen = false }
            }
            .hasLowerBar(account.id)
            .onChange(of: app.showsSecretsInMemory, initial: true) { _, isInMemory in
                account.rooms.offer(secretsInMemory: isInMemory)
            }
            .onChange(of: account.encryption.banner, initial: true) { account.rooms.offer(banner: $1) }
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
                head: head.compactMap(line), items: account.rooms.shown.items,
                drawing: RowDrawing(
                    now: now, formats: RoomFormats(texts.language, zone: RowClock.zone),
                    presence: account.showsPresence),
                covered: covered, coveredBelow: lowerBars?.message ?? 0, texts: texts, avatars: avatars,
                rooms: account.rooms, retry: retry, keys: keys, act: act
            )
            .ignoresSafeArea()
        case .searching:
            WithoutRooms(head: head.compactMap(line), covered: covered, retry: retry, keys: keys) {
                SearchingBar(waits: account.strip.isShown)
                    .accessibilityLabel(Text(verbatim: texts.resolve(L10n.sidebar_thread_loading)))
                    .accessibilityIdentifier("rooms.searching")
                Spacer(minLength: 0)
            }
            .onHold { account.rooms.touch($0) }
        case .loading:
            WithoutRooms(head: head.compactMap(line), covered: covered, retry: retry, keys: keys) {
                VStack(spacing: 16) {
                    ProgressView()
                        .controlSize(.large)
                        .accessibilityHidden(true)
                    Text(verbatim: texts.resolve(L10n.app_loading_rooms))
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("rooms.loading")
                .inTheMiddle()
            }
            .onHold { account.rooms.touch($0) }
        case .noRooms:
            nothing(L10n.sidebar_no_rooms, "rooms.empty", head, covered: covered)
        case .nothingFound:
            nothing(L10n.mobile_rooms_none_match, "rooms.none", head, covered: covered)
        }
    }

    private func nothing(_ sentence: LocalizedText, _ id: String, _ head: [HeadPart], covered: CGFloat) -> some View {
        WithoutRooms(head: head.compactMap(line), covered: covered, retry: retry, keys: keys) {
            Text(verbatim: texts.resolve(sentence))
                .foregroundStyle(Color(.secondaryText))
                .accessibilityIdentifier(id)
                .inTheMiddle()
        }
        .onHold { account.rooms.touch($0) }
    }

    private var isCovered: Bool { !app.showsRooms(of: account.id) || isDisplayOpen }

    private func line(_ part: HeadPart) -> HeadLine? {
        switch part {
        case .strip: return .strip(account.stripLines(in: texts.language))
        case .encryption: return account.rooms.banner.map(HeadLine.encryption)
        case .secrets: return .secrets
        }
    }

    private var keys: KeysActs {
        KeysActs(
            open: { [app, id = account.id] in app.openKeys(of: id) },
            retry: { [keys = account.encryption] in keys.retry() },
            later: { [keys = account.encryption] in keys.later() })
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
            // Without the bar's glass: in the dark it makes the avatar's letter too pale, and around a button of
            // ours it leaves a tap only the middle 36 points of the height.
            ToolbarItem(placement: .topBarLeading) { menu }.sharedBackgroundVisibility(.hidden)
            ToolbarItem(placement: .topBarTrailing) { displayButton }.sharedBackgroundVisibility(.hidden)
            ToolbarItem(placement: .topBarTrailing) { AccountButton(app: app, account: account) }
                .sharedBackgroundVisibility(.hidden)
        } else {
            ToolbarItem(placement: .topBarLeading) { menu }
            ToolbarItem(placement: .topBarTrailing) { displayButton }
            ToolbarItem(placement: .topBarTrailing) { AccountButton(app: app, account: account) }
        }
    }

    private var displayButton: some View {
        let name = texts.resolve(L10n.mobile_rooms_view_title)
        return Button {
            isDisplayOpen = true
        } label: {
            Image(systemName: "line.3.horizontal.decrease")
                .font(.title2)
                // As the symbol of the workspaces.
                .dynamicTypeSize(...DynamicTypeSize.accessibility1)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .disabled(app.roomPrefs.prefs == nil)
        .accessibilityLabel(Text(verbatim: name))
        .accessibilityShowsLargeContentViewer { Label(name, systemImage: "line.3.horizontal.decrease") }
        .accessibilityIdentifier("rooms.display")
    }
}

/// Reads the lines by itself: a countdown does not draw the rooms again.
struct StripOverRooms: View {
    let account: AccountModel
    /// It stands over a room whose messages are saved ones.
    var savedRows = false

    @Environment(\.texts) private var texts

    var body: some View {
        ConnectionStrip(lines: account.stripLines(in: texts.language, savedRows: savedRows)) {
            account.retryConnection(in: texts)
        }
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
            Avatar(name: name, kind: .direct, address: account.state.me?.avatarUrl ?? "", presence: status, side: 30)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityShowsLargeContentViewer { Label(label, systemImage: "person.crop.circle") }
        .accessibilityIdentifier("rooms.account")
    }
}

extension View {
    /// Of what `WithoutRooms` leaves below its head.
    fileprivate func inTheMiddle() -> some View {
        multilineTextAlignment(.center)
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// The area without a list: what stands at its top, and one thing instead of the rooms.
private struct WithoutRooms<Content: View>: View, Unprinted {
    let head: [HeadLine]
    let covered: CGFloat
    let retry: () -> Void
    let keys: KeysActs
    @ViewBuilder let content: Content

    var body: some View {
        GeometryReader { area in
            ScrollView {
                VStack(spacing: 0) {
                    ForEach(head) { HeadLineView(line: $0, retry: retry, keys: keys) }
                    content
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
    case encryption(EncryptionBanner)
    case secrets

    var id: HeadPart {
        switch self {
        case .strip: return .strip
        case .encryption: return .encryption
        case .secrets: return .secrets
        }
    }
}

struct HeadLineView: View, Unprinted {
    let line: HeadLine
    let retry: () -> Void
    var keys = KeysActs()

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
        case .encryption(let banner):
            EncryptionBannerView(banner: banner, acts: keys)
        case .secrets:
            SecretsInMemoryLine(identifier: "rooms.secrets")
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
        }
    }
}
