import UIKit

final class TicTacToeController: UIViewController {
    private let status = UILabel(text: "Player X's turn")
    private let cells = (0..<9).map { _ in UIButton(title: "") }
    private var board = Array(repeating: "", count: 9)
    private var currentPlayer = "X"
    private var isGameOver = false

    private let winningLines = [
        [0, 1, 2], [3, 4, 5], [6, 7, 8],
        [0, 3, 6], [1, 4, 7], [2, 5, 8],
        [0, 4, 8], [2, 4, 6],
    ]

    override init() {
        super.init()

        let boardView = UIStackView(axis: .vertical, spacing: 4)
        for row in 0..<3 {
            let rowView = UIStackView(axis: .horizontal, spacing: 4)
            for column in 0..<3 {
                let index = row * 3 + column
                let cell = cells[index]
                cell.onTap = { [weak self] in self?.play(at: index) }
                rowView.addArrangedSubview(cell)
            }
            boardView.addArrangedSubview(rowView)
        }

        let reset = UIButton(title: "New game")
        reset.onTap = { [weak self] in self?.reset() }

        let content = UIStackView(axis: .vertical, spacing: 12)
        content.addArrangedSubview(status)
        content.addArrangedSubview(boardView)
        content.addArrangedSubview(reset)
        view.addSubview(content)
    }

    private func play(at index: Int) {
        guard !isGameOver, board[index].isEmpty else { return }
        board[index] = currentPlayer
        cells[index].title = currentPlayer

        if winningLines.contains(where: { line in line.allSatisfy { board[$0] == currentPlayer } }) {
            status.text = "Player \(currentPlayer) wins!"
            isGameOver = true
        } else if !board.contains("") {
            status.text = "It's a draw"
            isGameOver = true
        } else {
            currentPlayer = currentPlayer == "X" ? "O" : "X"
            status.text = "Player \(currentPlayer)'s turn"
        }
    }

    private func reset() {
        board = Array(repeating: "", count: 9)
        currentPlayer = "X"
        isGameOver = false
        status.text = "Player X's turn"
        cells.forEach { $0.title = "" }
    }
}

Butterfly.run(TicTacToeController(), title: "Tic-Tac-Toe")
