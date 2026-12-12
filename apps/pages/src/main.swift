import ButterflyKit

/// A second page, opened from the home page. Its button returns to the previous page.
final class DetailController: UIViewController {
    init(message: String) {
        super.init()
        let heading = UILabel(text: "Details")
        let body = UILabel(text: message)
        let back = UIButton(title: "Back")
        back.onTap = { Butterfly.pop() }
        view.addSubview(heading)
        view.addSubview(body)
        view.addSubview(back)
    }
}

/// The first page. The button opens the detail page.
final class HomeController: UIViewController {
    private let status = UILabel(text: "Home")
    private let openButton = UIButton(title: "Open page")

    override init() {
        super.init()
        openButton.onTap = { [unowned self] in
            self.status.text = "Opened the page"
            Butterfly.push(DetailController(message: "You opened this page with a button."))
        }
        view.addSubview(status)
        view.addSubview(openButton)
    }
}

Butterfly.run(HomeController(), title: "Page Demo")
