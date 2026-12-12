{
  pkgs,
  rustToolchain,
  nativeBuildInputs,
  runtimeLibs,
  editorLibs,
}: let
  inherit (pkgs) stdenv lib;

  mkShell =
    if stdenv.hostPlatform.isLinux
    then
      pkgs.mkShell.override {
        stdenv = pkgs.stdenvAdapters.useMoldLinker pkgs.clangStdenv;
      }
    else pkgs.mkShell;
in
  mkShell {
    name = "catchlight-dev";

    nativeBuildInputs = [rustToolchain] ++ nativeBuildInputs;

    packages =
      (with pkgs; [
        git-lfs

        rust-analyzer
        cargo-deny
        cargo-edit
        cargo-watch

        # Vite's plugins still shell out to `nodejs`.
        bun
        nodejs
        # Must match the workspace's `wasm-bindgen` crate version.
        (callPackage ./wasm-bindgen-cli.nix {})

        uv
        (python3.withPackages (ps: [ps.numpy]))

        ffmpeg-headless
      ])
      ++ lib.optionals stdenv.hostPlatform.isLinux [
        # `vulkaninfo --summary` is how you check which ICD the loader actually
        # picked when a headless render fails to find an adapter.
        pkgs.vulkan-tools

        # Mesa's lavapipe CPU Vulkan ICD, found via XDG_DATA_DIRS; headless
        # Chromium reaches WebGPU through it too.
        pkgs.mesa

        # Playwright's downloaded browser does not run on NixOS, so the e2e
        # test takes this executable from PATH.
        pkgs.chromium
        # WebGPU presentation tests need an X11 compositor surface.
        pkgs.xvfb-run
      ];

    # The native apps link gpui's text and windowing stack, and Stage links
    # PipeWire for handing frames to streaming software.
    buildInputs = editorLibs ++ lib.optionals stdenv.hostPlatform.isLinux [pkgs.pipewire];

    env =
      {
        # SQLite is C, built for the browser by `catchlight-project-wasm`.
        # The wrapped compiler adds the host's headers and hardening flags,
        # neither of which that target takes.
        CC_wasm32_unknown_unknown = "${pkgs.llvmPackages.clang-unwrapped}/bin/clang";
        AR_wasm32_unknown_unknown = "${pkgs.llvmPackages.bintools-unwrapped}/bin/llvm-ar";
      }
      // lib.optionalAttrs stdenv.hostPlatform.isLinux {
      # Host builds carry a run path to the libraries they `dlopen`, so
      # nothing else in the shell inherits them through LD_LIBRARY_PATH.
      # A RUSTFLAGS or CARGO_ENCODED_RUSTFLAGS overrides this.
      "CARGO_TARGET_${stdenv.hostPlatform.rust.cargoEnvVarTarget}_RUSTFLAGS" = "-C link-arg=-Wl,-rpath,${lib.makeLibraryPath runtimeLibs}";
      # `pipewire-sys` generates its bindings with bindgen.
      LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
    };
  }
