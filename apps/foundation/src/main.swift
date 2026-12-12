import ButterflyKit

final class FoundationController: UIViewController {
    private let status = UILabel(text: "Foundation demo")
    private let progress = UILabel(text: "Timer 0")
    private var count = 0
    private var timer: NSTimer?
    private var observer: AnyObject?

    override init() {
        super.init()
        view.addSubview(status)
        view.addSubview(progress)

        observer = NotificationCenter.default.addObserver(
            forName: Notification.Name("ButterflyFoundationTick"),
            object: nil,
            queue: nil
        ) { [weak self] _ in
            self?.status.text = "Notification received"
        }

        NSUserDefaults.standard.set("saved", forKey: "foundation_status")
        _ = NSFileManager.default.createDirectory(
            atPath: "/var/mobile/Containers/Data/Application/demo",
            withIntermediateDirectories: true
        )

        timer = NSTimer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { [weak self] _ in
            guard let self else { return }
            self.count += 1
            self.progress.text = "Timer \(self.count)"
            NotificationCenter.default.post(name: Notification.Name("ButterflyFoundationTick"))
        }

        DispatchQueue.main.async {
            print("Butterfly: main queue block flushed through NSRunLoop")
        }
        DispatchQueue.global.async {
            print("Butterfly: global queue worker ran")
        }
    }

    override func viewDidDisappear(_ animated: Bool) {
        timer?.invalidate()
        if let observer {
            NotificationCenter.default.removeObserver(observer)
        }
    }
}

Butterfly.run(FoundationController(), title: "Foundation Demo")
