# Build and launch Pi GPUI on NixOS

## Build in the checkout

From the repository root, with Nix and `<nixpkgs>` available:

```sh
nix-shell --run 'cargo build --release --locked'
```

`shell.nix` supplies Rust, Cargo, and the Linux build libraries from nixpkgs. You don't need Rust or Cargo installed on the host. The first build downloads Cargo dependencies, including a Git dependency. The binary stays at `target/release/pi-gpui` and subsequent builds reuse `target/`. The shell uses the Rust version supplied by your nixpkgs, rather than installing the exact version from `rust-toolchain.toml` through rustup.

From a graphical session, run `./target/release/pi-gpui` outside the build shell to check that it launches. You still need a working Vulkan driver and a `pi` executable on your `PATH` (or selected in Pi GPUI).

## Add a launcher on `device1`

The Pi GPUI app-menu entry in `~/dotfiles/nix/device1/home.nix` runs `~/src/pi-gpui/target/release/pi-gpui` directly. If your checkout is elsewhere, update the entry's `exec` and `icon` paths.

Activate the launcher after building:

```sh
sudo nixos-rebuild switch --flake ~/dotfiles/nix#device1
```

After that, rerun the build command to update the app. No NixOS rebuild is needed unless you change the launcher. NixOS rollbacks don't roll back the executable in your checkout. If a nixpkgs update and garbage collection remove libraries used by an older local binary, rebuild it with the current shell.
