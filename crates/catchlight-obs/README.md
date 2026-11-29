# catchlight-obs

An OBS Studio plugin that adds a **Catchlight Stage** source: the puppet
Catchlight Stage is performing, with its transparency, read straight from
Stage's GPU memory. Linux and macOS; OBS 30 or later, drawing with OpenGL
(the default on both).

## Install

```sh
cargo xtask obs-plugin --install
```

This builds the plugin and copies it into your OBS plugins: a
`catchlight-obs.plugin` bundle under
`~/Library/Application Support/obs-studio/plugins` on macOS, and
`catchlight-obs/bin/64bit/catchlight-obs.so` under
`~/.config/obs-studio/plugins` on Linux. Restart OBS to load it.

## Use

Start Stage and OBS in either order, then add a source to a scene:
**+ → Catchlight Stage**. It shows nothing until Stage is running and
finds Stage again whenever Stage restarts; Stage's sidebar says when it is
sending to OBS.
