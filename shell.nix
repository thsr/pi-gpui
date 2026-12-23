# Build Pi GPUI into the checkout with Cargo and Nix-provided Linux libraries.
{ pkgs ? import <nixpkgs> {} }:

pkgs.mkShell {
  nativeBuildInputs = with pkgs; [ cargo rustc clang cmake git pkg-config ];
  buildInputs = with pkgs; [
    alsa-lib
    fontconfig
    freetype
    libx11
    libxcb
    libxkbcommon
    openssl
    vulkan-loader
    wayland
    zstd
  ];

  # GPUI loads these libraries at runtime, including when started outside nix-shell.
  NIX_LDFLAGS = "-rpath ${pkgs.lib.makeLibraryPath (with pkgs; [ libxkbcommon vulkan-loader wayland ])}";
}
