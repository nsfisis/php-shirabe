{
  description = "Port of Composer, the dependency manager for PHP, written in Rust";

  inputs = {
    self.submodules = true;

    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

    systems.url = "github:nix-systems/default";

    flake-utils = {
      url = "github:numtide/flake-utils";
      inputs.systems.follows = "systems";
    };

    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
      rust-overlay,
      ...
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
        };
        rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;

        php = pkgs.php85;

        composerVersion =
          let
            versionLines = builtins.filter (match: match != null) (
              map (line: builtins.match " *public const VERSION = '(.*)';" line) (
                pkgs.lib.splitString "\n" (builtins.readFile ./composer/src/Composer/Composer.php)
              )
            );
          in
          builtins.head (builtins.head versionLines);

        composerRuntime = pkgs.stdenvNoCC.mkDerivation {
          pname = "composer-runtime";
          version = composerVersion;
          src = ./composer;
          nativeBuildInputs = [
            php
            php.packages.composer
          ];
          dontPatchShebangs = true;
          buildPhase = ''
            runHook preBuild
            export COMPOSER_HOME="$TMPDIR/composer-home"
            export COMPOSER_CACHE_DIR="$TMPDIR/composer-cache"
            export COMPOSER_ROOT_VERSION="${composerVersion}"
            composer install --no-dev --no-interaction --no-progress
            runHook postBuild
          '';
          installPhase = ''
            runHook preInstall
            cp -r . "$out"
            runHook postInstall
          '';

          outputHashMode = "recursive";
          outputHashAlgo = "sha256";
          outputHash = "sha256-itcm8uf0+bjFV6vpVLRq9bIdQxyXe9CI1rjITRlLBEM=";
        };

        commitHash = self.rev or (pkgs.lib.removeSuffix "-dirty" self.dirtyRev);
        commitTime = self.lastModified;
        commitDate = self.lastModifiedDate;

        rustPlatform = pkgs.makeRustPlatform {
          cargo = rustToolchain;
          rustc = rustToolchain;
        };

        shirabe = rustPlatform.buildRustPackage {
          pname = "shirabe";
          version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;

          src = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./crates
            ];
          };
          cargoLock = {
            lockFile = ./Cargo.lock;
            outputHashes = {
              "bstr-1.13.1" = "sha256-QLWi71rGwHD2HnM4xoHptUy18o4n2acDcX1II8xmxcw=";
            };
          };

          # Build the C libraries bundled with the crates (aws-lc, zstd) instead of
          # linking to the ones in nixpkgs.
          dontCargoUseSystemLibs = true;

          postPatch = ''
            cp -r ${composerRuntime} composer
            chmod -R u+w composer
          '';

          env = {
            SHIRABE_COMMIT_HASH = commitHash;
            SHIRABE_RELEASE_DATE =
              let
                field = start: builtins.substring start 2 commitDate;
              in
              "${builtins.substring 0 4 commitDate}-${field 4}-${field 6} ${field 8}:${field 10}:${field 12}";
            SHIRABE_COMMIT_TIME = toString commitTime;
          };

          doCheck = false;

          meta = {
            description = "Rust port of Composer, the dependency manager for PHP";
            homepage = "https://github.com/nsfisis/php-shirabe";
            license = pkgs.lib.licenses.mit;
            mainProgram = "shirabe";
          };
        };
      in
      {
        packages = {
          inherit shirabe;
          default = shirabe;
        };

        devShells.default = pkgs.mkShell {
          packages = [
            rustToolchain
            php
            php.packages.composer
            pkgs.just
            pkgs.treefmt
            pkgs.mago
            pkgs.nixfmt
            pkgs.hyperfine
            pkgs.cargo-about
            pkgs.cargo-nextest

            # The following softwares are used for testing:

            # VCSs
            pkgs.git
            # VCSs (optional)
            #   Neither Composer's test suite nor Shirabe's uses a real binary
            #   for these commands: all tests for them mock a process executor.
            #   They only slow the tests down.
            #   Please uncomment to run those code paths by hand.
            # pkgs.fossil
            # pkgs.mercurial
            # pkgs.subversion

            # Archivers
            pkgs.bzip2
            pkgs.gnutar
            pkgs.gzip
            pkgs.p7zip
            pkgs.unzip
            pkgs.xz
            pkgs.zip
          ];
        };
      }
    );
}
