# A yt-dlp that stays running between videos, so each one skips yt-dlp's
# start-up, and a stand-in `yt-dlp` executable for mpv that forwards to it.
pkgs: yt-dlp: socket:
let
  python = pkgs.python3.withPackages (_: [ (pkgs.python3Packages.toPythonModule yt-dlp) ]);
  serverFiles = pkgs.lib.fileset.toSource {
    root = ./.;
    fileset = pkgs.lib.fileset.unions [
      ./server.py
      ./deno.js
    ];
  };
in
{
  server = "${python.interpreter} ${serverFiles}/server.py ${socket} ${pkgs.lib.getExe pkgs.deno}";

  client = pkgs.runCommand "yt-dlp-client" { } ''
    install -Dm755 ${
      pkgs.replaceVars ./client.py {
        python = pkgs.python3.interpreter;
        inherit socket;
        fallback = pkgs.lib.getExe yt-dlp;
      }
    } $out/bin/yt-dlp
  '';
}
