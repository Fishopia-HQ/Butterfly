import UIKit

final class TableDemoController: UIViewController, UITableViewDataSource, UITableViewDelegate {
    private struct Item {
        let name: String
        let detail: String
    }

    private let sections: [(title: String, items: [Item])] = [
        ("Fruits", [
            Item(name: "Apple", detail: "red"),
            Item(name: "Banana", detail: "yellow"),
            Item(name: "Cherry", detail: "red"),
            Item(name: "Date", detail: "brown"),
            Item(name: "Elderberry", detail: "purple"),
            Item(name: "Fig", detail: "purple"),
            Item(name: "Grape", detail: "green"),
            Item(name: "Honeydew", detail: "green"),
        ]),
        ("Vegetables", [
            Item(name: "Artichoke", detail: "green"),
            Item(name: "Broccoli", detail: "green"),
            Item(name: "Carrot", detail: "orange"),
            Item(name: "Daikon", detail: "white"),
        ]),
    ]

    private let status = UILabel(text: "Pick a food")
    private let table = UITableView()
    private var chosen: IndexPath?

    override init() {
        super.init()
        table.dataSource = self
        table.delegate = self
        table.reloadData()
        view.addSubview(status)
        view.addSubview(table)
    }

    func numberOfSections(in tableView: UITableView) -> Int {
        sections.count
    }

    func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        sections[section].title
    }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        sections[section].items.count
    }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let item = sections[indexPath.section].items[indexPath.row]
        let cell = UITableViewCell(title: item.name, detailText: item.detail)
        cell.accessoryType = (indexPath == chosen) ? .checkmark : .disclosureIndicator
        return cell
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        chosen = indexPath
        let item = sections[indexPath.section].items[indexPath.row]
        status.text = "Selected \(item.name)"
        tableView.reloadData()
    }
}

Butterfly.run(TableDemoController(), title: "Table Demo")
