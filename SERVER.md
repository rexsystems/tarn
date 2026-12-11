# Tarn Server

Tarn in the browser, hosted at home. Same app as the desktop version (same
interface, AutoMix, crossfade, EQ, lyrics, offline, stats, playlists), but it
runs on a computer or server of yours and you open it from any browser:
laptop, phone, tablet, TV.

## Start it (one command)

You need [Docker](https://docs.docker.com/get-docker/).

```sh
docker run -d --name tarn --restart unless-stopped -p 8484:8484 -v tarn:/data ghcr.io/rexsystems/tarn-server
```

Then:

```sh
docker logs tarn
```

shows the address and the password, for example:

```
  Tarn Server 0.3.0 is running
  Open:      http://192.168.1.20:8484
  Password:  7hKq2mWxP9aZ
```

Open that address in a browser and enter the password. Works on Linux, macOS,
Windows (Docker Desktop) and Raspberry Pi / ARM64.

Choose your own password:

```sh
docker run -d --name tarn --restart unless-stopped -p 8484:8484 -v tarn:/data -e TARN_PASSWORD=your-password ghcr.io/rexsystems/tarn-server
```

Update to a new version:

```sh
docker pull ghcr.io/rexsystems/tarn-server && docker rm -f tarn && docker run -d --name tarn --restart unless-stopped -p 8484:8484 -v tarn:/data ghcr.io/rexsystems/tarn-server
```

Your data (session, settings, downloads, stats) is in the `tarn` volume and
survives updates.

## Sign in to YouTube Music

The desktop app signs you in through its own Google window; a server can't
show one. In the web UI, **Sign in** asks for your YouTube cookies instead:

1. Open music.youtube.com in your browser, signed in.
2. Export its cookies with a "cookies.txt" extension, e.g. *Get cookies.txt
   LOCALLY* (Chrome / Firefox).
3. Paste the file into Tarn's sign-in box.

They are stored encrypted on your server and sent only to YouTube.

If you run `tarn-server` directly (not in Docker) as the same user who uses the
desktop app on that computer, it uses the desktop app's session and you are
already signed in.

## Sound

The server plays the music and streams it to the browser that has Tarn open.
Click anywhere in the page once so the browser allows sound. Controls on the
phone's lock screen and headset buttons work too. Several open tabs all play
the same music.

## Settings

| Variable        | Default   | What it does                                          |
|-----------------|-----------|-------------------------------------------------------|
| `TARN_PASSWORD` | generated | Web UI password. Empty (`-e TARN_PASSWORD=`) = no password, only on a network you trust |
| `TARN_PORT`     | `8484`    | Port                                                  |
| `TARN_BIND`     | `0.0.0.0` | Address to listen on (`127.0.0.1` = this computer only) |

To reach it from outside your home, put it behind a reverse proxy with HTTPS
(Caddy, nginx, Cloudflare Tunnel, Tailscale) rather than opening the port.

## Not in the browser version

Things that only make sense for a desktop window: mini player window, tray
icon, global hotkeys, the phone remote (the browser *is* the remote), picking
the sound output device, in-app updates (pull the new image instead).

## Build it yourself

```sh
pnpm install
pnpm build && pnpm build:web
cd src-tauri && cargo build --release --features server --bin tarn-server
./target/release/tarn-server
```

On Linux it needs the same system libraries as the desktop app
(`libwebkit2gtk-4.1`, `libgtk-3`, `libasound2`...). After adding or changing a
Tauri command, regenerate the server's command table:

```sh
python3 scripts/gen-server-dispatch.py
```
