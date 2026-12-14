# catchlight (Python)

A blocking, dependency-free Python client for `catchlight-editor-server`.

```sh
python -m pip install ./python  # from the repository root
```

Python 3.11 or later is required. The source install includes the client
only. On Unix, build the server with `cargo build -p catchlight-editor-server`
and pass its path to `catchlight.launch(binary=...)`. The Linux x86-64 and
AArch64 wheels built by the Python wheels workflow bundle the matching
server. On any platform, including Windows, use
`catchlight.connect(url, token)` to attach over HTTP.

```python
import catchlight

with catchlight.launch(binary="target/debug/catchlight-editor-server") as server:
    client = server.client()
    built = catchlight.Builder.new(client, "Doll")
    face = built.part("Face", "face.png")
    tilt = built.param("Tilt", min=-1.0, max=1.0)
    built.bind(tilt, face, "ty", [(-1.0, -10.0), (0.0, 0.0), (1.0, 10.0)])
    built.export_to("doll.clm")
```

Every protocol command is available as a generated dataclass through
`client.send`. A larger workflow is in
[`examples/rig_workflow.py`](https://github.com/hyperlogue/catchlight/blob/main/python/examples/rig_workflow.py).

## Development

```sh
cargo build -p catchlight-editor-server
cd python && uv run pytest -q
```

Licensed under MIT OR Apache-2.0.
