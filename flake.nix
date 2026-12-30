{
  description = "Arto - the Art of Reading Markdown";

  nixConfig = {
    extra-substituters = [ "https://arto.cachix.org" ];
    extra-trusted-public-keys = [ "arto.cachix.org-1:yaH0JQomRJTosIcTh2xZPKBEny41D7h6QUePYQzWYqc=" ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    rust-overlay = {
      url = "git+https://github.com/oxalica/rust-overlay?shallow=1";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    crane.url = "github:ipetkov/crane";
    nix-github-release = {
      url = "github:lambdalisue/nix-github-release/v0.1.0";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
      crane,
      nix-github-release,
    }:
    let
      # No x86_64-darwin: nixpkgs dropped it in 26.11, so the pinned
      # nixpkgs-unstable input cannot evaluate packages for it, and the
      # release DMG has only ever been built for Apple silicon.
      systems = [
        "aarch64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      eachSystem = nixpkgs.lib.genAttrs systems;
      pkgsFor =
        system:
        import nixpkgs {
          inherit system;
          overlays = [ (import rust-overlay) ];
        };
      # The toolchain rust-toolchain.toml pins, which rustup also reads on the
      # legs that build without Nix, so every build compiles with one rustc.
      rustFor = pkgs: pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
      craneLibFor = pkgs: (crane.mkLib pkgs).overrideToolchain rustFor;
    in
    {
      packages = eachSystem (
        system:
        let
          pkgs = pkgsFor system;
          inherit (pkgs) lib;
          craneLib = craneLibFor pkgs;

          # Package metadata. The version is the tag this flake was fetched at,
          # read from the root VERSION that GitHub fills in when it serves the
          # archive (see github:lambdalisue/nix-github-release); a checkout
          # builds as 0.0.0-<commit>. The package name is the app crate's.
          cargoToml = builtins.fromTOML (builtins.readFile ./crates/arto/Cargo.toml);
          artoVersion = nix-github-release.lib.version { inherit self; };
          packageMeta = {
            pname = cargoToml.package.name;
            version = artoVersion;
          };

          # Platform detection
          isDarwin = pkgs.stdenv.hostPlatform.isDarwin;
          isLinux = pkgs.stdenv.hostPlatform.isLinux;

          # App bundle paths (used in build and apps)
          appBundleName = "Arto.app";
          appExecutableName = "arto"; # lowercase executable name
          dxBundlePath =
            if isDarwin then
              "target/dx/${packageMeta.pname}/bundle/macos/macos"
            # dx build (not bundle) outputs here; bundle fails in Nix sandbox
            # due to permission errors in the .deb/.AppImage packagers.
            else
              "target/dx/${packageMeta.pname}/release/linux/app";

          frontend-assets = pkgs.stdenvNoCC.mkDerivation (finalAttrs: {
            pname = "${packageMeta.pname}-frontend-assets";
            inherit (packageMeta) version;
            # The frontend bundles the English catalog of its own words, which
            # lives with the app's other translations under crates/arto/locales.
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./frontend
                ./crates/arto/locales
              ];
            };
            pnpmRoot = "frontend";

            nativeBuildInputs = [
              pkgs.nodejs-slim
              pkgs.pnpm_10
              pkgs.pnpmConfigHook
            ];

            pnpmDeps = pkgs.fetchPnpmDeps {
              inherit (finalAttrs) pname version;
              # The dependencies are the lockfile's alone, so they are fetched
              # from the frontend directory and the hash does not move when a
              # translation does.
              src = ./frontend;
              pnpm = pkgs.pnpm_10;
              # To update this hash when frontend dependencies change:
              # 1. Change hash to: lib.fakeHash or ""
              # 2. Run: nix build .#frontend-assets
              # 3. Copy the expected hash from error message
              # 4. Update hash value below
              hash = "sha256-NkOQJMC6cbsSAd16wuc9Dic49bY5oT6VU9OYr3IlX/4=";
              fetcherVersion = 3;
            };

            buildPhase = ''
              runHook preBuild
              # Override output directory for Nix build
              export VITE_OUT_DIR=$out
              cd frontend
              pnpm run build
              runHook postBuild
            '';

            installPhase = ''
              runHook preInstall
              # Vite outputs directly to $out when VITE_OUT_DIR is set
              runHook postInstall
            '';
          });

          commonArgs = {
            # The workspace root manifest is virtual (no `[package]`), so crane
            # cannot derive a name for the dependency-only build; give it the
            # app's.
            inherit (packageMeta) pname version;
            src = lib.fileset.toSource rec {
              # The Cargo workspace root: every crate under crates/ plus the
              # non-Rust files the app crate embeds or that Dioxus.toml points at.
              root = ./.;
              fileset = lib.fileset.unions [
                (craneLib.fileset.commonCargoSources root)
                (root + /clippy.toml)
                (root + /crates/arto/assets)
                (root + /crates/arto/Dioxus.toml)
                # Keybinding presets are JSON embedded with include_str!, which
                # commonCargoSources (Rust sources only) leaves out.
                (root + /crates/arto-keybindings/src/presets)
                # The interface's translations, read by rust_i18n::i18n! and
                # include_str! as the app crate compiles.
                (root + /crates/arto/locales)
                # Shown in Preferences beside the settings of a driver, and
                # embedded with include_str! like the translations.
                (root + /docs/spec/drivers.md)
                # The sources and licences of the colour themes, embedded with
                # include_str! by the page crate.
                (root + /frontend/themes/SOURCES.md)
                (root + /frontend/themes/LICENSES)
                # Dioxus.toml references the icon, Info.plist, the NSIS hook
                # and LICENSE by relative path from the app crate. Only those
                # subtrees are included: the Quick Look shim and the bundle
                # verifiers under platform/ play no part in the Nix build, so
                # editing them must not invalidate the cargo artifacts.
                (root + /platform/macos/bundle)
                (root + /platform/windows)
                (root + /LICENSE)
              ];
            };
            strictDeps = true;
            # Pass version to build.rs via environment variable
            ARTO_BUILD_VERSION = artoVersion;
            nativeBuildInputs =
              lib.optionals isDarwin [ pkgs.cmake ]
              ++ lib.optionals isLinux [
                pkgs.pkg-config
              ];
            buildInputs =
              lib.optionals isDarwin [
                pkgs.libiconv
              ]
              ++ lib.optionals isLinux [
                pkgs.webkitgtk_4_1
                pkgs.gtk3
                pkgs.libsoup_3
                pkgs.glib
                pkgs.openssl
                pkgs.xdotool
              ];
          };

          cargoArtifacts = craneLib.buildDepsOnly commonArgs;

          # Build-time wrappers for macOS commands
          # See nix/codesign-wrapper.sh and nix/xattr-wrapper.sh for details
          codesignWrapper = pkgs.writeShellScriptBin "codesign" (
            builtins.replaceStrings [ "@CODESIGN_BIN@" ] [ "${pkgs.darwin.sigtool}/bin/codesign" ] (
              builtins.readFile ./nix/codesign-wrapper.sh
            )
          );

          xattrWrapper = pkgs.writeShellScriptBin "xattr" (builtins.readFile ./nix/xattr-wrapper.sh);

          # NOTE: The macOS Quick Look preview extension (Swift shim + Rust
          # `arto_page` static library) is assembled and embedded by the
          # `dx bundle` path in `crates/arto/justfile` (`_embed-quicklook`), which
          # runs on the macOS CI runner with the full Command Line Tools. The
          # Nix build intentionally does not build or embed it.

          # Stamped into Cargo.toml as well, for what reads CARGO_PKG_VERSION
          # rather than ARTO_BUILD_VERSION — arto-page's `--version`.
          stampCargo = nix-github-release.lib.stampCargo {
            inherit pkgs;
            version = artoVersion;
          };

          arto = craneLib.buildPackage (
            stampCargo (
              commonArgs
              // {
                inherit (packageMeta) pname version;
                inherit cargoArtifacts;

                # Disable: some tests depend on macOS display APIs (NSScreen) which
                # are unavailable in the Nix sandbox. Run tests via `cargo test` instead.
                doCheck = false;

                nativeBuildInputs =
                  # Wrappers must come first to override system commands in PATH
                  lib.optionals isDarwin [
                    codesignWrapper
                    xattrWrapper
                  ]
                  ++ [
                    pkgs.dioxus-cli
                  ]
                  ++ lib.optionals isDarwin [
                    pkgs.cmake
                    pkgs.darwin.autoSignDarwinBinariesHook
                  ]
                  ++ lib.optionals isLinux [
                    pkgs.pkg-config
                    pkgs.wrapGAppsHook3
                    pkgs.copyDesktopItems
                  ];

                postPatch = ''
                  mkdir -p crates/arto/assets/frontend crates/arto-page/assets/frontend
                  cp -r ${frontend-assets}/* crates/arto/assets/frontend/
                  # The page crate embeds the stylesheet and the page runtime;
                  # the library bundles come with the released renderer crate.
                  cp ${frontend-assets}/main.css ${frontend-assets}/page.iife.js \
                    crates/arto-page/assets/frontend/
                '';

                # Use buildPhaseCargoCommand instead of cargoBuildCommand because crane's
                # additional build argument `--message-format` cannot be passed to dioxus-cli properly.
                # https://crane.dev/API.html#cranelibbuildpackage
                #
                # `dx` is run from the app crate so it picks up that crate's
                # Dioxus.toml; the output still lands in the workspace `target/`.
                buildPhaseCargoCommand =
                  if isDarwin then
                    ''
                      (cd crates/arto && dx bundle --release --platform desktop --package-types macos)
                    ''
                  else
                    ''
                      (cd crates/arto && dx build --release --platform desktop)
                    '';

                # The build output is a platform-specific bundle, and crane cannot infer the
                # install destination, so we manually install without capturing cargoBuildLog
                # in buildPhase.
                # https://crane.dev/API.html#cranelibinstallfromcargobuildloghook
                doNotPostBuildInstallCargoBinaries = true;

                installPhaseCommand =
                  lib.optionalString isDarwin ''
                    # Find .app bundle (path may change with dioxus-cli versions)
                    app_path="${dxBundlePath}/${appBundleName}"

                    if [[ ! -d "$app_path" ]]; then
                      echo "Error: Expected .app bundle not found at $app_path"
                      echo "Searching for ${appBundleName} in target/dx..."
                      find target/dx -name "${appBundleName}" -type d || true
                      exit 1
                    fi

                    mkdir -p $out/Applications
                    cp -r "$app_path" $out/Applications/

                    # Create symlink for CLI usage (enables `arto` command in PATH)
                    mkdir -p $out/bin
                    ln -s "$out/Applications/${appBundleName}/Contents/MacOS/${appExecutableName}" "$out/bin/${appExecutableName}"
                  ''
                  + lib.optionalString isLinux ''
                    app_dir="${dxBundlePath}"

                    if [[ ! -d "$app_dir" ]]; then
                      echo "Error: Expected build output not found at $app_dir"
                      echo "Searching for build output in target/dx..."
                      find target/dx -type d 2>/dev/null || true
                      exit 1
                    fi

                    # Install the entire app directory (binary + assets) since
                    # Dioxus asset!() macro resolves paths relative to the binary.
                    mkdir -p $out/lib/${appExecutableName}
                    cp -r "$app_dir"/. $out/lib/${appExecutableName}/

                    mkdir -p $out/bin
                    ln -s $out/lib/${appExecutableName}/${appExecutableName} $out/bin/${appExecutableName}

                    # Referenced as its own store path rather than through the
                    # source fileset, so replacing the icon does not rebuild
                    # the cargo dependencies.
                    install -Dm644 ${./platform/linux/arto.png} \
                      $out/share/icons/hicolor/512x512/apps/${appExecutableName}.png
                  '';

                desktopItems = lib.optionals isLinux [
                  (pkgs.makeDesktopItem {
                    name = appExecutableName;
                    desktopName = "Arto";
                    genericName = "Markdown Reader";
                    comment = "Read Markdown, locally and offline";
                    exec = "${appExecutableName} %F";
                    icon = appExecutableName;
                    categories = [
                      "Office"
                      "Viewer"
                    ];
                    mimeTypes = [ "text/markdown" ];
                    # Tao gives GTK no application id, so the window is known
                    # by GTK's program name: the executable's.
                    startupWMClass = appExecutableName;
                  })
                ];

                # Also lets the release check run `--version` against the tag.
                meta.mainProgram = appExecutableName;
              }
            )
          );

          # The standalone page renderer: a plain cargo binary, no Dioxus, no
          # bundle. It embeds the same frontend stylesheet and IIFE bundle as
          # the app, so it shares the frontend-assets derivation and the
          # dependency artifacts; only the install step differs from `arto`.
          arto-page = craneLib.buildPackage (
            stampCargo (
              commonArgs
              // {
                pname = "arto-page";
                inherit (packageMeta) version;
                inherit cargoArtifacts;
                doCheck = false;

                postPatch = ''
                  mkdir -p crates/arto-page/assets/frontend
                  # The page crate embeds the stylesheet and the page runtime;
                  # the library bundles come with the released renderer crate.
                  cp ${frontend-assets}/main.css ${frontend-assets}/page.iife.js \
                    crates/arto-page/assets/frontend/
                '';

                cargoExtraArgs = "-p arto-page --bin arto-page";

                meta.mainProgram = "arto-page";
              }
            )
          );
        in
        {
          default = self.packages.${system}.arto;
          inherit arto arto-page frontend-assets;
        }
      );

      apps = eachSystem (
        system:
        let
          # Access packageMeta from packages let-binding
          inherit (self.packages.${system}) arto arto-page;
          pkgs = nixpkgs.legacyPackages.${system};
          appBundleName = "Arto.app";
          appExecutableName = "arto";
        in
        {
          default = {
            type = "app";
            program =
              if pkgs.stdenv.hostPlatform.isDarwin then
                "${arto}/Applications/${appBundleName}/Contents/MacOS/${appExecutableName}"
              else
                "${arto}/bin/${appExecutableName}";
          };
          # `nix run github:arto-app/Arto#arto-page -- README.md > README.html`
          arto-page = {
            type = "app";
            program = "${arto-page}/bin/arto-page";
          };
        }
      );

      devShells = eachSystem (system: {
        cross =
          let
            pkgs = pkgsFor system;
            rust = rustFor pkgs;
            llvm = pkgs.llvmPackages;
            # The compiler without its Nix wrapper, which would add the host's
            # headers and libraries: everything here comes from Apple's SDK.
            # Options from a configuration file, as clang does not warn there
            # of one a call has no use for, such as the linker of a compile.
            clangConfig = pkgs.writeText "darwin-clang.cfg" ''
              --target=arm64-apple-darwin
              -resource-dir ${llvm.clang}/resource-root
              -fuse-ld=lld
              -B${llvm.lld}/bin
            '';
            clangFor =
              name:
              pkgs.writeShellScript "darwin-${name}" ''
                exec ${llvm.clang-unwrapped}/bin/${name} --config=${clangConfig} "$@"
              '';
          in
          # Compile and link for macOS on Linux; running and packaging need a
          # Mac. Not cargo-zigbuild: zig links a C++ runtime of its own into the
          # app and stamps it with a fixed SDK version, by which macOS decides
          # how the app looks and behaves.
          pkgs.mkShell {
            packages = [
              (rust.override { targets = [ "aarch64-apple-darwin" ]; })
              llvm.llvm # cmake looks for a Mach-O ar and install_name_tool
              pkgs.cmake # llama.cpp, which the Metal backend compiles
              pkgs.just
            ];
            CC_aarch64_apple_darwin = clangFor "clang";
            CXX_aarch64_apple_darwin = clangFor "clang++";
            AR_aarch64_apple_darwin = "${llvm.llvm}/bin/llvm-ar";
            RANLIB_aarch64_apple_darwin = "${llvm.llvm}/bin/llvm-ranlib";
            CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER = clangFor "clang";
            SDKROOT = pkgs.runCommand "macos-sdk-26.1" { } ''
              mkdir -p "$out"
              tar -xJf ${
                pkgs.fetchurl {
                  url = "https://github.com/joseluisq/macosx-sdks/releases/download/26.1/MacOSX26.1.sdk.tar.xz";
                  sha256 = "beee7212d265a6d2867d0236cc069314b38d5fb3486a6515734e76fa210c784c";
                }
              } --strip-components=1 -C "$out"
            '';
          };
        default =
          let
            pkgs = pkgsFor system;
            craneLib = craneLibFor pkgs;
          in
          # The toolchain (cargo, rustc, rustfmt, clippy, rust-analyzer) comes
          # from rust-toolchain.toml through craneLib.
          craneLib.devShell {
            inputsFrom = with self.packages.${system}; [ frontend-assets ];
            packages = [
              pkgs.nixfmt # `just fmt`, `just fmt-check`

              # The same checks CI runs (see .github/workflows/ci.yml), so a
              # failure there can be reproduced with the matching just recipe.
              pkgs.cargo-nextest # `just arto::test-ci`
              pkgs.cargo-hack # `just arto::features`
              pkgs.cargo-deny # `just arto::deny`
              pkgs.cargo-machete # `just arto::machete`
              pkgs.cargo-insta # review rendering snapshots (`cargo insta review`)
              pkgs.lychee # `just docs`
              pkgs.actionlint # `just workflows`
              pkgs.zizmor # `just workflows`

              # Dioxus desktop development
              pkgs.dioxus-cli

              # TypeScript/frontend development (frontend/)
              pkgs.nodejs-slim
              pkgs.pnpm_10

              # Build automation
              pkgs.just
            ]
            ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isDarwin [
              pkgs.cmake
              pkgs.libiconv
            ]
            ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
              pkgs.pkg-config
              pkgs.webkitgtk_4_1
              pkgs.gtk3
              pkgs.libsoup_3
              pkgs.glib
              pkgs.openssl
              pkgs.xdotool
            ];

            # Workaround: Nix sets DEVELOPER_DIR to its apple-sdk, which breaks `just build` dmg creation.
            # https://github.com/NixOS/nixpkgs/issues/355486
            # RUST_SRC_PATH exposes Rust standard library sources for rust-analyzer and similar tools.
            RUST_SRC_PATH = "${rustFor pkgs}/lib/rustlib/src/rust/library";

            shellHook = ''
              unset DEVELOPER_DIR
              echo "🦀 Rust development environment"
              echo "  - cargo: $(cargo --version)"
              echo "  - rustc: $(rustc --version)"
              echo "  - dioxus-cli: $(dx --version)"
              echo ""
              echo "📦 TypeScript development environment"
              echo "  - node: $(node --version)"
              echo "  - pnpm: $(pnpm --version)"
              echo ""
              echo "🔧 Build tools"
              echo "  - just: $(just --version)"
            '';
          };
      });

      formatter = eachSystem (system: nixpkgs.legacyPackages.${system}.nixfmt);
    };
}
