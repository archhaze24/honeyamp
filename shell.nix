# A shell for working on honeyamp: `nix-shell`, then `cargo run -p honeyamp`.
{
  pkgs ? import <nixpkgs> { },
}:

let
  inherit (pkgs) lib stdenv;
  honeyamp = pkgs.callPackage ./package.nix { };
in
pkgs.mkShell {
  inputsFrom = lib.optionals stdenv.hostPlatform.isLinux [ honeyamp ];

  packages = with pkgs; [
    cargo
    rustc
    rustfmt
    clippy
    rust-analyzer
    cargo-nextest
    cmake
    pkg-config
    # The reference encoders of the audio tests.
    flac
    opus-tools
    lame
  ];

  # The Vulkan loader and the Wayland client library are loaded at run time.
  env = lib.optionalAttrs stdenv.hostPlatform.isLinux {
    LD_LIBRARY_PATH = lib.makeLibraryPath honeyamp.runtimeLibraries;
  };
}
