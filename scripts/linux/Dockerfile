FROM rust:trixie AS builder
ARG TARGETARCH
RUN test "$(dpkg --print-architecture)" = "$TARGETARCH" && \
    apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        cmake pkg-config libfontconfig-dev libfreetype-dev libxcb1-dev libxkbcommon-x11-dev \
        libwayland-dev libx11-dev zlib1g-dev desktop-file-utils dpkg-dev rpm nix-bin

ARG FORMAT=all
# BuildKit isolates the build. Nix cannot create a nested sandbox here.
RUN if [ "$FORMAT" = all ] || [ "$FORMAT" = nix ]; then \
        mkdir -p /etc/nix && printf 'build-users-group =\nsandbox = false\n' > /etc/nix/nix.conf && \
        nix-store --init && nix-channel --add https://channels.nixos.org/nixos-unstable nixpkgs && \
        nix-channel --update nixpkgs; \
    fi

WORKDIR /work
COPY Cargo.toml Cargo.lock build.rs LICENSE ./
COPY assets/ assets/
COPY src/ src/
COPY scripts/ scripts/
ARG EG_RELEASE_VERSION
RUN ./scripts/build-linux.sh "$FORMAT"

FROM scratch
COPY --from=builder /work/target/dist/ /
