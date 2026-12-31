# honeyamp for Nix, in the style of nixpkgs: `pkgs.callPackage ./package.nix { }`.
# default.nix, shell.nix and flake.nix use this file. GPUI requires Rust 1.100 or newer.
{
  lib,
  rustPlatform,
  cargo-about,
  pkg-config,
  cmake,
  alsa-lib,
  fontconfig,
  freetype,
  libxcb,
  libxkbcommon,
  sqlite,
  vulkan-loader,
  wayland,
}:

let
  # All bundled plugins come from the same commit. Derive crate versions from Cargo.lock.
  pluginsHash = "sha256-xuvgc+A1xO7Arwv9s5bZlZvuFFYNIZiZ3yphWw6tDCg=";
  plugins = builtins.filter (
    pkg: lib.hasPrefix "git+https://github.com/archhaze24/honeyamp-plugins?" (pkg.source or "")
  ) (lib.importTOML ./Cargo.lock).package;

  # Loaded with dlopen at run time, so the linker does not record them.
  runtimeLibraries = [
    vulkan-loader
    wayland
  ];
in
rustPlatform.buildRustPackage {
  pname = "honeyamp";
  version = (lib.importTOML ./Cargo.toml).workspace.package.version;

  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./LICENSE
      ./crates
      ./vendor
      ./assets
      ./packaging/linux
      ./packaging/about.toml
      ./packaging/extra-attributions.txt
      ./packaging/notices.sh
      ./packaging/third-party.hbs
    ];
  };

  cargoLock = {
    lockFile = ./Cargo.lock;
    outputHashes = lib.genAttrs (map (pkg: "${pkg.name}-${pkg.version}") plugins) (_: pluginsHash);
  };

  cargoBuildFlags = [
    "--package"
    "honeyamp"
  ];

  nativeBuildInputs = [
    pkg-config
    cargo-about
    # The Opus decoder (libopus) is compiled from source with CMake.
    cmake
  ];

  buildInputs = [
    alsa-lib
    fontconfig
    freetype
    libxcb
    libxkbcommon
    # The Rust hooks of nixpkgs link the system SQLite instead of the copy rusqlite bundles.
    sqlite
  ]
  ++ runtimeLibraries;

  # CMake is only for the Opus build script, not for configuring this package.
  dontUseCmakeConfigure = true;

  # The tests need the reference encoders (flac, opusenc, lame) and run in the repository's CI.
  doCheck = false;

  postInstall = ''
    install -Dm644 LICENSE -t $out/share/licenses/honeyamp
    sh packaging/notices.sh "$out/share/licenses/honeyamp/THIRD-PARTY.txt"
    install -Dm644 packaging/linux/io.github.archhaze24.honeyamp.desktop \
      -t $out/share/applications
    install -Dm644 packaging/linux/io.github.archhaze24.honeyamp.xml \
      -t $out/share/mime/packages
    mkdir -p $out/share/icons
    cp -r packaging/linux/icons/hicolor $out/share/icons/
  '';

  # After the fixup phase has shrunk the RPATH to the linked libraries.
  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath runtimeLibraries} $out/bin/honeyamp
  '';

  passthru = { inherit runtimeLibraries; };

  meta = {
    description = "Album-centric, keyboard-first music player";
    homepage = "https://github.com/archhaze24/honeyamp";
    license = lib.licenses.gpl3Plus;
    mainProgram = "honeyamp";
    platforms = lib.platforms.linux;
  };
}
