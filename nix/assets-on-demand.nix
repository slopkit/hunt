# The release form of `hunt`: without bin/assets, which `hunt serve` fetches the
# first time it starts (docs/adr/2027-01-01-assets-on-demand-adr.md).
#
#   release = callPackage ./nix/assets-on-demand.nix { hunt = <the normal build>; };
#
# `release.bundle` is the directory with the one file that CI publishes next to
# the release, hunt-assets-<sha256>.tar.gz. The bundler reads the built binary, so
# the binary cannot be compiled with the bundle's hash. It carries 64 zeros where
# the hash goes (crates/hunt-server/src/assets.rs), and this writes the hash over them.
{
  runCommand,
  hunt,
}:
let
  # The same bytes for the same files: sorted, no times, owners or modes of a
  # machine, no name or time in the gzip header.
  bundle = runCommand "hunt-assets-bundle-${hunt.version}" { } ''
    tar --create --format=ustar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
      --mode=u=rw,go=r --directory=${hunt}/bin/assets --transform='s|^\./||' \
      --files-from=<(cd ${hunt}/bin/assets && find . -type f | LC_ALL=C sort) \
      | gzip -9 --no-name > bundle.tar.gz
    mkdir $out
    mv bundle.tar.gz "$out/hunt-assets-$(sha256sum bundle.tar.gz | cut -d' ' -f1).tar.gz"
  '';

  release =
    runCommand hunt.name
      {
        inherit (hunt) pname version;
        passthru = {
          inherit bundle;
        };
        meta = removeAttrs hunt.meta [ "outputsToInstall" ];
      }
      ''
        export LC_ALL=C
        cp -r ${hunt} $out
        chmod -R u+w $out
        rm -r $out/bin/assets

        label=hunt-asset-bundle-sha256:
        file=$(echo ${bundle}/hunt-assets-*.tar.gz)
        hash=$(sha256sum "$file" | cut -d' ' -f1)
        count() { grep -ao "$label$1" $out/bin/hunt | wc -l; }
        if [ "$(count '0\{64\}')" != 1 ]; then
          echo "bin/hunt has $(count '0\{64\}') places for the hash of its assets, want 1" >&2
          exit 1
        fi
        sed -i "s|''${label}0\{64\}|$label$hash|" $out/bin/hunt
        [ "$(count "$hash")" = 1 ]
      '';
in
release
