import AppKit

let size: CGFloat = 1024
let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon.png"

let image = NSImage(size: NSSize(width: size, height: size))
image.lockFocus()
let ctx = NSGraphicsContext.current!.cgContext

let tile = NSRect(x: 100, y: 100, width: 824, height: 824)
let bg = NSBezierPath(roundedRect: tile, xRadius: 186, yRadius: 186)
ctx.saveGState()
let shadow = NSShadow()
shadow.shadowColor = NSColor.black.withAlphaComponent(0.35)
shadow.shadowBlurRadius = 28
shadow.shadowOffset = NSSize(width: 0, height: -12)
shadow.set()
NSColor(srgbRed: 0.10, green: 0.11, blue: 0.14, alpha: 1).setFill()
bg.fill()
ctx.restoreGState()

bg.addClip()
NSGradient(colors: [
    NSColor(srgbRed: 0.20, green: 0.21, blue: 0.27, alpha: 1),
    NSColor(srgbRed: 0.08, green: 0.09, blue: 0.12, alpha: 1),
])!.draw(in: tile, angle: -90)

NSGradient(colors: [
    NSColor(srgbRed: 0.61, green: 0.55, blue: 1.0, alpha: 0.38),
    NSColor(srgbRed: 0.61, green: 0.55, blue: 1.0, alpha: 0.0),
])!.draw(fromCenter: NSPoint(x: 600, y: 600), radius: 0, toCenter: NSPoint(x: 600, y: 600), radius: 420, options: [])

let tusk = NSBezierPath()
tusk.move(to: NSPoint(x: 282, y: 300))
tusk.curve(to: NSPoint(x: 760, y: 790), controlPoint1: NSPoint(x: 270, y: 640), controlPoint2: NSPoint(x: 520, y: 820))
tusk.curve(to: NSPoint(x: 470, y: 268), controlPoint1: NSPoint(x: 560, y: 690), controlPoint2: NSPoint(x: 440, y: 520))
tusk.curve(to: NSPoint(x: 282, y: 300), controlPoint1: NSPoint(x: 420, y: 205), controlPoint2: NSPoint(x: 320, y: 215))
tusk.close()

ctx.saveGState()
let glow = NSShadow()
glow.shadowColor = NSColor(srgbRed: 0.0, green: 0.0, blue: 0.0, alpha: 0.45)
glow.shadowBlurRadius = 30
glow.shadowOffset = NSSize(width: 0, height: -14)
glow.set()
NSColor(srgbRed: 0.93, green: 0.89, blue: 0.81, alpha: 1).setFill()
tusk.fill()
ctx.restoreGState()

ctx.saveGState()
tusk.addClip()
NSGradient(colors: [
    NSColor(srgbRed: 0.80, green: 0.73, blue: 0.62, alpha: 1),
    NSColor(srgbRed: 0.97, green: 0.94, blue: 0.88, alpha: 1),
    NSColor(srgbRed: 1.0, green: 0.99, blue: 0.96, alpha: 1),
])!.draw(in: NSRect(x: 260, y: 200, width: 520, height: 620), angle: 60)
let band = NSBezierPath()
band.lineWidth = 26
NSColor(srgbRed: 0.61, green: 0.55, blue: 1.0, alpha: 1).setStroke()
band.move(to: NSPoint(x: 250, y: 360))
band.curve(to: NSPoint(x: 520, y: 330), controlPoint1: NSPoint(x: 330, y: 390), controlPoint2: NSPoint(x: 440, y: 380))
band.stroke()
ctx.restoreGState()

image.unlockFocus()
let rep = NSBitmapImageRep(data: image.tiffRepresentation!)!
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))
