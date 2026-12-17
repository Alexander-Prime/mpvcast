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

      crate = pkgs: rec {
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
        };
        binary = craneLib.buildPackage (
          commonArgs
          // {
            # Built as its own derivation, so only a change to the
            # dependencies rebuilds them.
            cargoArtifacts = craneLib.buildDepsOnly (commonArgs // { doCheck = false; });
            # The tests run in the flake's checks.
            doCheck = false;
            meta.mainProgram = "mpvcast";
          }
        );
        tests = craneLib.cargoTest (
          commonArgs
          // {
            cargoArtifacts = craneLib.buildDepsOnly commonArgs;
            nativeBuildInputs = commonArgs.nativeBuildInputs ++ [
              pkgs.mpv
              pkgs.firefox
              pkgs.geckodriver
            ];
            # Firefox keeps its profile under HOME.
            preBuild = "export HOME=$TMPDIR";
          }
        );
      };

      # mpvcast runs whichever mpv and yt-dlp it finds first on its PATH.
      # Wrapping is a separate step so that pairing it with a different mpv or
      # yt-dlp doesn't rebuild the binary.
      mpvcastWith =
        pkgs: binary: mpv: yt-dlp:
        pkgs.runCommand "mpvcast-${binary.version}"
          {
            nativeBuildInputs = [ pkgs.makeWrapper ];
            meta.mainProgram = "mpvcast";
          }
          ''
            makeWrapper ${pkgs.lib.getExe binary} $out/bin/mpvcast \
              --prefix PATH : ${pkgs.lib.makeBinPath [ mpv yt-dlp ]}
          '';
    in
    {
      packages = forAllSystems (pkgs: {
        default = mpvcastWith pkgs (crate pkgs).binary pkgs.mpv pkgs.yt-dlp;
      });

      checks = forAllSystems (pkgs: {
        mpvcast = (crate pkgs).tests;
        resident-yt-dlp = pkgs.runCommand "resident-yt-dlp-tests" { nativeBuildInputs = [ pkgs.deno ]; } ''
          # deno keeps its caches under HOME.
          export HOME=$TMPDIR
          ${pkgs.python3.interpreter} ${./nixos/resident-yt-dlp}/test.py
          touch $out
        '';
      });

      nixosConfigurations.quartz = nixpkgs.lib.nixosSystem {
        specialArgs.mpvcastWith = mpvcastWith nixpkgs.legacyPackages.aarch64-linux (
          (crate nixpkgs.legacyPackages.x86_64-linux.pkgsCross.aarch64-multiplatform-musl).binary
        );
        modules = [ ./nixos/quartz.nix ];
      };
    };
}
