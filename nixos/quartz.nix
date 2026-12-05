{
  config,
  lib,
  pkgs,
  modulesPath,
  mpvcastWith,
  ...
}:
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
  services.cage = {
    enable = true;
    user = "mpvcast";
    extraArguments = [ "-s" ];
    restartIfChanged = true;
    # The single-core Mali-G52 can't keep up with mpv's default shader
    # passes, even at 360p.
    environment.MPV_HOME = "${pkgs.writeTextDir "mpv.conf" "profile=fast\n"}";
    program = lib.getExe (mpvcastWith (import ./v4l2request.nix pkgs));
  };
  # Bring the player back if mpv crashes or is quit at the board, but give up
  # and leave the console be if it keeps failing.
  systemd.services.cage-tty1 = {
    serviceConfig.Restart = "always";
    unitConfig = {
      StartLimitIntervalSec = 120;
      StartLimitBurst = 5;
    };
  };

  # cage owns tty1. NixOS has getty.target want autovt@tty1 unless a display
  # manager is enabled, and every switch starts getty.target, which would
  # stop cage through its conflict with the getty.
  systemd.targets.getty.wants = lib.mkForce [ ];

  services.pipewire = {
    enable = true;
    pulse.enable = true;
  };

  system.stateVersion = "27.05";
}
