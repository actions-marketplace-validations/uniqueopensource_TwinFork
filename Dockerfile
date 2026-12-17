# The catalog builds from source. The release uses the matching signed executable.
ARG DISTRIBUTION=source
FROM rust:1-bookworm AS source
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
RUN cargo build --release --locked -p twinforkcli && cp target/release/twinfork /twinfork

FROM scratch AS release
ARG TARGETARCH
COPY images/$TARGETARCH/twinfork /twinfork

FROM ${DISTRIBUTION} AS executable
FROM ubuntu:24.04
LABEL org.opencontainers.image.source="https://github.com/uniqueopensource/TwinFork" \
      org.opencontainers.image.licenses="MIT" \
      io.modelcontextprotocol.server.name="io.github.uniqueopensource/twinfork"
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3t64 git && rm -rf /var/lib/apt/lists/*
COPY --from=executable --chmod=0755 /twinfork /usr/local/bin/twinfork
WORKDIR /project
COPY --chown=ubuntu:ubuntu examples/shop/ ./
RUN chown ubuntu:ubuntu /project
USER ubuntu
RUN twinfork --version && twinfork init && twinfork up --offline
ENTRYPOINT ["twinfork"]
CMD ["mcp"]
