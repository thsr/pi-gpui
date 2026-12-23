# Build and launch Pi GPUI on NixOS

## Build in the checkout

`shell.nix` supplies Rust, Cargo, and the Linux build libraries from nixpkgs. The shell uses the Rust version supplied by your nixpkgs, rather than installing the exact version from `rust-toolchain.toml` through rustup.

From the repository root, with Nix and `<nixpkgs>` available:

```sh
nix-shell --run 'cargo build --release --locked'
```

The binary goes to `target/release/pi-gpui` and subsequent builds reuse `target/`.

## Run

From a graphical session, run `./target/release/pi-gpui` outside the build shell to check that it launches. You still need a working Vulkan driver and a `pi` executable on your `PATH` (or selected in Pi GPUI).

## Add a launcher on `device1`

Rerun the build command to update the app. No NixOS rebuild is needed unless you change the launcher. NixOS rollbacks don't roll back the executable in your checkout. If a nixpkgs update and garbage collection remove libraries used by an older local binary, rebuild it with the current shell.
