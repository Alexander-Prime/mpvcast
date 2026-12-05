{
  description = "mpvcast - HTTP server for remote mpv control";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
  };

  outputs =
    {
      self,
      nixpkgs,
      crane,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAllSystems (
        pkgs:
        let
          craneLib = crane.mkLib pkgs;
          commonArgs = {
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
            strictDeps = true;
            # The suite runs natively before every deploy, and running it again
            # under emulation for the board's build only costs time.
            doCheck = false;
          };
        in
        {
          default = craneLib.buildPackage (
            commonArgs
            // {
              # Built as its own derivation, so only a change to the
              # dependencies rebuilds them.
              cargoArtifacts = craneLib.buildDepsOnly commonArgs;

              nativeBuildInputs = [ pkgs.makeWrapper ];
              postInstall = ''
                wrapProgram $out/bin/mpvcast --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.mpv ]}
              '';

              meta.mainProgram = "mpvcast";
            }
          );
        }
      );

      nixosConfigurations.quartz = nixpkgs.lib.nixosSystem {
        specialArgs.mpvcast = self.packages.aarch64-linux.default;
        modules = [ ./nixos/quartz.nix ];
      };
    };
}
