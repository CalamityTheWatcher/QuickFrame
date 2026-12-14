# QuickFrame

QuickFrame is a portable Windows 11 screenshot utility written in Rust. It captures regions from a frozen desktop snapshot, opens them for markup, and copies the result to the clipboard.

## Install on Windows 11

Download the versioned **QuickFrame-Setup** executable from [GitHub Releases](https://github.com/CalamityTheWatcher/QuickFrame/releases/latest) and run it. Setup installs for your Windows account.

- Enter **PrintScreen**, a keypad key such as **Numpad2** (with Num Lock on), or a shortcut such as **Ctrl+Shift+F9**.
- Select **Start QuickFrame when I sign in** to launch it in the notification area automatically.
- Select **Use QuickFrame for the Windows Print Screen shortcut** to have it open on Print Screen, including alongside a custom shortcut. Setup changes your Windows Print Screen preference and restores the previous preference on uninstall. Windows still handles **Win+Shift+S**.

To change your setup options, exit QuickFrame from its tray menu and run the installer again. To remove it, use **Settings → Apps → Installed apps → QuickFrame**.

## Use

1. Open QuickFrame from Start if it is not already running. The tray icon may be under **Show hidden icons**.
2. Press the shortcut you selected during setup, open the shape icon at the top to choose a mask, and make your selection.
3. Release to open markup. Press **Enter** to copy the capture with any edits you made, then paste it with **Ctrl+V**.

| Mask | Gesture |
| --- | --- |
| **Rectangle** (default) | Drag from one corner to the opposite corner. |
| **Circle** | Drag between opposite corners. The mask stretches into an oval to fit the drag. |
| **Freeform** | Trace around the area. Releasing joins the last point to the first. |

While the overlay has keyboard focus, **1**, **2**, and **3** select the masks in that order. Use **↑** and **↓** to open or navigate the dropdown and **Enter** to confirm. QuickFrame saves your last mask across restarts. Circle and Freeform copy transparent pixels outside the mask. Use an app that supports clipboard transparency to preserve those pixels when pasting.

### Collage

Click the four-square icon in the capture bar, then drag to add tiles. You can switch masks between drags. Drag inside a placed tile to move its capture area, or pull a corner or edge handle to resize it. Hold **Shift** when you start a drag to add an overlapping tile.

Press **Enter** with the dropdown closed, or click the checkmark beside the tile count, to open markup. QuickFrame assembles the tiles in capture order at their current pixel dimensions, with a four-pixel transparent gap between them.

### Markup

The toolbar shows a pointer for selection, a stroke for drawing, a **T** for text, overlapping shapes, an ink swatch, an eraser, size controls, and a copy icon. The shape icon opens a grid of seven shapes. The number between **−** and **+** is the active tool’s size in pixels.

Use the pointer to move any annotation and its handles to resize it. **Arrow keys** nudge the selected annotation and **Delete** removes it. The eraser removes markup under the brush while preserving the capture beneath it.

Use **Ctrl+Z** to undo an edit and **Ctrl+Shift+Z** to redo it while the markup canvas has focus.

Press **Ctrl+S** to save a PNG while keeping markup open. You can keep editing and save again, press **Enter** to copy and close, or press **Esc** to dismiss the editor.

With the text tool, click the image and type. **Shift+Enter** adds a line and **Enter** places the text. From the markup canvas, **Enter** copies the result. Press it immediately after opening markup to copy the original capture.

Press **Esc** or right-click the overlay to dismiss it. **Esc** closes an open dropdown or text box first. The capture bar follows Windows app colors and sits at the top of the monitor where you started. It clears as soon as you drag. Right-click the tray icon for **Capture region** or **Exit**. Start the executable with `--once` to open the overlay immediately and exit after copying or cancellation. [Windows geometry](https://learn.microsoft.com/en-us/windows/apps/design/signature-experiences/geometry) · [Windows color themes](https://learn.microsoft.com/en-us/windows/apps/design/style/color)

If you use a portable build, its default shortcut is **Ctrl+Shift+F9**. To override it, exit the tray app and launch it from PowerShell with your preferred keys.

```powershell
.\target\release\quickframe.exe --hotkey Ctrl+Shift+F10
```

## Performance on the development PC

These historical measurements predate the markup stage. The harness used an interactive 3840 × 2160 Windows desktop and a roughly 360 × 253 pixel selection. The values are local medians from the repeated trials after the first invocation.

| Measurement | QuickFrame 0.3.0 (9 trials) | Microsoft Snipping Tool 11.2610.23.0 (6 trials) |
| --- | ---: | ---: |
| Shortcut to visible overlay | 86 ms | 1,310 ms |
| Mouse release to readable clipboard image | 10 ms | 75 ms |

The tray process used about 11.4 MiB of resident memory before the first capture. The clipboard test checked the selected region's dimensions and sampled pixels on both sides of the test card. The toolbar and dropdown were verified in dark mode at 150% display scaling.

## Build

From this directory, use a Windows Rust toolchain with its linker available and run `cargo build --locked --release`. Cargo writes the executable to `target\release\quickframe.exe`.

To build the x64 installer, use [Inno Setup](https://jrsoftware.org/inno-setup) 6.7 or later and run `ISCC.exe installer\QuickFrame.iss` after building the Rust executable. The installer is written to `dist` with its version in the filename.

This build covers still capture with three masks, collage mode, and markup. OCR, autosave, and recording are future work. The benchmark measured individual rectangular captures on a single display.
