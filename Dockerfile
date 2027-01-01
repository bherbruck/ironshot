FROM rust:1.100.0-slim-trixie AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock LICENSE build.rs ./
COPY src/ src/
COPY examples/ examples/
COPY docs/ docs/
RUN cargo build --locked --release --features portable-math --bin ironshot \
    && install -s target/release/ironshot /build/ironshot-portable
RUN cargo build --locked --release --features gpu --bin ironshot && strip target/release/ironshot
RUN apt-get update && apt-get install -y --no-install-recommends python3
COPY container/licenses.py ./
RUN cargo metadata --locked --features gpu,portable-math --format-version 1 \
    --filter-platform "$(rustc -vV | sed -n 's/^host: //p')" | python3 licenses.py

FROM debian:trixie-slim
LABEL org.opencontainers.image.source="https://github.com/bherbruck/ironshot" \
      org.opencontainers.image.description="Ironshot 3D viewer and headless renderer" \
      org.opencontainers.image.licenses="MIT"
RUN apt-get update && apt-get install -y --no-install-recommends nginx libvulkan1 ffmpeg \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o 10001 -g 10001 /data \
    && install -d -m 700 -o 10001 -g 10001 /tmp/ironshot
COPY --from=build /build/target/release/ironshot /build/ironshot-portable /usr/local/bin/
COPY --from=build /build/licenses/ /usr/share/doc/ironshot/
COPY src/trace/openpbr/LTC-LICENSE.txt /usr/share/doc/ironshot/LTC-LICENSE.txt
COPY container/nginx.conf /etc/nginx/nginx.conf
COPY --chmod=755 container/entrypoint.sh /usr/local/bin/ironshot-entrypoint
COPY examples/showreel.json /usr/share/doc/ironshot/showreel.json
COPY examples/celadon.json /usr/share/doc/ironshot/celadon.json
COPY examples/coupling.glb /usr/share/doc/ironshot/coupling.glb
COPY examples/lens.glb examples/lens.py /usr/share/doc/ironshot/
COPY examples/patina.glb examples/patina.json examples/flux.glb examples/flux.json /usr/share/doc/ironshot/
COPY examples/bloodshot/ /usr/share/doc/ironshot/bloodshot/
COPY dist/ironshot.html /srv/ironshot/index.html
ENV XDG_RUNTIME_DIR=/tmp/ironshot
USER 10001:10001
WORKDIR /data
EXPOSE 8080
ENTRYPOINT ["ironshot-entrypoint"]
CMD ["serve"]
