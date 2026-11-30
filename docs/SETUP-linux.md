# Linux setup (PipeWire)

Needs a desktop running **PipeWire**, which is the default on Fedora 34+, Ubuntu 22.10+, Debian 12+ and Arch. Check with `pactl info | grep "Server Name"`: the output should mention PipeWire.

PipeWire gives us both virtual devices directly, so you do not need to install a driver.

Set up the phone first: [SETUP-phone.md](SETUP-phone.md).

## 1. Install the tools

```bash
# Debian / Ubuntu
sudo apt install adb libpipewire-0.3-dev libclang-dev pkg-config build-essential
# Fedora
sudo dnf install android-tools pipewire-devel clang-devel pkgconf-pkg-config
# Arch
sudo pacman -S android-tools pipewire clang pkgconf
```

Install Rust from <https://rustup.rs> if you do not have it.

## 2. Build the daemon

```bash
cargo build --release -p pocketperiphd
install -Dm755 target/release/pocketperiphd ~/.local/bin/pocketperiphd
```

## 3. Run it

```bash
pocketperiphd
```

With no options it creates:

- **PocketPeriph Microphone**: a virtual microphone. Select it as the input in Zoom, Meet, Discord, etc.
- **PocketPeriph Speaker**: a virtual output. Send audio to it, and it plays on the phone.

It also runs `adb reverse` for USB phones and listens on Wi-Fi (TCP 47810, advertised over mDNS).

## 4. Use it in apps

- **Zoom:** Settings → Audio → Microphone: *PocketPeriph Microphone*. Speaker: *PocketPeriph Speaker* if you want the call on the phone.
- **Google Meet (browser):** ⋮ → Settings → Audio → Microphone / Speakers.
- **Discord:** User Settings → Voice & Video → Input Device / Output Device.
- **System-wide:** pick the devices in GNOME Settings → Sound, or KDE System Settings → Audio, or with `pavucontrol`.

The phone's microphone switches on only while some app is recording from *PocketPeriph Microphone*, and switches off about a second after the app stops.

## 5. Start it automatically

A systemd user service is in `packaging/linux/pocketperiphd.service`:

```bash
mkdir -p ~/.config/systemd/user
cp packaging/linux/pocketperiphd.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now pocketperiphd
journalctl --user -u pocketperiphd -f    # logs
```

## Firewall

For Wi-Fi, allow incoming TCP 47810, and UDP 5353 for mDNS:

- ufw: `sudo ufw allow 47810/tcp && sudo ufw allow mdns`
- firewalld: `sudo firewall-cmd --permanent --add-port=47810/tcp --add-service=mdns && sudo firewall-cmd --reload`

## Options

| Option | Meaning |
| --- | --- |
| `--mic-sink pipewire\|wav:PATH\|none` | Where phone mic audio goes. Default: `pipewire`. |
| `--speaker-source pipewire\|tone:HZ\|wav:PATH\|none` | What the phone speaker plays. Default: `pipewire`. |
| `--no-wifi` / `--no-adb` | Turn off one transport. |
| `--name NAME` | Name shown in the phone app. Default: the hostname. |
| `pocketperiphd pair`, `paired`, `unpair PHONE` | Wi-Fi pairing. |

Run with `RUST_LOG=info` (the default in the service file) to see the connection, mic and speaker stats.
