FROM docker.io/library/rust:1.100-slim-trixie AS build
WORKDIR /app
COPY . .
RUN cargo build --release --locked

FROM docker.io/library/debian:trixie-slim
# The HTTPS client uses the system's list of certificate authorities.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 canary \
    && install -d -o canary -g canary -m 700 /data
COPY --from=build /app/target/release/canary-lite /usr/local/bin/canary-lite
USER canary
ENV DATABASE_PATH=/data/canary.db BIND_ADDRESS=0.0.0.0:8080
VOLUME /data
EXPOSE 8080
ENTRYPOINT ["canary-lite"]
CMD ["serve"]
