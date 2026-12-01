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

## Run in development

```bash
yarn start
```

## Build

```bash
yarn make
```

For the Node-only pack CLI and MCP server, see [Headless pack tools](docs/HEADLESS.md).

On Linux, build from an x86-64 desktop with Steam installed. Steam should be running when the manager
uses Workshop features. Native Steam, Flatpak Steam, and Snap Steam are supported for game launching;
Protontricks is an optional fallback. The Linux build currently does not include an ARM64 Steamworks addon.
Source builds also need rustup, which installs the toolchain pinned in `native/rust-toolchain.toml`. For a checkout on a Windows drive, use native Windows Node, Yarn, and Cargo from PowerShell or Windows Terminal. `yarn start` builds the development addon if it is missing. After editing Rust, stop Electron, run `yarn build:native:dev`, and restart it. Use `yarn build:native` for the release addon.

I build with yarn 1.22.22 and node v20.18.1. You can try using `yarn install --frozen-lockfile --ignore-engines` if you end up with dependency errors.

Note that yarn start does hot-reloading, but hot-reloading files related to the main Electron process (basically index.ts, the stuff related to the OS and files) won't work but hot-reloading the renderer process works (basically everything user facing).
