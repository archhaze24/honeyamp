# Builds honeyamp with the nixpkgs of your channel: `nix-build`, then `./result/bin/honeyamp`.
# Install it with `nix-env -if .`, or add `pkgs.callPackage ./package.nix { }` to your system.
{
  pkgs ? import <nixpkgs> { },
}:

pkgs.callPackage ./package.nix { }
