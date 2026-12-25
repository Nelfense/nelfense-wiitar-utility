# Nelfense Wiitar Utility (NWU)

Play PC rhythm games with a Wii guitar over Bluetooth. One small Windows app, no installer.

It connects the Wii Remote inside your guitar and shows it to the game as an Xbox controller. Frets, strum, whammy, Star Power tilt and up to 4 players work without any setup.

- **200 Hz mode:** makes older Wii Remotes report about twice as often, if you have a supported dongle.
- **No separate driver download:** the virtual controller driver is built in, and Windows asks for permission once.
- **Know your remote:** see which generation of Wii Remote you have and how fast it is running.

![A connected guitar with live frets, whammy and speed](docs/screenshots/connected.png)

*Screenshots were taken in the app's demo mode, with simulated guitars.*

## Why I made it

The apps I tried had trouble connecting to my Wii guitar, and they needed third-party software that you have to download separately. I also didn't really know if they were optimized for the best latency. So I decided to make an app that is lightweight and just works.

I also measured how fast each generation of Wii Remote is, with and without the app's 200 Hz mode:

| Wii Remote | Normal mode | 200 Hz mode |
|---|---|---|
| Original Wii Remote | about 100 updates/s, 5.6 ms | about 183 updates/s, 3.2 ms |
| Wii Remote Plus, first version | about 100 updates/s, 5.6 ms | about 198 updates/s, 2.6 ms |
| Wii Remote Plus, newer version (-TR) | about 195 updates/s, 3.1 ms | about 199 updates/s, 2.9 ms |

*The ms value is the average wait for the next update, not the total input delay. Measured with a CSR8510 dongle, 20 seconds per test, one remote of each kind.*

## Features

### Easy pairing

Press 1 and 2 on the remote, or the red SYNC button. The panda tells you what to do at each step.

![Pairing instructions](docs/screenshots/pairing.png)

### Up to 4 players

Each player gets a color, a panda, and a card with live frets, strum, whammy, battery and speed.

![Four connected guitars](docs/screenshots/four-players.png)

### Is my Wiimote good?

Not all Wii Remotes are equally fast. The app detects which generation you have and shows how it performs.

![Wii Remote generations compared](docs/screenshots/is-my-wiimote-good.png)

### Custom Star Power tilt angle

Raise the neck of your guitar to activate Star Power. If the default angle doesn't suit you, set your own: press the button, raise the guitar to where you want Star Power to turn on, and hold it still for the 3-second countdown. You can go back to the default angle at any time.

![Saving a custom tilt angle](docs/screenshots/tilt-countdown.png)

### 200 Hz mode

As far as I know, no other Wii guitar app has offered this before. It's an optional mode that makes older remotes report about twice as often. You can see its card in the first screenshot.

- It only works with CSR8510 dongles (USB ID `0A12:0001`) for now. Some clones of that dongle don't work.
- It temporarily replaces the dongle's Windows driver, so you can't use other Bluetooth devices while it is active. The original driver comes back when you turn the mode off or close the app.

### Wiimote history

See every remote you have connected. Deleting one also removes its Windows pairing.

![Wiimote history](docs/screenshots/history.png)

### Keyboard mode

If you can't install the virtual controller, the guitar can type keys instead. Whammy doesn't work in this mode, and only one player can play.

![Output options](docs/screenshots/advanced.png)

The app is available in English and Turkish.

## Getting started

1. Download the zip from [Releases](../../releases) and extract it.
2. Run `NWU.exe`. It isn't code-signed, so Windows may show a SmartScreen warning. Choose **More info**, then **Run anyway**.
3. Allow the one-time administrator prompt. It installs ViGEmBus, the virtual Xbox controller driver built into the app.
4. Plug the Wii Remote into the guitar, start the search in the app, and press 1 and 2 on the remote.
5. Keep the app open while you play.

You need a 64-bit Windows PC with Bluetooth, a Wii guitar and a Wii Remote. The app has only been tested on Windows 11.

## Building from source

Install [Rust](https://rustup.rs) with the MSVC toolchain, then run:

```
cargo build --release
cargo test
```

`python package.py` builds the release zip.

## Similar apps

- [WiitarThing (TheNathannator's version)](https://github.com/TheNathannator/WiitarThing): a more recently updated version of the original.
- [WiitarThing-Plus](https://github.com/sezimarjr/WiitarThing-Plus): based on the version above, with fixes and new Star Power options. It also supports drums and turntables.
- [WiitarLite](https://github.com/legendarynugget/Wiitarthing-lite): a lightweight app with an adjustable tilt threshold and live diagnostics.

## License

The code is open source under the [MIT License](LICENSE). The bundled driver, fonts, libraries and remote photos keep their own licenses, listed in [LICENSES.txt](LICENSES.txt).

## Credits

The virtual controller uses [ViGEmBus](https://github.com/nefarius/ViGEmBus), and the interface is built with [egui](https://github.com/emilk/egui). Remote photos come from Wikimedia Commons. All licenses and photo sources are listed in [LICENSES.txt](LICENSES.txt).

Not affiliated with, endorsed by or sponsored by Nintendo. Wii is a trademark of Nintendo.

## Special thanks

[WiitarThing](https://github.com/Meowmaritus/WiitarThing), for inspiring me to make this app.
