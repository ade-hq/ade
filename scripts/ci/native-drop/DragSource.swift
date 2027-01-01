// ADE-1206 probe, branch real/ade-1206-native-drop only.
//
// A real AppKit drag source, and the control's drop target, for macos.mjs.
//
//   DragSource source <file> <x> <y>   a window that offers <file> as a file URL when dragged
//   DragSource target <x> <y>          a window that accepts a dropped file and prints
//                                      "CONTROL drop name=<name> size=<n> sha256=<hash>"
//
// <x> <y> is the window's top left corner in screen points from the top left of the main display,
// as CoreGraphics counts them. Both windows are 180x180, float above others and print
// "READY <mode>" once shown. The pointer is moved from outside by posted mouse events; the
// dragging session, the pasteboard and the delivery are AppKit's own.

import AppKit
import CryptoKit

func say(_ line: String) {
  print(line)
  fflush(stdout)
}

final class SourceView: NSView, NSDraggingSource {
  var url = URL(fileURLWithPath: "/")
  var dragging = false

  override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

  override func mouseDown(with event: NSEvent) {
    dragging = false
    say("SOURCE mouse-down")
  }

  override func mouseDragged(with event: NSEvent) {
    if dragging { return }
    dragging = true
    let item = NSDraggingItem(pasteboardWriter: url as NSURL)
    item.setDraggingFrame(
      NSRect(x: 0, y: 0, width: 32, height: 32), contents: NSImage(size: NSSize(width: 32, height: 32)))
    beginDraggingSession(with: [item], event: event, source: self)
    say("SOURCE drag-begin")
  }

  override func mouseUp(with event: NSEvent) {
    say("SOURCE mouse-up without a drag")
  }

  func draggingSession(
    _ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext
  ) -> NSDragOperation { .copy }

  func draggingSession(
    _ session: NSDraggingSession, endedAt screenPoint: NSPoint, operation: NSDragOperation
  ) {
    say("SOURCE drag-end operation=\(operation.rawValue)")
  }

  override func draw(_ dirtyRect: NSRect) {
    NSColor.systemBlue.setFill()
    bounds.fill()
  }
}

final class TargetView: NSView {
  override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
    say("CONTROL entered")
    return .copy
  }

  override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
    let urls =
      sender.draggingPasteboard.readObjects(
        forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
    for url in urls {
      if let data = try? Data(contentsOf: url) {
        let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        say("CONTROL drop name=\(url.lastPathComponent) size=\(data.count) sha256=\(hash)")
      } else {
        say("CONTROL drop name=\(url.lastPathComponent) size=unread sha256=unread")
      }
    }
    if urls.isEmpty { say("CONTROL drop without a file") }
    return true
  }

  override func draw(_ dirtyRect: NSRect) {
    NSColor.systemGreen.setFill()
    bounds.fill()
  }
}

let arguments = CommandLine.arguments
let side: CGFloat = 180
let view: NSView
let corner: (x: CGFloat, y: CGFloat)
if arguments.count == 5, arguments[1] == "source", let x = Double(arguments[3]),
  let y = Double(arguments[4])
{
  let source = SourceView(frame: NSRect(x: 0, y: 0, width: side, height: side))
  source.url = URL(fileURLWithPath: arguments[2])
  view = source
  corner = (CGFloat(x), CGFloat(y))
} else if arguments.count == 4, arguments[1] == "target", let x = Double(arguments[2]),
  let y = Double(arguments[3])
{
  let target = TargetView(frame: NSRect(x: 0, y: 0, width: side, height: side))
  target.registerForDraggedTypes([.fileURL])
  view = target
  corner = (CGFloat(x), CGFloat(y))
} else {
  FileHandle.standardError.write(
    "usage: DragSource source <file> <x> <y> | DragSource target <x> <y>\n".data(using: .utf8)!)
  exit(2)
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
// AppKit counts from the bottom left of the main display.
let height = NSScreen.screens.first?.frame.height ?? 768
let window = NSWindow(
  contentRect: NSRect(x: corner.x, y: height - corner.y - side, width: side, height: side),
  styleMask: [.borderless], backing: .buffered, defer: false)
window.level = .floating
window.contentView = view
window.orderFrontRegardless()
say("READY \(arguments[1]) screen=\(Int(NSScreen.screens.first?.frame.width ?? 0))x\(Int(height))")
app.run()
