{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    treefmt-nix = {
      url = "github:numtide/treefmt-nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # The toolchain and the package builder: Rust's own release
    # manifests, and a builder that keeps compiled dependencies in a
    # derivation of their own.
    rust-dev-tools = {
      url = "github:cfcosta/rust-dev-tools.nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # libghostty-vt, the terminal emulator behind heiko-tools' `terminal`
    # feature (docs/decisions/0010-terminal-rendering.md). Pinned at the
    # Ghostty commit that the `libghostty-vt-sys` revision in Cargo.toml
    # builds against (GHOSTTY_COMMIT in its build.rs). The two must move
    # together: a bindings bump that pins a new commit needs this input
    # bumped in the same change. Its own nixpkgs and Zig are kept, so its
    # Zig build matches what Ghostty tests.
    ghostty.url = "github:ghostty-org/ghostty/108cacb17ed8990840cd14abfce43d8ed8503ca1";
    # The jj CLI the tests compare heiko-vcs with: it must be the
    # version of the jj-lib in Cargo.lock (0.47.0), so the two move
    # together. A nixos-unstable revision whose jujutsu is that version;
    # only the dev shell uses it, and only through `HEIKO_TEST_JJ`.
    nixpkgs-jj.url = "github:NixOS/nixpkgs/f9a75f41be3a74eab55d3a7679d34ad6cc0da977";
  };

  outputs =
    {
      ghostty,
      nixpkgs,
      nixpkgs-jj,
      rust-dev-tools,
      treefmt-nix,
      ...
    }:
    let
      supportedSystems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      eachSystem =
        f:
        builtins.listToAttrs (
          map (system: {
            name = system;
            value = f system;
          }) supportedSystems
        );

      # A store path, not a derivation: its identity depends on the shipped
      # files, not on nixpkgs, the Rust toolchain, or the host system.
      pluginBundle = builtins.path {
        path = ./plugins;
        name = "heiko-plugins";
        filter =
          path: type:
          let
            name = builtins.baseNameOf path;
          in
          if type == "directory" then
            name != "tests" && builtins.match "[.].*" name == null
          else
            type == "regular" && builtins.match ".*[.](json|luau|md|toml)" name != null;
      };

      clientSource =
        let
          root = ./client/default;
          assetList = root + "/client-assets.txt";
          assets =
            if builtins.pathExists assetList then
              builtins.map (name: builtins.head (builtins.match "[[:space:]]*(.*[^[:space:]])[[:space:]]*" name))
                (
                  builtins.filter (name: builtins.isString name && builtins.match "[[:space:]]*" name == null) (
                    builtins.split "\n" (builtins.readFile assetList)
                  )
                )
            else
              [ ];
          prefix = builtins.stringLength (toString root) + 1;
        in
        builtins.path {
          path = root;
          name = "heiko-client-source";
          filter =
            path: type:
            let
              relative = builtins.substring prefix (-1) path;
            in
            if type == "directory" then
              relative == "" || relative == "src" || builtins.match "assets(/.*)?" relative != null
            else
              type == "regular"
              && (
                builtins.elem relative (
                  [
                    "heiko.toml"
                    "client-assets.txt"
                  ]
                  ++ assets
                )
                || builtins.match "src/[^/]+[.]luau" relative != null
              );
        };

      forEachSupportedSystem =
        f:
        eachSystem (
          system:
          f (
            let
              pkgs = import nixpkgs { inherit system; };

              # Stable from rust-toolchain.toml, with rustfmt from a pinned
              # nightly: rustfmt.toml's import options are nightly-only.
              # The linker stays the platform default.
              setup =
                rust:
                rust-dev-tools.setup pkgs {
                  name = "heiko";
                  inherit rust;
                  overrides = {
                    linux.useMold = false;
                    darwin.useLLD = false;
                  };
                };
              rdt = setup (
                rust-dev-tools.version.fromToolchainFile ./rust-toolchain.toml
                // {
                  rustfmt = rust-dev-tools.version.fromToolchain "nightly" "2026-08-04";
                }
              );
              inherit (rdt) rust;

              # The phone build (docs/decisions/0013-phones-connect-to-a-running-heiko.md):
              # the same toolchain with the Android target, and an Android
              # SDK with the NDK. The SDK is unfree and needs its license
              # accepted, so it gets a nixpkgs of its own, and only the
              # opt-in `android` dev shell and the phone's packages pull it
              # in.
              androidRust =
                (setup (
                  rust-dev-tools.version.fromToolchainFile ./rust-toolchain.toml
                  // {
                    targets = [ "aarch64-linux-android" ];
                  }
                )).rust;
              androidPkgs = import nixpkgs {
                inherit system;
                config = {
                  allowUnfree = true;
                  android_sdk.accept_license = true;
                };
              };
              # What heiko-phone's Gradle project asks for: compileSdk
              # 34 and Android Gradle Plugin 9 (build tools 36). The NDK
              # links the Rust library (minSdk 31: Android 12).
              androidSdk =
                (androidPkgs.androidenv.composeAndroidPackages {
                  platformVersions = [
                    "34"
                    "35"
                    "36"
                  ];
                  buildToolsVersions = [
                    "34.0.0"
                    "35.0.0"
                    "36.0.0"
                  ];
                  includeNDK = true;
                  ndkVersions = [ "29.0.14206865" ];
                  includeEmulator = false;
                  includeSystemImages = false;
                }).androidsdk;

              # heiko (Rune) links xcb and xkbcommon, and loads Vulkan,
              # Wayland and X11 at runtime.
              guiLibs = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux (
                with pkgs;
                [
                  fontconfig
                  freetype
                  libx11
                  libxcb
                  libxcursor
                  libxi
                  libxkbcommon
                  libxrandr
                  vulkan-loader
                  wayland
                ]
              );

              # Found through pkg-config by `libghostty-vt-sys`'s
              # `pkg-config` feature, so cargo never runs git or Zig. Its
              # `dev` output holds the static library and the `.pc` files.
              libghostty-vt = ghostty.packages.${system}.libghostty-vt;

              # Nix builds libghostty-vt for the host only. For the phone,
              # `libghostty-vt-sys` builds it itself from the same Ghostty
              # source, with the Zig and the Zig packages Ghostty pins, so
              # the build never fetches.
              ghosttyVendor = {
                GHOSTTY_SOURCE_DIR = "${ghostty}";
                GHOSTTY_ZIG_SYSTEM_DIR = "${libghostty-vt.deps}";
                zig = ghostty.inputs.zig.packages.${system}."0.17.0";
              };

              # Shared by every Rust package: the git dependencies' hashes.
              cargoLock = {
                lockFile = ./Cargo.lock;
                outputHashes = {
                  "libghostty-vt-0.2.1" = "sha256-e5YkGJxvKF6kNaFlRC9M1VCftcKrk3YgnirkW/EXlCQ=";
                  "rune-0.0.1" = "sha256-bH5q5gi6SRBGoITko26pBdmshDGFo4ZpXSftdDn66Oo=";
                };
              };

              # Keep crate-local compile inputs and the entry files Cargo
              # needs for target discovery, but not test and benchmark data.
              desktopRustSource =
                let
                  inherit (pkgs.lib) fileset;
                  directoriesIn =
                    root:
                    map (name: root + "/${name}") (
                      builtins.attrNames (pkgs.lib.filterAttrs (_: type: type == "directory") (builtins.readDir root))
                    );
                  crateDirs = pkgs.lib.concatMap directoriesIn [
                    ./crates
                    ./crates/plugins
                  ];
                  filesOutsideTargetRoots =
                    dir:
                    if !builtins.pathExists dir then
                      fileset.maybeMissing dir
                    else
                      let
                        targetRoots = pkgs.lib.mapAttrsToList (
                          name: type:
                          if type == "directory" then
                            fileset.maybeMissing (dir + "/${name}/main.rs")
                          else if type == "regular" && pkgs.lib.hasSuffix ".rs" name then
                            dir + "/${name}"
                          else
                            fileset.unions [ ]
                        ) (builtins.readDir dir);
                      in
                      fileset.difference dir (fileset.unions targetRoots);
                  phone = ./crates/heiko-phone;
                  phoneBinaries = fileset.maybeMissing (phone + "/src/bin");
                  phoneDiscovery = fileset.unions (
                    map (path: fileset.maybeMissing (phone + "/${path}")) [
                      "Cargo.toml"
                      "build.rs"
                      "src/lib.rs"
                      "src/main.rs"
                    ]
                    ++ [ (fileset.difference phoneBinaries (filesOutsideTargetRoots (phone + "/src/bin"))) ]
                    ++
                      map
                        (
                          path:
                          fileset.difference (fileset.maybeMissing (phone + "/${path}")) (
                            filesOutsideTargetRoots (phone + "/${path}")
                          )
                        )
                        [
                          "tests"
                          "benches"
                          "examples"
                        ]
                  );
                  phoneOnly = fileset.difference phone phoneDiscovery;
                  developmentFiles = map (import ./nix/cargo-development-files.nix { inherit (pkgs) lib; }) crateDirs;
                in
                fileset.toSource {
                  root = ./.;
                  fileset =
                    fileset.difference
                      (fileset.unions [
                        ./Cargo.toml
                        ./Cargo.lock
                        ./LICENSE
                        ./THIRD_PARTY_NOTICES.md
                        ./crates
                      ])
                      (
                        fileset.difference (fileset.unions (
                          [ phoneOnly ] ++ developmentFiles
                        )) ./crates/heiko-plugin/examples/client-sdk
                      );
                };

              heikoBin = rdt.buildRustPackage {
                pname = "heiko";
                version = "0.1.0";
                src = desktopRustSource;

                inherit cargoLock;
                cargoPackages = [
                  "heiko"
                  "heiko-plugin"
                ];
                # Tests run in CI (`cargo nextest run`); skip them
                # during `nix build` / `nixos-rebuild`.
                doCheck = false;

                # The sqlx query metadata is committed; no database at build time.
                env.SQLX_OFFLINE = "true";

                # Planned crates get only the native inputs they declare.
                crateOverrides =
                  pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
                    yeslogic-fontconfig-sys = _: { buildInputs = [ pkgs.fontconfig ]; };
                  }
                  // {
                    # Embeds client/default/src/*.luau at compile time via
                    # build.rs; stage just the filtered Luau directory into
                    # this crate's build/compile sandboxes so Luau edits do
                    # not invalidate unrelated workspace crates.
                    heiko-ui-rune = _: {
                      preBuild = ''
                        mkdir -p "$NIX_BUILD_TOP/ws/client/default"
                        ln -sfn ${clientSource}/src "$NIX_BUILD_TOP/ws/client/default/src"
                      '';
                    };
                    # Its build script finds the flake's libghostty-vt through
                    # pkg-config; without both it falls back to cloning Ghostty,
                    # which the sandbox cannot.
                    libghostty-vt-sys = _: {
                      nativeBuildInputs = [ pkgs.pkg-config ];
                      buildInputs = [ libghostty-vt ];
                    };
                  };

                nativeBuildInputs = [
                  pkgs.pkg-config
                  pkgs.makeWrapper
                ]
                ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                  pkgs.copyDesktopItems
                  pkgs.librsvg
                ];
                buildInputs = guiLibs ++ [ libghostty-vt ];

                # The Linux menu entry. It and the icon are named for the
                # window's app id, `heiko-ui`, so the desktop matches the
                # window to them.
                desktopItems = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                  (pkgs.makeDesktopItem {
                    name = "heiko-ui";
                    desktopName = "Heiko";
                    comment = "Work with coding agents on your repositories";
                    exec = "heiko";
                    icon = "heiko-ui";
                    categories = [ "Development" ];
                    startupWMClass = "heiko-ui";
                  })
                ];

                # Licenses and the desktop icon belong to the binary package.
                postInstall = ''
                  mkdir -p $out/share/licenses/heiko
                  install -Dm644 LICENSE $out/share/licenses/heiko/LICENSE
                  install -Dm644 THIRD_PARTY_NOTICES.md $out/share/licenses/heiko/THIRD_PARTY_NOTICES.md
                  install -Dm644 crates/heiko-ui-kit-rune/assets/fonts/OFL*.txt -t $out/share/licenses/heiko/
                ''
                + pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
                  icon=crates/heiko/assets/heiko-ui.svg
                  install -Dm644 $icon $out/share/icons/hicolor/scalable/apps/heiko-ui.svg
                  for size in 16 24 32 48 64 128 256 512; do
                    dir=$out/share/icons/hicolor/''${size}x''${size}/apps
                    mkdir -p $dir
                    rsvg-convert -w $size -h $size $icon -o $dir/heiko-ui.png
                  done
                '';

                # On Linux, Rune opens Vulkan, Wayland and X11 with dlopen, so the
                # binary needs them on its library path, and an agent's commands
                # run in `bwrap` (ADR 0037). jj-lib's push runs `git`, the one
                # thing heiko runs it for (ADR 0023).
                postFixup =
                  let
                    wrapperArgs =
                      pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                        "--prefix LD_LIBRARY_PATH : ${pkgs.lib.makeLibraryPath guiLibs}"
                      ]
                      ++ [
                        "--prefix PATH : ${
                          pkgs.lib.makeBinPath (
                            [ pkgs.git ] ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.bubblewrap ]
                          )
                        }"
                      ];
                    wrap =
                      if pkgs.stdenv.hostPlatform.isDarwin then
                        ''makeWrapper "$out/libexec/heiko" "$out/bin/heiko"''
                      else
                        "wrapProgram $out/bin/heiko";
                  in
                  pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isDarwin ''
                    mkdir -p "$out/libexec"
                    mv "$out/bin/heiko" "$out/libexec/heiko"
                  ''
                  + ''
                    ${wrap} \
                      ${pkgs.lib.concatStringsSep " \\\n  " wrapperArgs}
                  '';

                meta = {
                  description = "A Rune interface for heiko agents";
                  homepage = "https://github.com/cfcosta/heiko";
                  license = pkgs.lib.licenses.mit;
                  mainProgram = "heiko";
                  platforms = pkgs.lib.platforms.linux ++ [ "aarch64-darwin" ];
                };
              };

              clientBundle = pkgs.runCommand "heiko-default-client" { } ''
                mkdir -p "$out"
                "${heikoBin}/bin/heiko-plugin" pack-client ${clientSource} --out "$out/default.bundle"
              '';

              heikoApp = pkgs.callPackage ./nix/heiko-app.nix {
                inherit heikoBin pluginBundle clientBundle;
                icon = ./crates/heiko/assets/heiko-ui.svg;
              };

              heiko = pkgs.symlinkJoin {
                name = "heiko";
                paths = [ heikoBin ];
                nativeBuildInputs = [ pkgs.makeWrapper ];
                inherit (heikoBin) meta;
                passthru = { inherit (heikoBin) cargoArtifacts crates; };
                postBuild = ''
                  mkdir -p "$out/share/heiko"
                  ln -s ${pluginBundle} "$out/share/heiko/plugins"
                  ln -s ${clientBundle} "$out/share/heiko/client"

                  # current_exe() sees the original binary, not the join.
                  for program in heiko heiko-plugin; do
                    rm "$out/bin/$program"
                    authorEnv=()
                    if [[ "$program" == heiko-plugin ]]; then
                      authorEnv=(
                        --run 'if [[ -z $HEIKO_LUAU_ANALYZE ]]; then unset HEIKO_LUAU_ANALYZE; fi'
                        --set-default HEIKO_LUAU_ANALYZE ${pkgs.luau}/bin/luau-analyze
                      )
                    fi
                    makeWrapper "${heikoBin}/bin/$program" "$out/bin/$program" \
                      --run 'if [[ -z $HEIKO_PLUGINS_DIR ]]; then unset HEIKO_PLUGINS_DIR; fi' \
                      --run 'if [[ -z $HEIKO_CLIENT_BUNDLE ]]; then unset HEIKO_CLIENT_BUNDLE; fi' \
                      --set-default HEIKO_PLUGINS_DIR "$out/share/heiko/plugins" \
                      --set-default HEIKO_CLIENT_BUNDLE "$out/share/heiko/client/default.bundle" \
                      "''${authorEnv[@]}"
                  done

                  unset HEIKO_PLUGINS_DIR HEIKO_CLIENT_BUNDLE
                  "$out/bin/heiko" --version
                  "$out/bin/heiko-plugin" check
                  "$out/bin/heiko-plugin" check-root
                  test -f "$out/share/heiko/plugins/heiko-memory/fixtures/demo.json"
                  test -f "$out/share/heiko/plugins/examples/word-count/heiko.toml"
                  test -f "$out/share/licenses/heiko/LICENSE"
                  test -f "$out/share/licenses/heiko/THIRD_PARTY_NOTICES.md"
                  test -f "$out/share/licenses/heiko/OFL-InstrumentSans.txt"
                ''
                + pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isDarwin ''
                  mkdir -p "$out/Applications"
                  ln -s "${heikoApp}/Heiko.app" "$out/Applications/Heiko.app"
                '';
              };

              # The phone's packages: `nix build .#heiko-phone-apk`. Only on
              # x86_64-linux, the one host the NDK ships prebuilt for.
              phone = pkgs.callPackage ./nix/heiko-phone.nix {
                inherit
                  androidRust
                  androidSdk
                  ghosttyVendor
                  clientBundle
                  ;
                inherit cargoLock;
              };

              formatter =
                (treefmt-nix.lib.evalModule pkgs {
                  projectRootFile = "flake.nix";

                  settings = {
                    allow-missing-formatter = true;
                    verbose = 0;

                    global.excludes = [
                      "*.lock"
                      # Generated by `cargo sqlx prepare`; formatting it causes churn.
                      "crates/*/.sqlx/*"
                      # Written by scripts/update-android-deps.sh.
                      "crates/heiko-phone/android/deps.json"
                    ];

                    formatter = {
                      nixfmt.options = [ "--strict" ];

                      rustfmt = {
                        package = rust;

                        options = [
                          "--config-path"
                          "${./rustfmt.toml}"
                        ];
                      };
                    };
                  };

                  programs = {
                    nixfmt.enable = true;
                    oxfmt.enable = true;
                    rustfmt = {
                      enable = true;
                      package = rust;
                    };
                    taplo.enable = true;
                  };
                }).config.build.wrapper;
            in
            {
              inherit
                androidRust
                androidSdk
                clientBundle
                formatter
                ghosttyVendor
                guiLibs
                libghostty-vt
                phone
                pkgs
                rust
                system
                heiko
                heikoBin
                ;
            }
          )
        );
    in
    {
      formatter = forEachSupportedSystem ({ formatter, ... }: formatter);

      # `nix build .#heiko-plugins` also accepts a store path. The packages
      # output, unlike legacyPackages, requires a derivation.
      legacyPackages = eachSystem (_: {
        heiko-plugins = pluginBundle;
      });

      packages = forEachSupportedSystem (
        {
          phone,
          clientBundle,
          system,
          heiko,
          heikoBin,
          ...
        }:
        {
          inherit heiko;
          heiko-bin = heikoBin;
          heiko-client-bundle = clientBundle;
          default = heiko;
        }
        // (
          if system == "x86_64-linux" then
            {
              heiko-phone-lib = phone.lib;
              heiko-phone-assets = phone.assets;
              heiko-phone-apk = phone.apk;
              # `scripts/update-android-deps.sh` builds and runs it.
              heiko-phone-update-deps = phone.updateDeps;
            }
          else
            { }
        )
      );

      apps = forEachSupportedSystem (
        {
          phone,
          pkgs,
          system,
          heiko,
          ...
        }:
        {
          default = {
            type = "app";
            program = pkgs.lib.getExe heiko;
          };
        }
        // pkgs.lib.optionalAttrs (system == "x86_64-linux") {
          heiko-phone-install = {
            type = "app";
            program = pkgs.lib.getExe phone.install;
          };
        }
      );

      devShells = forEachSupportedSystem (
        {
          androidRust,
          androidSdk,
          pkgs,
          rust,
          formatter,
          ghosttyVendor,
          guiLibs,
          libghostty-vt,
          system,
          ...
        }:
        {
          # `nix develop .#android`: the phone build. Kept apart from the
          # default shell, which it would grow by several gigabytes. No C
          # compiler of its own: cargo-ndk points cc-rs at the NDK's clang,
          # and a host `CC` or `NIX_CFLAGS_COMPILE` would win over it.
          android =
            let
              sdk = "${androidSdk}/libexec/android-sdk";
            in
            pkgs.mkShellNoCC {
              name = "heiko-android";

              buildInputs = with pkgs; [
                formatter
                androidRust
                androidSdk
                cargo-ndk
                gradle_9
                jdk21
                ghosttyVendor.zig
                python3
              ];

              nativeBuildInputs = [ pkgs.pkg-config ];

              ANDROID_HOME = sdk;
              ANDROID_SDK_ROOT = sdk;
              ANDROID_NDK_HOME = "${sdk}/ndk/29.0.14206865";
              ANDROID_NDK_ROOT = "${sdk}/ndk/29.0.14206865";
              JAVA_HOME = pkgs.jdk21.home;
              inherit (ghosttyVendor) GHOSTTY_SOURCE_DIR GHOSTTY_ZIG_SYSTEM_DIR;
              # Gradle's own aapt2 comes from Maven, dynamically linked
              # against a filesystem NixOS does not have; the SDK's is
              # patched for Nix.
              GRADLE_OPTS = "-Dorg.gradle.project.android.aapt2FromMavenOverride=${sdk}/build-tools/36.0.0/aapt2";
              # The on-device Luau VM uses the NDK's C++ shared runtime.
              # cargo-ndk stages libc++_shared.so alongside libheiko_phone.so.
              CARGO_NDK_LINK_LIBCXX_SHARED = "true";

              # Whatever the host toolchain leaves behind, from Nix's setup
              # hooks or an outer shell, would go to the NDK's clang too.
              shellHook = ''
                unset CC CXX AR LD AS NM RANLIB STRIP OBJCOPY OBJDUMP READELF SIZE STRINGS
                unset CC_FOR_TARGET CXX_FOR_TARGET AR_FOR_TARGET LD_FOR_TARGET AS_FOR_TARGET
                unset NIX_CFLAGS_COMPILE NIX_LDFLAGS NIX_CC_FOR_TARGET NIX_BINTOOLS_FOR_TARGET
              '';
            };

          default = pkgs.mkShell (
            {
              name = "heiko";

              buildInputs =
                with pkgs;
                [
                  formatter
                  rust

                  bacon
                  cargo-deny
                  cargo-mutants
                  cargo-nextest
                  cargo-watch

                  curl
                  # heiko-direnv's test of the real direnv runs it.
                  direnv
                  jq
                  luau
                  luau-lsp
                  sqlx-cli
                ]
                # An agent's commands run in `bwrap` (ADR 0037); its tests
                # run real ones.
                ++ pkgs.lib.optional pkgs.stdenv.hostPlatform.isLinux pkgs.bubblewrap
                ++ guiLibs
                ++ [ libghostty-vt ];

              nativeBuildInputs = [ pkgs.pkg-config ];

              # The jj CLI at jj-lib's version, which heiko-vcs's tests
              # compare heiko with. Not on `PATH`: the shell's `jj` stays the
              # person's own.
              HEIKO_TEST_JJ = "${nixpkgs-jj.legacyPackages.${system}.jujutsu}/bin/jj";
            }
            // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
              LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath guiLibs;
              # What nextest preloads into tests so they skip disk syncs
              # (scripts/no-disk-syncs.sh).
              HEIKO_TEST_PRELOAD = "${pkgs.libeatmydata}/lib/libeatmydata.so";
            }
          );
        }
      );
    };
}
