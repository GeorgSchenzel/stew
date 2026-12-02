# stew: the hub's daemon and the CLI, one binary on the host and in a box (a bento tool).
{
  lib,
  rustPlatform,
  makeWrapper,
  gitMinimal,
}:
rustPlatform.buildRustPackage {
  pname = "stew";
  version = (builtins.fromTOML (builtins.readFile ../Cargo.toml)).workspace.package.version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../crates
      ../skills
      ../agents
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  # integration tests shell out to git; `just test` runs them
  doCheck = false;

  nativeBuildInputs = [ makeWrapper ];

  # the hub runs git itself (mirror, ls-remote); --suffix lets a git on PATH win
  postInstall = ''
    mkdir -p $out/share/stew
    # the skills (stew's and hc's stub), for `hostSkills`
    cp -r ${../skills} $out/share/stew/skills
    # the agents' global instructions, for `hostInstructions`
    cp ${../agents/AGENTS.md} $out/share/stew/AGENTS.md
    wrapProgram $out/bin/stew \
      --suffix PATH : ${lib.makeBinPath [ gitMinimal ]}
  '';

  meta = {
    description = "Stews: pieces of work as notes branches, placed in a box or on the host";
    mainProgram = "stew";
    platforms = lib.platforms.unix;
  };
}
