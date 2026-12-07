# honeyamp for Nix, in the style of nixpkgs: `pkgs.callPackage ./package.nix { }`.
# default.nix, shell.nix and flake.nix build on this file. It needs a nixpkgs with Rust 1.92
# or newer (NixOS 26.05 or nixos-unstable).
{
  lib,
  rustPlatform,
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
      ./crates
      ./assets
      ./packaging/linux
    ];
  };

  cargoLock.lockFile = ./Cargo.lock;

  cargoBuildFlags = [
    "--package"
    "honeyamp"
  ];

  nativeBuildInputs = [
    pkg-config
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
    install -Dm644 packaging/linux/io.github.archhaze24.honeyamp.desktop \
      -t $out/share/applications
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
