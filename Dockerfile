FROM ubuntu:24.04
ARG TARGETARCH
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3t64 git && rm -rf /var/lib/apt/lists/*
COPY --chmod=0755 images/$TARGETARCH/twinfork /usr/local/bin/twinfork
RUN twinfork --version && mkdir -p /project && chown ubuntu:ubuntu /project
WORKDIR /project
USER ubuntu
ENTRYPOINT ["twinfork"]
CMD ["--help"]
