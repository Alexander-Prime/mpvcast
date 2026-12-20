# yt-dlp ahead of nixpkgs, with its cache of YouTube's preprocessed player
# script switched on and some per-video work trimmed.
pkgs:
let
  yt-dlp-ejs = pkgs.python3Packages.buildPythonPackage rec {
    pname = "yt_dlp_ejs";
    version = "0.9.0";
    format = "wheel";
    # The wheel ships the bundled solver scripts, which the source needs a
    # pnpm build to produce.
    src = pkgs.fetchPypi {
      inherit pname version format;
      dist = "py3";
      python = "py3";
      hash = "sha256-JmRePG74z5/h7Nmfu8VsTiVx7gDQ5AW/BCuM7u1VZZs=";
    };
  };
in
pkgs.yt-dlp.overridePythonAttrs (old: rec {
  version = "2026.12.12";
  src = pkgs.fetchFromGitHub {
    owner = "yt-dlp";
    repo = "yt-dlp";
    tag = version;
    hash = "sha256-5cO2Eoym8PiAx0fk77C59Yrlk2+YcVaSwNdH7OT4Vzg=";
  };
  dependencies = map (
    dependency: if dependency.pname or null == "yt-dlp-ejs" then yt-dlp-ejs else dependency
  ) old.dependencies;
  patches = old.patches or [ ] ++ [
    # Saves rendering tables nothing will print, four times per video.
    ./patches/yt-dlp-unprinted-tables.patch
    # Saves choosing extractors again for each video the yt-dlp service runs.
    ./patches/yt-dlp-extractor-selection.patch
    # Saves building a caption URL for every language YouTube can translate
    # automatic captions into, unless the run writes or lists subtitles.
    # About 20 seconds of CPU on the board for a video with captions.
    ./patches/yt-dlp-untranslated-captions.patch
  ];
  # Upstream leaves the cache off because nothing removes old players; the
  # board's tmpfiles rule does.
  postPatch = old.postPatch + ''
    substituteInPlace yt_dlp/extractor/youtube/jsc/_builtin/ejs.py \
      --replace-fail "_ENABLE_PREPROCESSED_PLAYER_CACHE = False" "_ENABLE_PREPROCESSED_PLAYER_CACHE = True"
  '';
})
