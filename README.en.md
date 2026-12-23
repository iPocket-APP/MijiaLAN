# MijiaLAN

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Platform: macOS 12+](https://img.shields.io/badge/macOS-12%2B%20Universal-black)](https://github.com/iPocket-APP/MijiaLAN/releases/latest)
[![Swift 6](https://img.shields.io/badge/Swift-6-F05138.svg)](Package.swift)
[![Latest Release](https://img.shields.io/github/v/release/iPocket-APP/MijiaLAN)](https://github.com/iPocket-APP/MijiaLAN/releases/latest)

[简体中文](README.md) · **English**

Local-first, cloud-free **miIO / MIoT LAN protocol library, HomeKit (HAP-IP) bridge, CLI, and native macOS menu bar app** in Swift 6 for controlling Xiaomi / Mijia Wi-Fi smart home devices.

[Download](https://github.com/iPocket-APP/MijiaLAN/releases/latest) · [Architecture](#architecture) · [Setup](#setup) · [Device support](#device-support) · [FAQ](#faq) · [Privacy](#privacy) · [Development](#development)

MijiaLAN talks to devices directly on your LAN over encrypted UDP `54321` (miIO / MIoT) with zero runtime cloud dependency. Credentials are imported once—via Xiaomi Home QR login or manual token entry—and stored locally in macOS Keychain. Your Mac also runs an in-process HomeKit (HAP-IP) bridge, so iPhone, Apple Watch, HomePod and Siri can control the same devices locally.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/preview-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="docs/images/preview-light.png">
    <img alt="MijiaLAN menu bar panel, device controls, and Apple Home bridge management preview" src="docs/images/preview-light.png" width="880">
  </picture>
  <br>
  <sub>Rendered from built-in preview fixtures (supports light &amp; dark appearance, English &amp; Chinese UI): Menu bar panel · Device controls · Apple Home bridge management</sub>
</p>

## Architecture

- [`MijiaLAN`](Sources/MijiaLAN) — UDP miIO transport, AES-128-CBC packet codec, LAN broadcast discovery, schema-driven MIoT capability catalog, legacy miIO mapping tables, and the shared `DeviceController` state machine.
- [`MijiaHomeKitBridge`](Sources/MijiaHomeKitBridge) — Spec-to-HAP accessory mapper, persistent AID/IID allocator, and Bonjour / HAP-IP bridge server.
- [`MijiaLANApp`](Sources/MijiaLANApp) & [`mijia-lan`](Sources/mijia-lan) — Native SwiftUI / AppKit menu bar client and command-line control & diagnostics tool.

```mermaid
flowchart LR
  Devices["Xiaomi / Mijia Wi-Fi Devices (UDP 54321)"]
  Core["MijiaLAN (miIO / MIoT · Discovery · DeviceController)"]
  Bridge["MijiaHomeKitBridge (HAP-IP · Bonjour)"]
  UI["MijiaLANApp & mijia-lan CLI"]
  Home["Apple Home / Siri"]

  Devices <--> Core
  Core <--> UI
  Core <--> Bridge
  Bridge <--> Home
```

## Features

- **Menu bar panel**: Control Center style device tiles, with power controls, detail pages and offline explanations. Left-click to show or hide the panel; right-click for Settings and Quit.
- **Apple Home bridge** with light, outlet, fan, air purifier, air conditioner and sensor services. Choose which devices to expose.
- **One shared state**: the Mac and Apple Home share capabilities, polling and command execution. Modes, brightness, color temperature, temperature, fan speed, swing, readings and cooking presets follow each model.
- **Credentials stay on your Mac**: device tokens, the registry and HomeKit pairing material live in macOS Keychain. After a QR import, you can choose to remember your Xiaomi Home login for the next import.
- **IP rediscovery**: periodic discovery broadcasts update addresses by device ID after your router reassigns them.
- **In-app updates**: check from Settings or the menu-bar context menu. Checks run daily by default; automatic downloads and installation on quit are optional.
- **Light in the background**: retries for offline devices back off to at most once every 24 hours. The panel releases its views after 30 seconds hidden and keeps the page, scroll position and input drafts. See [performance and background operation](docs/performance.md).
- **Chinese and English UI**, following the system or a per-app language, with light and dark appearances.

## Download and install

Find the latest native Swift release on [GitHub Releases](https://github.com/iPocket-APP/MijiaLAN/releases/latest). The Rust version uses a separate branch and `rs-` tags.

1. Download `MijiaLAN-<version>-universal.dmg` from [GitHub Releases](https://github.com/iPocket-APP/MijiaLAN/releases/latest), open it and drag `MijiaLAN.app` into Applications. A ZIP package and `SHA256SUMS.txt` checksums are also available.
2. Launch the app and allow Local Network access when macOS asks.

Release packages are Developer ID signed with Hardened Runtime enabled and notarized by Apple. Both the app and the disk image have stapled notarization tickets.

In-app updates are available starting with 0.1.6; earlier versions require one manual installation. The app fetches its update feed from `mijialan-updates.ipocket.xyz`, then downloads and verifies signed packages from GitHub Releases. Installation restarts the app and briefly interrupts the Home bridge. Devices and pairing material stay in the existing Keychain item.

**Requirements**

- macOS 12 or later on Apple silicon or Intel. The Universal installer includes both architectures.
- A network path between your Mac and the devices. HomeKit discovery also needs reachable Bonjour / mDNS.
- Internet access to import from Xiaomi Home and to fetch device specifications that are not cached yet.

## Setup

1. Open the menu bar panel and enter Settings.
2. Select your server region, start QR import and confirm with Xiaomi Home. After the import, choose Remember Xiaomi Home Login to re-import from the same region with one click. Scan again if the session expires. Alternatively, enter the device IP and its 32 character hexadecimal token manually.
3. Choose the devices to expose in HomeKit settings. Exclude devices already connected to HomeKit natively to avoid duplicates.
4. In Apple Home on iPhone, select **+ → Add Accessory** and scan the bridge QR code. Confirm the uncertified accessory prompt to continue.

## Device support

MijiaLAN controls Wi-Fi devices it can reach directly on the LAN. Support comes in three levels:

| Level | Scope | How it works |
| --- | --- | --- |
| Built in | The 10 models below | Specifications ship with the app and each interface is checked; controls survive an offline launch |
| Other MIoT devices | Wi-Fi models with a specification on miot-spec.org | After import, the app fetches the specification in the background and keeps it in Application Support so controls survive a cleared download cache |
| Older miIO devices | About 160 older models that only accept `get_prop` / `set_*`, plus older Roborock vacuums that report through `get_status` | Tables converted or ported from [hass-xiaomi-miot](https://github.com/al-one/hass-xiaomi-miot) |

Built-in models:

| Category | Models |
| --- | --- |
| Outlets | `chuangmi.plug.m3`, `cuco.plug.v3` |
| Air purifier | `zhimi.airpurifier.rma1` |
| Desk lamp | `yeelink.light.lamp4` |
| AC companion | `lumi.acpartner.mcn02` |
| Circulation fan | `dmaker.fan.p28` |
| Blender | `chunmi.juicer.a1` |
| Health kettle | `chunmi.health_pot.a1` |
| Air fryer | `careli.fryer.maf07c` |
| Rice cooker | `chunmi.cooker.cmwy3` |

How generated controls appear in Apple Home: lights, fans, air purifiers and wall switches use their native services. Humidifiers, dehumidifiers, heaters, air conditioners and curtains use native services too, and robot vacuums appear as a switch; these six follow [homebridge-miot](https://github.com/merdok/homebridge-miot). Other devices with a power switch appear as outlets, and readings such as temperature and humidity appear as sensors. Categories unsupported by bridged HAP accessories—such as smart speakers, televisions and set-top boxes—are automatically excluded from Home. The Mac panel builds switches, choices, numbers and readings from the specification. Properties without a clear parameter definition are not written, and services such as device information and self-check are hidden.

**Not supported yet**: Bluetooth devices, Zigbee / Bluetooth Mesh gateway subdevices, virtual IR remotes, cloud light groups and virtual device groups (automatically skipped with explanations during cloud import), and older miIO models that report state through commands rather than properties. The exceptions are the Mi Robot Vacuum (`rockrobo.vacuum.v1`) and Roborock `roborock.vacuum.c1`, `e2` and `s5`, which are controlled through `get_status` and `app_start` / `app_stop` / `app_charge`; this project has not verified that mapping on hardware.

**Verification limits**: specifications, protocol mappings and automated tests do not establish hardware acceptance for every firmware, and this project has not verified the last two levels on hardware. A property marked writable in a specification may still be rejected over the LAN by some firmware.

**Control conventions**

- Selecting a cooking preset only stages parameters; starting the appliance is a separate action.
- A robot vacuum's switch starts cleaning when turned on and sends the robot back to its dock when turned off. It shows on while the robot reports cleaning. Stop, pause, vacuum-and-mop and other actions without parameters appear as named switches; actions that need room or zone parameters are not offered.
- The health kettle has six menu switches in Home for tea, fruit tea, tremella, soup, boil water and keep warm. Turn a switch on to start its menu. While the menu runs, the switch stays on, and turning it off stops the run. Stop the current menu before starting another. Power and Custom use settings from the Mi Home app and can start from the Mac. Use the Stop button on the Mac for Mi Home recipes. The kettle must report that it is ready and on its base before it can start. Its temperature is read-only.
- Interfaces with unconfirmed parameter semantics never receive guessed commands.
- Features without a suitable native Home control use named switches or presets; some readings appear only on the Mac.
- For air conditioners and heaters without a temperature reading, the current temperature is a placeholder based on the target temperature, not a room temperature measurement.

Run `mijia-lan matrix` for permissions, parameters and verification status (currently in Chinese). To save a report, run `mkdir -p build/reports && swift run mijia-lan matrix > build/reports/device-interface-matrix.md`. Generated reports stay outside version control.

## FAQ

**Does my Mac have to stay on?**
Yes. The bridge runs in this app, so devices show as "No Response" in Apple Home while the Mac sleeps, shuts down or the app is closed. Idle sleep prevention is on by default and can be turned off in Settings. Remote access and home automations also need a home hub such as HomePod or Apple TV.

**Apple Home says the accessory is uncertified.**
That is expected. MijiaLAN is a community project without HomeKit / MFi certification; confirm the prompt to continue.

**My iPhone cannot find the bridge.**
Check that the iPhone and Mac are on the same LAN, the network allows Bonjour / mDNS, and MijiaLAN is allowed under System Settings › Privacy & Security › Local Network.

**A device shows as offline.**
IP changes are picked up automatically. Reconfiguring a device's Wi-Fi may change its token; import it again in that case. Devices without a valid token or IP from the cloud, or whose firmware does not support LAN control, cannot be controlled.

## Privacy

MijiaLAN has no background telemetry, advertising or analytics SDK, and operates no cloud relay for device control. Importing from Xiaomi Home connects to Xiaomi services; when a configured device needs a specification, the app fetches it from `miot-spec.org` after import, on launch or during retries. Device control uses local UDP 54321, and Apple Home accesses the LAN HAP bridge. Post-update fix verification runs purely locally on your Mac; only when you explicitly click send in **Report an Issue** or **Settings → Diagnostics** does the app post a single auto-redacted, privacy-minimized technical metadata snapshot to `diagnostics.ipocket.xyz` over a cookie-free session (never custom device/room names, live readings, tokens, IPs or pairing keys).

Source tokens and preview data are fixtures. Real device registries, Keychain data, pairing codes, diagnostic output and local screenshots are excluded from publication. Locally exported diagnostic files omit tokens and pairing keys but can still contain device names, IDs, readings and timestamps; review them before sharing.

See the [privacy notes](PRIVACY.en.md) for data flows, CLI precautions and the publication audit scope.

## Development

### Build from source

Requires Xcode or command line tools providing **Swift 6.4 or later**, and internet access for the initial SwiftPM dependency download.

```bash
git clone https://github.com/iPocket-APP/MijiaLAN.git
cd MijiaLAN
./scripts/build_app.sh
open build/MijiaLAN.app
```

By default, the script produces an ad hoc signed `build/MijiaLAN.app` for local use; it is not notarized. `./scripts/build_app.sh debug` builds the Debug app. See the [release workflow](docs/releasing.md) for distribution packaging.

### Tests and command line tool

```bash
swift test
swift test --package-path Vendor/MenuBarMijia --scratch-path "$PWD/.build/mijiacore-tests" -c release
swift run mijia-lan discover
swift run mijia-lan matrix
```

The CLI also provides `info`, `get`, `set`, `call`, `spec` and `status`, which reads a registry from standard input. Run `swift run mijia-lan` without arguments for usage.

Discovery hides tokens by default; `--show-tokens` explicitly prints tokens exposed by some old firmware. Token arguments to other commands may enter shell history and process arguments, so prefer the app for credential import.

### Simulated devices and screenshots

After a Debug build, run the app with simulated devices:

```bash
MIJIALAN_UI_PREVIEW=1 "$(swift build --show-bin-path)/MijiaLANApp"
```

| Environment variable | Purpose |
| --- | --- |
| `MIJIALAN_UI_PREVIEW=1` | Debug only: simulated devices, in memory credentials, no HomeKit bridge or real discovery |
| `MIJIALAN_EPHEMERAL=1` | In memory credentials and separate preferences; does not read the real Keychain, but can still send network requests |
| `MIJIALAN_SEED_CONFIG=<path>` | Load a local test registry in ephemeral mode; the file may contain credentials |
| `MIJIALAN_DIAGNOSTICS_OUTPUT=<path>` | Export readings and errors; treat the output as private diagnostic data |
| `MIJIALAN_SNAPSHOT=<path>` | Render a panel screenshot; use `MIJIALAN_SNAPSHOT_DELAY` to set the delay in seconds |
| `MIJIALAN_UI_THEME=dark/light` | Choose screenshot appearance |
| `MIJIALAN_UI_PAGE=<did>/settings` | Choose the initial screenshot page; defaults to Home |
| `MIJIALAN_UI_EXPAND=<did>,…` | Expand these devices' service lists in Manage Home Devices |
| `MIJIALAN_SNAPSHOT_WINDOW=<seconds>` | Open an interactive native preview window |

### Updating the hass-xiaomi-miot tables

```bash
python3 -I scripts/import_hass_xiaomi_miot.py <path>/miio2miot_specs.py <commit>
```

The script parses the upstream file without running it and writes `Sources/MijiaLAN/Resources/hass-xiaomi-miot-miio2miot.json`. The conversion rules and changes are described in [Vendor/hass-xiaomi-miot](Vendor/hass-xiaomi-miot/README.md).

### Layout

| Directory | Contents |
| --- | --- |
| `Sources/MijiaLAN` | miIO protocol, discovery, import, credential storage, capabilities and shared controller |
| `Sources/MijiaHomeKitBridge` | HomeKit mapping, bridge and pairing state |
| `Sources/MijiaLANApp` | SwiftUI / AppKit menu bar interface |
| `Sources/mijia-lan` | Command line tool |
| `Packages/MijiaSupport` | Shared concurrency primitives (`LockedState`, `MonotonicClock`) |
| `Tests` | Protocol, capability, security boundary, HomeKit and localization tests |
| `server/diagnostics` | Optional user-triggered diagnostics ingestion service (Cloudflare Worker, redacted technical metadata only) |
| `Vendor/MenuBarMijia` | Locally maintained MijiaCore sources, resources, tests and original MIT license |
| `Vendor/hap-swift` | HAP implementation and local fixes, under its original license |
| `Vendor/hass-xiaomi-miot` | Upstream license and conversion notes for the mapping tables |
| `Vendor/homebridge-miot` | Upstream license and porting notes for the HomeKit category rules |
| `scripts` | Packaging, release and table conversion scripts |

## License and acknowledgments

Original project code is licensed under the [MIT License](LICENSE), copyright iPocket-APP. Third party components retain their own licenses:

- [MijiaCore / MenuBarMijia](Vendor/MenuBarMijia/README.md) (MIT) provides QR login, MIoT specification parsing, device synthesis and HomeStore, and is now vendored and maintained in this project.
- [hap-swift](https://github.com/acumen-dev/hap-swift) (Apache-2.0) provides HomeKit Accessory Protocol support; the vendored copy includes local fixes.
- [hass-xiaomi-miot](https://github.com/al-one/hass-xiaomi-miot) (Apache-2.0) provides the property tables for older miIO models, converted and shipped with the app.
- [homebridge-miot](https://github.com/merdok/homebridge-miot) (MIT) provides the HomeKit service rules for humidifiers, dehumidifiers, heaters, air conditioners, curtains and robot vacuums, rewritten in Swift.
- Apple Swift libraries and other transitive dependencies are listed in [third party notices](THIRD_PARTY_NOTICES.md).

This is a community project with no affiliation with Xiaomi, Mijia or Apple, and no HomeKit / MFi certification. The MIT license does not grant rights to third party protocols, services or trademarks.
