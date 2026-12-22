// Replay a locally generated --eval-meeting events.jsonl into the production
// WebKit page. Measure the time to a frame after a DOM update, not screen scanout.
// Run on a Mac with an active desktop. No microphones or remote resources.
import Cocoa
import WebKit

let app = NSApplication.shared
guard CommandLine.arguments.count == 2 else {
  print("Usage: xcrun swift tests/ui/test_caption_render.swift /path/to/events.jsonl")
  exit(2)
}
func source(_ name: String) throws -> String {
  try String(contentsOfFile: "ui/" + name, encoding: .utf8)
}
let page = try source("index.html")
  .replacingOccurrences(of: "/*__CUE_TOKENS__*/", with: source("tokens.css"))
  .replacingOccurrences(of: "/*__CUE_STYLE__*/", with: source("controls.css") + "\n" + source("welcome.css") + "\n" + source("caption-render.css") + "\n" + source("style.css"))
  .replacingOccurrences(of: "<!--__CUE_SPEAKER_AVATARS__-->", with: source("speaker-avatars.svg"))
  .replacingOccurrences(
    of: "/*__CUE_SCRIPT__*/",
    with: source("locale.js") + "\n" + source("shortcuts.js") + "\n" + source("caption-models.js")
      + "\n"
      + source("translation-picker.js") + "\n" + source("welcome.js") + "\n" + source("caption-render.js") + "\n" + source("app.js"))

@MainActor
final class RenderTest: NSObject, WKNavigationDelegate {
  let window = NSWindow(
    contentRect: NSRect(x: 0, y: 0, width: 860, height: 740),
    styleMask: [.borderless], backing: .buffered, defer: false)
  let web = WKWebView(
    frame: NSRect(x: 0, y: 0, width: 860, height: 740),
    configuration: {
      let configuration = WKWebViewConfiguration()
      configuration.websiteDataStore = .nonPersistent()
      return configuration
    }())
  func run() {
    window.contentView = web
    window.ignoresMouseEvents = true
    window.alphaValue = 0.02
    window.orderBack(nil)
    web.navigationDelegate = self
    web.loadHTMLString(page, baseURL: nil)
  }
  func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
    Task {
      do {
        let text = try String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8)
        var items = [[String: Any]]()
        var delays = [Double]()
        for line in text.split(separator: "\n") {
          guard
            var item = try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
            item["event"] as? String == "caption", let id = item["id"] as? String
          else { continue }
          // Evaluation exports use language-neutral fields. The desktop
          // snapshot still uses english/korean for original/translation.
          item["english"] = item["source_text"] ?? item["english"]
          item["korean"] = item["target_text"] ?? item["korean"]
          item["at_ms"] = item["start_ms"] ?? item["at_ms"]
          if let index = items.firstIndex(where: { $0["id"] as? String == id }) {
            items[index] = item
          } else {
            items.append(item)
          }
          let t = ProcessInfo.processInfo.systemUptime
          let result: Any = try await withCheckedThrowingContinuation { completion in
            web.callAsyncJavaScript(
              """
                  window.cueReceive({phase:'live',models:{hy:true,qwen:true},captions:rows});
                  await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
                  const last = rows[rows.length-1];
                  const original = document.querySelectorAll('#caption-list .original-text');
                  const translation = document.querySelectorAll('#caption-list .caption-text');
                  return original.length > 0 && original[original.length-1].textContent === last.english &&
                      (!last.korean || translation[translation.length-1].textContent === last.korean);
              """, arguments: ["rows": items], in: nil, in: .page
            ) { response in
              completion.resume(with: response)
            }
          }
          if result as? Bool != true {
            print("Unexpected caption DOM")
            exit(1)
          }
          delays.append((ProcessInfo.processInfo.systemUptime - t) * 1000)
          if delays.count == 100 { break }
        }
        guard !delays.isEmpty else { exit(1) }
        delays.sort()
        let p95 = Int(ceil(Double(delays.count) * 0.95)) - 1
        print(
          "Frames checked", delays.count, "median ms", delays[delays.count / 2], "p95 ms",
          delays[p95])
        exit(0)
      } catch {
        print("Render test failed", error.localizedDescription)
        exit(1)
      }
    }
  }
}
MainActor.assumeIsolated {
  let test = RenderTest()
  test.run()
  DispatchQueue.main.asyncAfter(deadline: .now() + 25) {
    print("Timed out waiting for WebKit frames")
    if !test.window.occlusionState.contains(.visible) {
      print("WebKit window is occluded. Run on an unlocked desktop with the test window visible.")
    }
    exit(1)
  }
  withExtendedLifetime(test) { app.run() }
}
