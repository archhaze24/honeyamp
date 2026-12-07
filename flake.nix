{
  description = "honeyamp, an album-centric, keyboard-first music player";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      linux = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forSystems =
        systems: f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forSystems linux (pkgs: rec {
        honeyamp = pkgs.callPackage ./package.nix { };
        default = honeyamp;
      });

      apps = forSystems linux (pkgs: {
        default = {
          type = "app";
          program = nixpkgs.lib.getExe self.packages.${pkgs.stdenv.hostPlatform.system}.default;
          meta.description = "Start honeyamp";
        };
      });

      # On macOS the shell has the toolchain and the test encoders; build the app with
      # packaging/macos/bundle.sh.
      devShells = forSystems (linux ++ [ "aarch64-darwin" ]) (pkgs: {
        default = import ./shell.nix { inherit pkgs; };
      });

      overlays.default = final: _prev: { honeyamp = final.callPackage ./package.nix { }; };
    };
}
