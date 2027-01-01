<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Portal: Use a phone as a local companion without an app"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Portal</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Portal/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Portal/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Portal/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Portal/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#connect">Connect</a> &middot; <a href="#pc-shortcuts">Shortcuts</a> &middot; <a href="#limits-and-privacy">Privacy</a> &middot; <a href="#build">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Portal/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Use a phone as a document camera, scanner, drawing tablet, code reader or small remote for a Windows PC.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Portal/releases/latest/download/Portal-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Portal/releases/latest/download/Portal-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Portal/releases/latest/download/Portal-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Portal/releases/latest/download/Portal-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Portal** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Portal.exe`. Keep `rusty-portal-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Portal.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Portal-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Portal/releases/latest/download/SHA256SUMS.txt) from the same release.

The phone interface is built into the executable. No phone app, account, cloud relay, CDN or separate installation is required.

## Connect

1. Join the same **trusted private network** on both devices. The PC may use Ethernet if it is on the same subnet as the phone’s Wi-Fi.
2. In **Connection**, choose this PC’s private IPv4 address, then **Show pairing QR**. Until that click, Portal has no listening port.
3. Scan the QR with the phone’s camera and open the local HTTP link in a modern browser. Compare the six digits on both screens and check the phone address. Only click **Approve** on the PC if they match. Otherwise decline and start again.
4. Keep the page open. Use **Disconnect** on the PC, **End** on the phone or **Ctrl+D** in Portal to revoke access and close the listener. Reloading loses the phone’s credentials; start a new session to reconnect.

**This is HTTP, not HTTPS.** Pairing is not transport encryption. Someone able to monitor or alter LAN traffic could observe data or credentials or change the phone page. Do not use on public or untrusted Wi-Fi, forward the port, or send sensitive documents or signatures over an untrusted link.

## Phone tools

| Phone | What to do |
| --- | --- |
| **Photo** | Take a still photo or choose an image. Drag corners to crop, move the rectangle or rotate 90°. Send the selection to **Captures** for review and PNG or JPEG export. Repeat for another still. |
| **Scan** | Photograph a flat page straight on. Adjust the crop and choose clean paper, black and white or original color. Send to the PC and save a single-page image PDF, PNG or JPEG. This is manual rectangular cropping, not OCR or automatic perspective correction. |
| **Tablet** | Draw with a finger or stylus, change pen width/color, undo or clear. **Live tablet** shows the latest frame on white; PNG export keeps transparency. **Keep a snapshot** puts a separate copy in Captures before further edits. This is not a Windows pen driver or a digital signing service. |
| **Codes** | Photograph or choose an image with one QR or common linear barcode (e.g. EAN, UPC or Code 128). Leave a quiet border. The PC decodes locally and displays plain text on both screens. A new read replaces the previous result. Links never open automatically. |
| **Remote** | On the PC, enable **Presentation** and/or **Media deck** in Controls. Both start off for every session. Slides send only Page Up/Down to the foreground app; put your slideshow in front first. Assign the six deck positions to volume down/up, mute, previous/next track, play/pause or Off. Edits apply immediately; **Save layout** remembers assignments, not access. |

Media keys depend on Windows and the active player. Elevated or protected apps may ignore simulated keys. Held keyboard modifiers block delivery. There is no arbitrary keystroke, command, app launch, remote file path or PC file-browsing interface.

## Limits and privacy

- A one-use 192-bit random invitation expires after 2 minutes including approval. The QR carries the invitation in the URL fragment. The page clears that fragment and keeps a separate random credential in memory. Access is restricted to the approved phone address, for at most 30 minutes or 150 seconds without contact. Never share the QR.
- Portal listens on one selected private IPv4 address and an OS-assigned port, accepts same-subnet clients only and checks Host, Origin and session credentials. It does not set firewall rules. If Windows prompts, allow only the trusted private network. Guest Wi-Fi isolation, VPNs, HTTP filtering, HTTPS-only mode, blocked ports and subnet boundaries can prevent pairing.
- The browser uses an HTML image capture input, **not** continuous video or `getUserMedia`. Camera choice and permissions depend on the device. Use **Choose file** if capture is unavailable or convert unsupported HEIC images to JPEG. Suspending the browser, locking the phone or spending too long in the camera can end the session. Live ink needs Pointer Events and a responsive connection.
- The phone downsamples photos to a 2400-pixel long edge, crops and applies the selected finish **before** upload. Images are sent as JPEG (up to 6 MiB); ink uses PNG (1280 × 640, up to 1 MiB). The server bounds headers, pixel dimensions, concurrency and request time, processes one upload at a time and rate-limits keys to one per 250 ms.
- Six photos/scans/snapshots fit in memory alongside the latest ink and code. A full inbox rejects new captures; save and remove one first. Disconnecting preserves local work until you close Portal. Only a PC user can export, and existing files are never overwritten. Appearance, the app lock and optionally saved media assignments live under `%LOCALAPPDATA%\Rusty\Portal.WinUI`; Portal does not save network credentials, uploads or code history there. Browser/OS history and any clipboard copies are outside Portal’s control.

## PC shortcuts

**Ctrl+1–5** switches tools, **Ctrl+B** collapses the sidebar, **Ctrl+R** refreshes adapters while offline, and **Ctrl+D** disconnects. **Left/Right** browses captures, **Ctrl+S** saves a PNG, **Delete** requests removal and **Ctrl+C** copies the current code. Right-click a preview for actions.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Portal.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyPortal.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Portal.exe` in the build output. Keep `rusty-portal-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build

Use stable Rust for Windows MSVC, Visual Studio C++ Build Tools and the Windows SDK. The vendored `pulse_ui` provides the native shell. Rust dependencies include Hyper/Tokio for local HTTP, `if-addrs`, `getrandom`, `qrcode`, `image`, `rxing`, `pdf-writer`, `rfd` and `windows-sys`. The phone page uses plain HTML, CSS and JavaScript.

```powershell
cargo test --locked
.\release.ps1
```

The tests use synthetic images, in-memory HTTP and a loopback-only listener with a recording key sink. They do not bind a LAN adapter, send real system keys or require a phone. Check camera capture, Wi-Fi reachability and slideshow behavior on the intended devices.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
