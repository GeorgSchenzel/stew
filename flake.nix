{
  description = "stew — stews of repo clones in a box";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "aarch64-darwin"
        "x86_64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      # where the hub runs: hc ships linux builds only
      hubSystems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
    in
    {
      packages = forAll (pkgs: rec {
        # the hub's daemon and the CLI, on the host and in boxes (a bento tool)
        stew = pkgs.callPackage ./nix/package.nix { };
        default = stew;
      } // nixpkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
        # the agent runtime (the hub's core, `stew-hc.service`, and every box's)
        herdr-core = pkgs.callPackage ./nix/herdr-core.nix { };
      });

      # `services.stew` (nix/home-manager.nix): the hub on linux (hc's release builds)
      homeManagerModules.stew = import ./nix/home-manager.nix self hubSystems;
      homeManagerModules.default = self.homeManagerModules.stew;

      checks = nixpkgs.lib.genAttrs hubSystems (system: {
        stew = self.packages.${system}.stew;
      });

      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            clippy
            rustfmt
            git
            just
          ]
          # hc, for the runtime's tests
          ++ lib.optional stdenv.hostPlatform.isLinux (pkgs.callPackage ./nix/herdr-core.nix { });
        };
      });
    };
}
