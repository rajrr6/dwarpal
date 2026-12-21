# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
#
# Build:  docker build -t dwarpal .
# Run:    docker run --rm -p 8080:8080 -v $PWD/examples/gateway.toml:/etc/dwarpal/gateway.toml dwarpal

FROM rust:1-slim-bookworm AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake g++ make \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked && strip target/release/dwarpal

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 dwarpal
COPY --from=build /src/target/release/dwarpal /usr/local/bin/dwarpal
COPY LICENSE NOTICE /usr/share/doc/dwarpal/
USER dwarpal
EXPOSE 8080
ENTRYPOINT ["dwarpal"]
CMD ["run", "--config", "/etc/dwarpal/gateway.toml"]
