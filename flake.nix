{
  description = "Vesper browser dev shell";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
    in {
      devShells.${system}.default = pkgs.mkShell {
        packages = with pkgs; [
          rustc
          cargo
          rustfmt
          clippy
          pkg-config
          glib
          dbus
          gtk3
          nss
          nspr
          alsa-lib
          libxkbcommon
          wayland
          xorg.libX11
          xorg.libXcomposite
          xorg.libXdamage
          xorg.libXext
          xorg.libXfixes
          xorg.libXrandr
          xorg.libxcb
          mesa
          libva
        ];
        # libcef.so references symbols (IPP, glib, dbus) that the Nix
        # linker cannot resolve at build time; they resolve at runtime.
        RUSTFLAGS = "-C link-arg=-Wl,--allow-shlib-undefined";
        LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (with pkgs; [
          glib
          dbus
          gtk3
          nss
          nspr
          alsa-lib
          libxkbcommon
          wayland
          mesa
          libva
        ]);
      };
    };
}
