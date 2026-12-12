import AppKit

let label = NSTextField(labelWithString: "Hello from AppKit")
var clicks = 0
let button = NSButton(title: "Click me") {
    clicks += 1
    label.stringValue = "Clicked \(clicks) time\(clicks == 1 ? "" : "s")"
}

let content = NSView()
content.addSubview(label)
content.addSubview(button)

NSApplication.shared.run(NSWindow(contentView: content, title: "AppKit Hello"))
