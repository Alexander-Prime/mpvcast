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

      mpvcastBinary =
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
                ./build.rs
                ./src
                ./client
              ];
            };
            strictDeps = true;
            nativeBuildInputs = [ pkgs.buildPackages.esbuild ];
            # The suite runs natively with cargo test before every deploy.
            doCheck = false;
          };
        in
        craneLib.buildPackage (
          commonArgs
          // {
            # Built as its own derivation, so only a change to the
            # dependencies rebuilds them.
            cargoArtifacts = craneLib.buildDepsOnly commonArgs;
            meta.mainProgram = "mpvcast";
          }
        );

      # mpvcast runs whichever mpv it finds first on its PATH. Wrapping is a
      # separate step so that pairing it with a different mpv doesn't rebuild
      # the binary.
      mpvcastWith =
        pkgs: binary: mpv:
        pkgs.runCommand "mpvcast-${binary.version}"
          {
            nativeBuildInputs = [ pkgs.makeWrapper ];
            meta.mainProgram = "mpvcast";
          }
          ''
            makeWrapper ${pkgs.lib.getExe binary} $out/bin/mpvcast \
              --prefix PATH : ${pkgs.lib.makeBinPath [ mpv ]}
          '';
    in
    {
      packages = forAllSystems (pkgs: {
        default = mpvcastWith pkgs (mpvcastBinary pkgs) pkgs.mpv;
      });

      nixosConfigurations.quartz = nixpkgs.lib.nixosSystem {
        specialArgs.mpvcastWith = mpvcastWith nixpkgs.legacyPackages.aarch64-linux (
          mpvcastBinary nixpkgs.legacyPackages.x86_64-linux.pkgsCross.aarch64-multiplatform-musl
        );
        modules = [ ./nixos/quartz.nix ];
      };
    };
}
