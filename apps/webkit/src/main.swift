import WebKit

final class WebViewController: UIViewController {
    private let webView = WKWebView()

    override init() {
        super.init()
        view.addSubview(webView)
        NSLayoutConstraint.activate([
            webView.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 12),
            webView.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -12),
            webView.topAnchor.constraint(equalTo: view.topAnchor, constant: 12),
            webView.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -12),
        ])
        webView.loadHTMLString(
            """
            <!doctype html>
            <html>
              <head>
                <meta name="viewport" content="width=device-width, initial-scale=1">
                <style>
                  body { font: 18px sans-serif; margin: 24px; color: #242424; }
                  h1 { color: #0878d1; }
                  .card { padding: 16px; border-radius: 12px; background: #eef6fc; }
                </style>
              </head>
              <body>
                <h1>WebKit inside Butterfly</h1>
                <div class="card">
                  This page is rendered by WebKitGTK and displayed in the Butterfly view.
                </div>
              </body>
            </html>
            """
        )
    }
}

Butterfly.run(WebViewController(), title: "WebKit Demo")
