# herdr-core (hc), the agent runtime: the release build. Linux builds are static-pie, nothing
# to patch. The macOS build is signed (Developer ID) and comes as `Herdr Core.app` too: hc
# runs its core from a complete signed bundle only, so the bundle is installed untouched and
# `bin/` points into it. Hashes from releases.herdr.dev/core/<version>/manifest.json.
{
  lib,
  stdenvNoCC,
  fetchurl,
}:
let
  version = "0.1.21";
  assets = {
    x86_64-linux = {
      os = "linux";
      cpu = "x86_64";
      hash = "sha256-eEJHVcEKQN3jigvbVcIKwZcG6a4F7Wj8Ks8fz/DZQcE=";
    };
    aarch64-linux = {
      os = "linux";
      cpu = "aarch64";
      hash = "sha256-6ESiv6tIoiYJdnnQdryDBC/lf8zvU4fvgC5bJOeLUpo=";
    };
    aarch64-darwin = {
      os = "macos";
      cpu = "aarch64";
      hash = "sha256-GrON2ScPY6j3lNbWDocC6w0chacr2oXXNeXupD8F/+0=";
    };
  };
  asset =
    assets.${stdenvNoCC.hostPlatform.system}
      or (throw "herdr-core: no release build for ${stdenvNoCC.hostPlatform.system}");
in
stdenvNoCC.mkDerivation {
  pname = "herdr-core";
  inherit version;
  src = fetchurl {
    url = "https://releases.herdr.dev/core/${version}/herdr-core-${asset.os}-${asset.cpu}.tar.gz";
    inherit (asset) hash;
  };
  sourceRoot = ".";
  dontConfigure = true;
  dontBuild = true;
  dontFixup = true;
  installPhase = ''
    runHook preInstall
    ${
      if stdenvNoCC.hostPlatform.isDarwin then
        ''
          mkdir -p $out/Applications $out/bin
          cp -R "Herdr Core.app" $out/Applications/
          ln -s "$out/Applications/Herdr Core.app/Contents/MacOS/herdr-core" $out/bin/herdr-core
        ''
      else
        ''
          install -Dm 0755 herdr-core $out/bin/herdr-core
        ''
    }
    ln -s herdr-core $out/bin/hc
    install -Dm 0644 LICENSE THIRD-PARTY-NOTICES -t $out/share/doc/herdr-core/
    runHook postInstall
  '';
  meta = {
    description = "herdr-core (hc): programs and coding agents in terminals that stay alive";
    mainProgram = "hc";
    platforms = builtins.attrNames assets;
  };
}
