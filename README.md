# Warhammer 3 Mod Manager

Mod manager for the Steam versions of Total War titles: Warhammer 3, Pharaoh, Three Kingdoms, Warhammer 2, Attila, Rome II, Shogun 2, Thrones of Britannia.

Features not present in the CA launcher:

- incredibly fast
- mod filtering and presets
- options to skip into videos or enable script logging
- view database tables of mods or the base game
- compatibility checker to inspect which mod will have priority and overwrite another
- can also update your mods directly like the CA launcher
- add tags/categories to organize your mods
- customize individual mods by disabling units, buildings or agents (lords and heroes)

&nbsp;

![App image](https://i.imgur.com/tRpqhWN.png)

## Linux (experimental)

The Linux version is a self-contained x86-64 folder. It needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12,
Fedora 36, SteamOS 3.5 or newer) and a graphical session. It has been developed and tested under WSL only, so treat it
as experimental and keep a backup of your saves and mod lists.

1. Download `wh3mm-linux-x64-<version>.zip` from the release.
2. Unpack it into a new folder of its own, for example `unzip wh3mm-linux-x64-<version>.zip -d ~/wh3mm`.
3. Start `~/wh3mm/wh3mm`. If your unpacking tool dropped the permissions, run `chmod +x wh3mm wh3mm-app whmm-cli resources/whmm-steam lib/webkit2gtk-4.1/WebKit*Process` in that folder.

- **Blank or broken window:** start `./wh3mm --safe-graphics` (or `--system-webkit` to use the system's WebKitGTK).
- **After an interrupted update:** `./wh3mm --repair-update` restores the previous version.
- **Only on Windows:** 3D previews, the Unit Painter and opening files in AssetEditor. Each says so.
- **Mod optimizer and "Check visual assets" (experimental):** they need [Protontricks](https://github.com/Matoking/protontricks) (your distribution's package or the Flatpak) and a game that has been started once with Proton. Without Protontricks, launching copies mods without optimizing them.
- Native Steam, Flatpak Steam and Snap Steam are supported for starting the game, with protontricks as a fallback.
- `./whmm-cli --help` lists the [headless pack tools](docs/HEADLESS.md).

## Licences and privacy

WH3 Mod Manager is under the [MIT licence](LICENSE). The software it includes is listed in `licenses/` of each release;
for the libraries in the Linux version, `licenses/LINUX-LIBRARIES.txt` says where their source code is.

On Windows the app uses the Microsoft Edge WebView2 Runtime, under
[Microsoft's terms](https://developer.microsoft.com/microsoft-edge/api/eula/webview2). It includes Microsoft Defender
SmartScreen and may collect information and send it to Microsoft, as described in the
[Microsoft Privacy Statement](https://aka.ms/privacy) and the
[Microsoft Edge Privacy Whitepaper](https://learn.microsoft.com/en-us/microsoft-edge/privacy-whitepaper#smartscreen).

## Run in development

```bash
yarn start
```

## Build

```bash
yarn package
```

This (`yarn package:tauri`) builds the package of the system it runs on (see [docs/NATIVE.md](docs/NATIVE.md)).

For the pack CLI and MCP server (`whmm-cli`), see [Headless pack tools](docs/HEADLESS.md).

On Linux, build from an x86-64 desktop. Steam should be running when the manager uses Workshop features.
The Linux build is x86-64 only.
Source builds also need rustup, which installs the toolchain pinned in `native/rust-toolchain.toml`. For a checkout on a Windows drive, use native Windows Node, Yarn, and Cargo from PowerShell or Windows Terminal.

I build with yarn 1.22.22 and Node 24. You can try using `yarn install --frozen-lockfile --ignore-engines` if you end up with dependency errors.

`yarn start` (`yarn tauri:dev`) hot-reloads the renderer and rebuilds and restarts the app after a Rust change.
