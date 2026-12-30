// Replay a locally generated --eval-meeting events.jsonl into the production
// WebKit page. Measure the time to a frame after a DOM update, not screen scanout.
// Use --layout for offscreen checks without frame timing.
// Run on a Mac with an active desktop. No microphones or remote resources.
import Cocoa
import WebKit

let app = NSApplication.shared
let layout = CommandLine.arguments.last == "--layout"
guard CommandLine.arguments.count == (layout ? 3 : 2) else {
  print("Usage: xcrun swift tests/ui/test_caption_render.swift /path/to/events.jsonl [--layout]")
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
      if #available(macOS 14.0, *), layout { configuration.preferences.inactiveSchedulingPolicy = .none }
      return configuration
    }())
  func run() {
    window.contentView = web
    window.ignoresMouseEvents = true
    window.alphaValue = 0.02
    if !layout { window.orderBack(nil) }
    web.navigationDelegate = self
    web.loadHTMLString(page, baseURL: nil)
  }
  func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
    Task {
      do {
        let text = try String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8)
        var target = "ko"
        var items = [[String: Any]]()
        var delays = [Double]()
        for line in text.split(separator: "\n") {
          guard
            var item = try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
            let event = item["event"] as? String
          else { continue }
          if event == "metadata" {
            target = item["target"] as? String ?? "ko"
            continue
          }
          guard let id = item["id"] as? String else { continue }
          if event == "caption_removed" {
            items.removeAll { $0["id"] as? String == id }
          } else if event == "caption", item["visibility"] as? String != "drain" {
            // Desktop snapshots use english/korean for original/translation.
            item["english"] = item["source_text"] ?? item["english"]
            item["korean"] = item["target_text"] ?? item["korean"]
            item["at_ms"] = item["start_ms"] ?? item["at_ms"]
            if let index = items.firstIndex(where: { $0["id"] as? String == id }) {
              items[index] = item
            } else {
              items.append(item)
            }
          } else {
            continue
          }
          let t = ProcessInfo.processInfo.systemUptime
          let result: Any = try await withCheckedThrowingContinuation { completion in
            web.callAsyncJavaScript(
              """
                  const findRow = () => Array.from(document.querySelectorAll('#caption-list [data-caption-id]'))
                      .find(n => n.dataset.captionId === id);
                  const visible = el => el && el.getClientRects().length > 0 &&
                      getComputedStyle(el).visibility === 'visible' && el.getAttribute('aria-hidden') !== 'true';
                  const prior = findRow()?.querySelector('.caption-text');
                  const retained = visible(prior) ? prior.textContent : '';
                  window.cueReceive({phase:'live',models:{hy:true,qwen:true},caption_target:target,captions:rows});
                  if (!layout) await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
                  if (document.querySelectorAll('#caption-list [data-caption-id]').length !== rows.length) return false;
                  const row = rows.find(r => r.id === id);
                  const node = findRow();
                  if (!row || !node) return !row && !node;
                  const original = node.querySelector('.original-text');
                  const translation = node.querySelector('.caption-text');
                  if (translation.lang !== target || original.textContent !== row.english) return false;
                  if (row.english && row.english.trim().normalize() !== row.korean.trim().normalize() &&
                      !visible(original)) return false;
                  if (row.korean) return visible(translation) && translation.textContent === row.korean;
                  if (row.clear_translation && retained && translation.textContent === retained) return false;
                  return !row.english || !visible(translation) || (!row.clear_translation &&
                      retained && translation.textContent === retained);
              """, arguments: ["rows": items, "target": target, "id": id, "layout": layout], in: nil, in: .page
            ) { response in
              completion.resume(with: response)
            }
          }
          if result as? Bool != true {
            print("Unexpected caption DOM at update", delays.count + 1)
            exit(1)
          }
          delays.append((ProcessInfo.processInfo.systemUptime - t) * 1000)
          if delays.count == 100 { break }
        }
        guard !delays.isEmpty else { exit(1) }
        if layout {
          print("Caption layouts checked", delays.count, "target", target)
          exit(0)
        }
        delays.sort()
        let p95 = Int(ceil(Double(delays.count) * 0.95)) - 1
        print(
          "Frames checked", delays.count, "median ms", delays[(delays.count - 1) / 2], "p95 ms",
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
    if !layout && !test.window.occlusionState.contains(.visible) {
      print("WebKit window is occluded. Use --layout to check the DOM without measuring frames.")
    }
    exit(1)
  }
  withExtendedLifetime(test) { app.run() }
}
