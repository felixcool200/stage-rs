{ pkgs ? import <nixpkgs> {} }:

pkgs.mkShell {
  buildInputs = with pkgs; [
    rustc
    cargo
    clippy
    rustfmt
    rust-analyzer

    # Native dependencies for git2/libgit2
    pkg-config
    libgit2
    zlib

    # For clipboard support
    xclip
  ];
}
