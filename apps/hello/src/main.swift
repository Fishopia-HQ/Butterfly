import UIKit

final class HelloViewController: UIViewController {
    private let label = UILabel(text: "Hello, Butterfly")
    private var taps = 0

    override init() {
        super.init()
        let button = UIButton(title: "Tap me")
        button.onTap = { [unowned self] in
            self.taps += 1
            self.label.text = "Tapped \(self.taps) time\(self.taps == 1 ? "" : "s")"
        }
        view.addSubview(label)
        view.addSubview(button)
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 16),
            label.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -16),
            label.topAnchor.constraint(equalTo: view.topAnchor, constant: 16),
            button.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 16),
            button.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -16),
            button.topAnchor.constraint(equalTo: label.bottomAnchor, constant: 16),
            button.heightAnchor.constraint(equalToConstant: 44),
        ])
    }
}

Butterfly.run(HelloViewController(), title: "Hello Butterfly")
