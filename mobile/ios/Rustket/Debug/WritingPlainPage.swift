#if DEBUG
    import UIKit

    private enum PlainWords {
        static let field = "Message"
        static let nothing = "-"
    }

    /// `RUSTKET_UI_WRITING=plain`: a list and a field of the system's own over the keyboard's guide, with nothing of
    /// ours: what the keyboard does here after a drag is the system's doing.
    final class WritingPlainPage: UIViewController, UITableViewDataSource, UITableViewDelegate {
        private let list = UITableView()
        private let field = UITextView()
        /// Where the field's upper edge is on screen in each frame since the finger has let go.
        private let places = UILabel()
        private var link: CADisplayLink?
        private var seen: [Int] = []
        private var hasLetGo = false

        override func viewDidLoad() {
            super.viewDidLoad()
            view.backgroundColor = .systemBackground
            list.dataSource = self
            list.delegate = self
            list.keyboardDismissMode = .interactive
            field.font = .preferredFont(forTextStyle: .body)
            field.adjustsFontForContentSizeCategory = true
            field.accessibilityLabel = PlainWords.field
            field.accessibilityIdentifier = "plain.field"
            places.text = PlainWords.nothing
            places.font = .preferredFont(forTextStyle: .caption1)
            places.adjustsFontForContentSizeCategory = true
            places.accessibilityIdentifier = "plain.places"
            for part in [list, field, places] {
                part.translatesAutoresizingMaskIntoConstraints = false
                view.addSubview(part)
                part.leadingAnchor.constraint(equalTo: view.leadingAnchor).isActive = true
                part.trailingAnchor.constraint(equalTo: view.trailingAnchor).isActive = true
            }
            view.keyboardLayoutGuide.keyboardDismissPadding = 52
            NSLayoutConstraint.activate([
                places.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
                list.topAnchor.constraint(equalTo: places.bottomAnchor),
                list.bottomAnchor.constraint(equalTo: field.topAnchor),
                field.heightAnchor.constraint(equalToConstant: 52),
                field.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
            ])
        }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            let link = CADisplayLink(target: self, selector: #selector(frameCame))
            link.add(to: .main, forMode: .common)
            self.link = link
        }

        override func viewWillDisappear(_ animated: Bool) {
            super.viewWillDisappear(animated)
            link?.invalidate()
            link = nil
        }

        @objc private func frameCame() {
            guard hasLetGo, seen.count < 60, let shown = field.layer.presentation() else { return }
            seen.append(Int(shown.frame.minY.rounded()))
            if seen.count == 60 { places.text = seen.map(String.init).joined(separator: " ") }
        }

        func scrollViewWillBeginDragging(_ scrollView: UIScrollView) { (hasLetGo, seen) = (false, []) }

        func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate: Bool) { hasLetGo = true }

        func tableView(_ list: UITableView, numberOfRowsInSection section: Int) -> Int { 200 }

        func tableView(_ list: UITableView, cellForRowAt path: IndexPath) -> UITableViewCell {
            let cell =
                list.dequeueReusableCell(withIdentifier: "row")
                ?? UITableViewCell(style: .default, reuseIdentifier: "row")
            var content = cell.defaultContentConfiguration()
            content.text = String(path.row)
            cell.contentConfiguration = content
            return cell
        }
    }
#endif
