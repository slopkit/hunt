# The hosted Hunt service (docs/hosted.md): the released `hunt` binary, a font
# for the PNG Run Overview, and `hunt serve` on port 80 over /data.
FROM debian:bookworm-slim

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates curl fonts-dejavu-core \
  && rm -rf /var/lib/apt/lists/*

# A released version, not this checkout: the binary is a cram bundle that runs
# without Nix. Bump it after a release (README: Releasing).
ARG HUNT_VERSION=0.7.0
ENV HOME=/opt/hunt-home
RUN curl -fsSL -o /usr/local/bin/hunt \
      "https://gitlab.techtailors.net/api/v4/projects/slopkit%2Fhunt/packages/generic/hunt/${HUNT_VERSION}/hunt-linux-amd64" \
  && chmod 0755 /usr/local/bin/hunt \
  # cram unpacks into $HOME on first start; do it here so the pod starts fast.
  && hunt --version \
  # Releases after 0.7.0 fetch the pages' assets into $HOME the first time; do
  # that here too, so the pod needs no network. 0.7.0 brings its own.
  && if hunt serve --help | grep -q -e --fetch-assets; then hunt serve --fetch-assets; fi

ENV HUNT_SERVER_LISTEN=0.0.0.0:80 \
    HUNT_SERVER_DATA=/data \
    HUNT_SERVER_FONT=/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf
EXPOSE 80
CMD ["hunt", "serve"]
