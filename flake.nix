{
  inputs = {
    # A fixed URL, not the `nixpkgs` registry name, so a machine whose
    # registry pins nixpkgs to a local path cannot lock that path.
    nixpkgs.url = "https://channels.nixos.org/nixos-unstable/nixexprs.tar.xz";
    flake-parts = {
      url = "github:hercules-ci/flake-parts";
      inputs.nixpkgs-lib.follows = "nixpkgs";
    };
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    crane.url = "github:ipetkov/crane";
  };

  outputs = inputs @ {
    flake-parts,
    fenix,
    crane,
    ...
  }:
    flake-parts.lib.mkFlake {inherit inputs;} {
      systems = ["x86_64-linux" "aarch64-linux" "aarch64-darwin"];

      perSystem = {
        config,
        pkgs,
        lib,
        system,
        ...
      }: let
        inherit (pkgs.stdenv.hostPlatform) isLinux;
        releaseVersion = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;
        rustToolchain = fenix.packages.${system}.fromToolchainFile {
          file = ./rust-toolchain.toml;
          sha256 = "sha256-W3A3rtdDaQW5yOvFr5JVTfngRUCKKUqPCPIW/3aH0nM=";
        };

        # wgpu, winit and bevy `dlopen` these at run time, so linking alone is
        # not enough for a `cargo run` out of the shell.
        nativeBuildInputs = [pkgs.pkg-config];
        runtimeLibs = lib.optionals isLinux (with pkgs; [
          vulkan-loader
          libxkbcommon
          wayland
          libx11
          libxcursor
          libxi
          libxrandr
        ]);
        # gpui's text and windowing stack links these on top, and the
        # Editor plays review clips' sound through ALSA.
        editorLibs = runtimeLibs ++ lib.optionals isLinux (with pkgs; [fontconfig freetype libxcb alsa-lib]);

        craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;

        # Keep shaders, crate Markdown embedded by rustdoc, the render
        # schema's JSON example, the Project store's conformance cases, the
        # lip-sync shape network, the native icons and the editor CLI's copy of
        # the authoring skill's scripts. Git LFS model fixtures stay out, so a plain clone is enough
        # to build the binaries. A listed file that moves fails evaluation.
        src = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            (craneLib.fileset.commonCargoSources ./.)
            (lib.fileset.fileFilter (file: file.hasExt "wgsl" || file.hasExt "md") ./crates)
            (lib.fileset.fileFilter (file: file.name == "LICENSE-MIT" || file.name == "LICENSE-APACHE") ./.)
            ./THIRD-PARTY-NOTICES.md
            ./crates/catchlight-cli/tests/fixtures/render-spec.json
            ./crates/catchlight-project/src/conformance/cases.json
            ./crates/catchlight-extension-expressions/src/lipsync/shapes.bin
            ./crates/catchlight-importer/src/livliv/model-v4.json
            ./crates/catchlight-importer/src/livliv/keyforms-v1.json
            (lib.fileset.fileFilter (file: file.hasExt "svg") ./crates/catchlight-ui/icons)
            (lib.fileset.fileFilter (file: file.hasExt "py") ./crates/catchlight-editor-cli/skill)
          ];
        };

        commonArgs = {
          inherit src;
          version = releaseVersion;
          strictDeps = true;
          # Tests need LFS fixtures and a GPU, so they run locally only.
          doCheck = false;
        };
        # crane's default `cargoExtraArgs` is `--locked`; naming packages
        # replaces it, so each build restates it. Face tracking's ONNX
        # Runtime is fetched by its build script, which the sandbox forbids,
        # so the editors build without their default `tracking` feature and
        # make no review clip from a reference video.
        crate = pname: extraArgs:
          commonArgs
          // {
            inherit pname;
            cargoExtraArgs = "--locked --no-default-features -p ${pname} ${extraArgs}";
          };

        # The linker records no run path for a library it never linked, so a
        # binary that `dlopen`s these is patched to name them.
        addRunPath = libs: name:
          lib.optionalAttrs (isLinux && libs != []) {
            postFixup = ''
              patchelf --add-rpath ${lib.makeLibraryPath libs} $out/bin/${name}
            '';
          };

        binaries = ["catchlight-editor-server" "catchlight-cli" "catchlight-editor-cli"];
        cargoArtifacts = craneLib.buildDepsOnly (commonArgs
          // {
            inherit nativeBuildInputs;
            pname = "catchlight-binaries";
            cargoExtraArgs = "--locked --no-default-features" + lib.concatMapStrings (p: " -p ${p}") binaries;
          });
        binary = name:
          craneLib.buildPackage (crate name ""
            // {
              inherit cargoArtifacts nativeBuildInputs;
            }
            # The editor-cli renders nothing.
            // addRunPath (lib.optionals (name != "catchlight-editor-cli") runtimeLibs) name);

        # The native Editor builds apart: gpui's text and windowing stack
        # links libraries no other binary needs. Linux only, since gpui
        # compiles its Metal shaders with Xcode, which the Nix sandbox lacks.
        editorArgs =
          crate "catchlight-editor" ""
          // {
            inherit nativeBuildInputs;
            buildInputs = editorLibs;
          };
      in {
        packages =
          lib.genAttrs binaries binary
          // {
            # The importer needs neither the editor's dependency build nor GPU libs.
            catchlight-importer = let
              args = crate "catchlight-importer" "--features cli";
            in
              craneLib.buildPackage (args // {cargoArtifacts = craneLib.buildDepsOnly args;});
          }
          // lib.optionalAttrs isLinux {
            catchlight-editor = craneLib.buildPackage (editorArgs
              // {cargoArtifacts = craneLib.buildDepsOnly editorArgs;}
              // addRunPath editorLibs "catchlight-editor");
          };

        checks = config.packages;

        devShells.default = import ./nix/shell.nix {
          inherit pkgs rustToolchain nativeBuildInputs runtimeLibs editorLibs;
        };

        formatter = pkgs.alejandra;
      };
    };
}
