Marathon for Windows (portable)
===============================

Requires Windows 10 or newer, 64-bit. Nothing to install: unzip the folder
anywhere and run marathon-desktop.exe. Keep libmpv-2.dll next to it.

Windows may warn "Windows protected your PC" the first time, because the
program is not code-signed. Choose "More info", then "Run anyway".

Connecting to a server
----------------------
With no options, Marathon starts fullscreen and connects to a server at
http://127.0.0.1:7878. To use another one, start it from a terminal:

    .\marathon-desktop.exe --server http://tv-server:7878 --token change-me --windowed

or set the MARATHON_SERVER and MARATHON_TOKEN environment variables (for
example in a shortcut's target or a .bat file). `--help` lists every option.

To run a server inside the player instead, point it at a config file (see
the config folder for an example):

    .\marathon-desktop.exe --embedded --config C:\path\to\config.toml

Embedded mode serves files directly. Transcoding (audio-only streams and
live video transcoding) also needs ffmpeg and ffprobe on your PATH.

Controls
--------
Keyboard, mouse, and gamepads (Xbox-style controllers work out of the box)
control the player; see README.md in this folder. F switches between
fullscreen and a window.

Logs
----
Started from a terminal, Marathon logs to it. Started by double-clicking, it
logs to %LOCALAPPDATA%\marathon\marathon-desktop.log (replaced on each
start). If it closes right away, look there. Set RUST_LOG=debug for more.
