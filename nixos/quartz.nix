{
  config,
  lib,
  pkgs,
  modulesPath,
  mpvcastWith,
  ...
}:
let
  mpvConfig = pkgs.writeTextDir "mpv.conf" ''
    profile=fast
    vo=gpu
    gpu-context=drm
    drm-device=/dev/dri/by-path/platform-display-subsystem-card
    gpu-hwdec-interop=v4l2request-overlay
    # The primary plane is RGB-only, so decoded NV12 frames go on the overlay.
    drm-draw-plane=primary
    drm-drmprime-video-plane=overlay
    audio-device=alsa/plughw:CARD=HDMI
  '';
  residentYtDlp = import ./resident-yt-dlp pkgs (import ./yt-dlp.nix pkgs) "/run/resident-yt-dlp/socket";
  mpv = (import ./v4l2request.nix pkgs).override { yt-dlp = residentYtDlp.client; };
in
{
  imports = [ "${modulesPath}/installer/sd-card/sd-image.nix" ];

  nixpkgs.hostPlatform = "aarch64-linux";
  nixpkgs.config.allowUnfreePredicate = pkg: lib.getName pkg == "rkbin";

  boot.loader.grub.enable = false;
  boot.loader.generic-extlinux-compatible.enable = true;
  boot.kernelParams = [
    "console=ttyS2,1500000n8"
    "console=tty0"
  ];
  hardware.deviceTree.name = "rockchip/rk3566-quartz64-b.dtb";
  hardware.enableRedistributableFirmware = true;

  sdImage = {
    # u-boot-rockchip.bin starts at sector 64 and places u-boot.itb at 8 MiB,
    # so the first partition has to start beyond the end of it.
    firmwarePartitionOffset = 16;
    compressImage = false;
    populateFirmwareCommands = "";
    populateRootCommands = ''
      mkdir -p ./files/boot
      ${config.boot.loader.generic-extlinux-compatible.populateCmd} -c ${config.system.build.toplevel} -d ./files/boot
    '';
    postBuildCommands = ''
      dd if=${pkgs.ubootQuartz64B}/u-boot-rockchip.bin of=$img seek=64 conv=notrunc,fsync
    '';
  };

  networking.hostName = "quartz";
  networking.networkmanager.enable = true;
  networking.firewall.allowedTCPPorts = [ 4590 ];

  services.openssh = {
    enable = true;
    settings.PasswordAuthentication = false;
    settings.PermitRootLogin = "prohibit-password";
  };
  users.users.root.hashedPassword = "$y$j9T$..1x/Al3kVi8Rd4FozHZw.$1lbIrjLSTQErfhqJcHne0aYE9HtSPhURWUQC/2kB6Y4";
  users.users.root.openssh.authorizedKeys.keys = [
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIL2L1QKkD+N5GbREeo8jVyOvjxnDkw1hSzRsz7SjqxZY alex@daito"
  ];

  users.users.mpvcast = {
    isNormalUser = true;
    extraGroups = [
      "audio"
      "video"
    ];
  };
  hardware.graphics.enable = true;
  security.pam.services.mpvcast.startSession = true;

  systemd.services.mpvcast = {
    wantedBy = [ "multi-user.target" ];
    after = [
      "systemd-user-sessions.service"
      "systemd-logind.service"
    ];
    conflicts = [ "getty@tty1.service" ];
    environment.MPV_HOME = "${mpvConfig}";
    serviceConfig = {
      ExecStart = lib.getExe (mpvcastWith mpv residentYtDlp.client);
      User = "mpvcast";
      PAMName = "mpvcast";
      TTYPath = "/dev/tty1";
      TTYReset = true;
      TTYVHangup = true;
      TTYVTDisallocate = true;
      StandardInput = "tty-fail";
      StandardOutput = "journal";
      StandardError = "journal";
      UtmpIdentifier = "%n";
      UtmpMode = "user";
      # Bring the player back if mpv crashes or is quit at the board, but give
      # up and leave the console be if it keeps failing.
      Restart = "always";
    };
    unitConfig = {
      StartLimitIntervalSec = 120;
      StartLimitBurst = 5;
    };
  };

  systemd.services.resident-yt-dlp = {
    wantedBy = [ "multi-user.target" ];
    before = [ "mpvcast.service" ];
    # The yt-dlp package's own wrapper puts ffmpeg on its PATH.
    path = [ pkgs.ffmpeg-headless ];
    serviceConfig = {
      ExecStart = residentYtDlp.server;
      User = "mpvcast";
      RuntimeDirectory = "resident-yt-dlp";
      Restart = "always";
    };
  };

  # yt-dlp caches about 4 MB per YouTube player version and keeps them all.
  systemd.tmpfiles.rules = [ "e /home/mpvcast/.cache/yt-dlp/challenge-solver - - - 14d" ];

  # mpvcast owns tty1. NixOS has getty.target want autovt@tty1 unless a
  # display manager is enabled, and every switch starts getty.target, which
  # would stop mpvcast through its conflict with the getty.
  systemd.targets.getty.wants = lib.mkForce [ ];

  system.stateVersion = "27.05";
}
