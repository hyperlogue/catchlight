# catchlight-obs

An OBS Studio plugin that adds a **Catchlight Stage** source: the puppet
Catchlight Stage is performing, with its transparency, read straight from
Stage's GPU memory. Linux only for now; OBS 30 or later.

## Install

```sh
cargo build --release -p catchlight-obs
mkdir -p ~/.config/obs-studio/plugins/catchlight-obs/bin/64bit
cp target/release/libcatchlight_obs.so \
   ~/.config/obs-studio/plugins/catchlight-obs/bin/64bit/catchlight-obs.so
```

## Use

Start Stage and OBS in either order, then add a source to a scene:
**+ → Catchlight Stage**. It shows nothing until Stage is running and
finds Stage again whenever Stage restarts; Stage's sidebar says when it is
sending to OBS.
