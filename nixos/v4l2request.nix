# mpv with hardware decoding through the kernel's V4L2 request API, which
# the RK3566's Hantro decoder uses. FFmpeg and mpv both need out-of-tree
# patches for it; these are the ones Gentoo maintains for its "soc" USE flag.
pkgs:
let
  ffmpeg = pkgs.ffmpeg_8.overrideAttrs (old: {
    patches = old.patches ++ [
      (pkgs.fetchurl {
        url = "https://dev.gentoo.org/~chewi/distfiles/ffmpeg-soc-8.1.patch";
        hash = "sha256-E5D4do7FnfOMfFThc8pk0P/WNDqFQKxo1QA/2ldgC5g=";
      })
    ];
    configureFlags = old.configureFlags ++ [
      "--enable-libudev"
      "--enable-sand"
      "--enable-v4l2-request"
    ];
    buildInputs = old.buildInputs ++ [ pkgs.udev ];
  });

  mpv-unwrapped = (pkgs.mpv-unwrapped.override { inherit ffmpeg; }).overrideAttrs (old: {
    patches = old.patches or [ ] ++ [ ./patches/mpv-v4l2request.patch ];
    mesonFlags = old.mesonFlags ++ [ "-Dv4l2request=enabled" ];
  });
in
pkgs.mpv.override { inherit mpv-unwrapped; }
