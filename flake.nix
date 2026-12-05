{
  description = "mpvcast - HTTP server for remote mpv control";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAllSystems (pkgs: {
        default = pkgs.rustPlatform.buildRustPackage {
          pname = "mpvcast";
          version = "0.1.0";

          src = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./src
              ./assets
            ];
          };
          cargoLock.lockFile = ./Cargo.lock;
          # The suite runs natively before every deploy, and running it again
          # under emulation for the board's build only costs time.
          doCheck = false;

          nativeBuildInputs = [ pkgs.makeWrapper ];
          postInstall = ''
            wrapProgram $out/bin/mpvcast --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.mpv ]}
          '';

          meta.mainProgram = "mpvcast";
        };
      });

      nixosConfigurations.quartz = nixpkgs.lib.nixosSystem {
        specialArgs.mpvcast = self.packages.aarch64-linux.default;
        modules = [ ./nixos/quartz.nix ];
      };
    };
}
