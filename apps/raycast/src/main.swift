import Foundation
import ButterflyKit

// A small first-person maze drawn with raycasting, the technique behind early 3D shooters.
// Each screen column casts one ray through a grid map. The wall distance sets the wall's
// height, so near walls look tall and far walls look short.

/// The maze. 1 is a wall, 0 is open floor. Indexed as worldMap[y][x].
let worldMap: [[Int]] = [
    [1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [1, 0, 0, 0, 0, 0, 0, 0, 0, 1],
    [1, 0, 1, 1, 0, 1, 1, 1, 0, 1],
    [1, 0, 1, 0, 0, 0, 0, 1, 0, 1],
    [1, 0, 0, 0, 1, 1, 0, 1, 0, 1],
    [1, 0, 1, 0, 0, 1, 0, 0, 0, 1],
    [1, 0, 1, 1, 0, 1, 1, 1, 0, 1],
    [1, 0, 0, 0, 0, 0, 0, 0, 0, 1],
    [1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
]

/// Cell value at (x, y). Anything outside the map counts as a wall.
func cell(_ x: Int, _ y: Int) -> Int {
    guard y >= 0, y < worldMap.count, x >= 0, x < worldMap[y].count else { return 1 }
    return worldMap[y][x]
}

final class RaycastGame: UIViewController {
    private let width = 160
    private let height = 120
    private let totalCoins = 5

    private let hud = UILabel(text: "Coins 0/5")
    private let screen = UICanvas()
    private var pixels: [UInt8]

    private var posX = 1.5
    private var posY = 1.5
    private var dirX = 1.0
    private var dirY = 0.0
    private var planeX = 0.0
    private var planeY = 0.66   // Camera plane; its length sets the field of view.

    private var coins: [(x: Double, y: Double)] = [
        (1.5, 7.5), (8.5, 1.5), (4.5, 4.5), (7.5, 7.5), (2.5, 5.5),
    ]
    private var collected = 0
    private var held = Set<Key>()

    override init() {
        pixels = [UInt8](repeating: 0, count: 160 * 120 * 4)
        super.init()
        view.addSubview(hud)
        view.addSubview(screen)
        Butterfly.onKey { [weak self] key, isDown in
            if isDown {
                self?.held.insert(key)
            } else {
                self?.held.remove(key)
            }
        }
        Butterfly.onFrame { [weak self] seconds in
            self?.step(seconds)
        }
        render()
    }

    // MARK: Game loop

    private func step(_ seconds: Double) {
        let turn = 2.5 * seconds
        let walk = 3.0 * seconds
        if held.contains(.left) || held.contains(.a) { rotate(-turn) }
        if held.contains(.right) || held.contains(.d) { rotate(turn) }
        if held.contains(.up) || held.contains(.w) { move(walk) }
        if held.contains(.down) || held.contains(.s) { move(-walk) }
        collectCoins()
        render()
    }

    private func rotate(_ angle: Double) {
        let cosA = cos(angle)
        let sinA = sin(angle)
        let oldDirX = dirX
        dirX = dirX * cosA - dirY * sinA
        dirY = oldDirX * sinA + dirY * cosA
        let oldPlaneX = planeX
        planeX = planeX * cosA - planeY * sinA
        planeY = oldPlaneX * sinA + planeY * cosA
    }

    private func move(_ distance: Double) {
        // Move one axis at a time, so the player slides along walls.
        let nextX = posX + dirX * distance
        if !collides(nextX, posY) { posX = nextX }
        let nextY = posY + dirY * distance
        if !collides(posX, nextY) { posY = nextY }
    }

    /// True if a box around (x, y) with radius 0.2 touches a wall.
    private func collides(_ x: Double, _ y: Double) -> Bool {
        let r = 0.2
        let minX = Int((x - r).rounded(.down))
        let maxX = Int((x + r).rounded(.down))
        let minY = Int((y - r).rounded(.down))
        let maxY = Int((y + r).rounded(.down))
        return cell(minX, minY) != 0 || cell(maxX, minY) != 0
            || cell(minX, maxY) != 0 || cell(maxX, maxY) != 0
    }

    private func distanceSquared(_ coin: (x: Double, y: Double)) -> Double {
        let dx = coin.x - posX
        let dy = coin.y - posY
        return dx * dx + dy * dy
    }

    private func collectCoins() {
        var remaining: [(x: Double, y: Double)] = []
        for coin in coins {
            if distanceSquared(coin) < 0.25 {
                collected += 1
            } else {
                remaining.append(coin)
            }
        }
        if remaining.count != coins.count {
            coins = remaining
            hud.text = collected == totalCoins
                ? "You collected all \(totalCoins) coins!"
                : "Coins \(collected)/\(totalCoins)"
        }
    }

    // MARK: Drawing

    private func render() {
        // Ceiling in the top half, floor in the bottom half.
        for y in 0..<height {
            let (r, g, b): (UInt8, UInt8, UInt8) = y < height / 2 ? (30, 30, 50) : (70, 55, 40)
            for x in 0..<width {
                setPixel(x, y, r, g, b)
            }
        }

        for x in 0..<width {
            // Ray for this column, spread across the camera plane.
            let cameraX = 2.0 * Double(x) / Double(width) - 1.0
            let rayX = dirX + planeX * cameraX
            let rayY = dirY + planeY * cameraX

            var mapX = Int(posX.rounded(.down))
            var mapY = Int(posY.rounded(.down))
            let deltaX = rayX == 0 ? 1e30 : abs(1.0 / rayX)
            let deltaY = rayY == 0 ? 1e30 : abs(1.0 / rayY)
            let stepX = rayX < 0 ? -1 : 1
            let stepY = rayY < 0 ? -1 : 1
            var sideX = rayX < 0
                ? (posX - Double(mapX)) * deltaX
                : (Double(mapX) + 1.0 - posX) * deltaX
            var sideY = rayY < 0
                ? (posY - Double(mapY)) * deltaY
                : (Double(mapY) + 1.0 - posY) * deltaY

            // Step the ray from grid line to grid line until it hits a wall.
            var wall = 0
            var side = 0
            while wall == 0 {
                if sideX < sideY {
                    sideX += deltaX
                    mapX += stepX
                    side = 0
                } else {
                    sideY += deltaY
                    mapY += stepY
                    side = 1
                }
                wall = cell(mapX, mapY)
            }

            // Distance to the wall, without fish-eye distortion.
            let distance = side == 0 ? sideX - deltaX : sideY - deltaY
            zBuffer[x] = distance
            let lineHeight = Int(Double(height) / max(distance, 0.0001))
            let top = max(0, height / 2 - lineHeight / 2)
            let bottom = min(height - 1, height / 2 + lineHeight / 2)

            var (r, g, b) = wallColor(wall)
            if side == 1 {
                // Walls facing one way are darker, which makes corners readable.
                r /= 2
                g /= 2
                b /= 2
            }
            for y in top...bottom {
                setPixel(x, y, r, g, b)
            }
        }

        drawCoins()
        screen.setPixels(width: width, height: height, rgba: pixels)
    }

    private var zBuffer: [Double] = Array(repeating: 0, count: 160)

    private func wallColor(_ kind: Int) -> (UInt8, UInt8, UInt8) {
        switch kind {
        case 1: return (170, 70, 60)
        default: return (120, 120, 140)
        }
    }

    /// Draws each coin as a gold square that scales with distance, hidden behind nearer walls.
    private func drawCoins() {
        // Far coins first, so nearer coins draw on top.
        let farFirst = coins.sorted { distanceSquared($0) > distanceSquared($1) }
        let invDet = 1.0 / (planeX * dirY - dirX * planeY)
        for coin in farFirst {
            let spriteX = coin.x - posX
            let spriteY = coin.y - posY
            // Move the coin into camera space.
            let transformX = invDet * (dirY * spriteX - dirX * spriteY)
            let transformY = invDet * (-planeY * spriteX + planeX * spriteY)
            guard transformY > 0.1 else { continue }

            let screenX = Int(Double(width) / 2.0 * (1.0 + transformX / transformY))
            let size = max(2, abs(Int(Double(height) / transformY)) / 3)
            let top = max(0, height / 2 - size / 2)
            let bottom = min(height - 1, height / 2 + size / 2)
            let left = max(0, screenX - size / 2)
            let right = min(width - 1, screenX + size / 2)
            guard left <= right else { continue }

            for x in left...right where transformY < zBuffer[x] {
                for y in top...bottom {
                    setPixel(x, y, 255, 215, 0)
                }
            }
        }
    }

    private func setPixel(_ x: Int, _ y: Int, _ r: UInt8, _ g: UInt8, _ b: UInt8) {
        let i = (y * width + x) * 4
        pixels[i] = r
        pixels[i + 1] = g
        pixels[i + 2] = b
        pixels[i + 3] = 255
    }
}

Butterfly.run(RaycastGame(), title: "Raycast 3D")
