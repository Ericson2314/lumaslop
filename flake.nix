{
  description = "Lumatone MIDI tools and RP2040 bridge firmware";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, rust-overlay, ... }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };
      # Stable Rust, plus the RP2040's Cortex-M0+ target for the firmware.
      rust = pkgs.rust-bin.stable.latest.default.override {
        targets = [ "thumbv6m-none-eabi" ];
      };
    in {
      devShells.${system}.default = pkgs.mkShell {
        packages = [
          rust
          # ELF -> UF2 for drag-and-drop flashing via BOOTSEL.
          pkgs.elf2uf2-rs
          # Flashing and RTT logs through the debugprobe Pico.
          pkgs.probe-rs-tools
          # midir's ALSA backend, for the host runner's unprivileged mode.
          pkgs.pkg-config
          pkgs.alsa-lib
          # For the Python scripts.
          (pkgs.python3.withPackages (p: [ p.python-rtmidi ]))
        ];
      };
    };
}
