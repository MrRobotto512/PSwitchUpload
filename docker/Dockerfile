# Build environment for ps5upload-nx: devkitPro's Switch SDK plus nightly Rust with its source
# (std is built for the Switch from source: there is no prebuilt one).
# Both are pinned: tools/patch_*.py edit exact versions of the Rust library and its crates.
FROM devkitpro/devkita64@sha256:1fc388c3a0d34bd2045a6dadcb1020e069d5f876a187fd705de14b4440c00282
ARG RUST_CHANNEL=nightly-2026-12-27
ENV RUSTUP_HOME=/opt/rust/rustup CARGO_HOME=/opt/rust/cargo
ENV PATH=/opt/rust/cargo/bin:/opt/devkitpro/devkitA64/bin:/opt/devkitpro/tools/bin:$PATH
RUN curl -fsSL https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init -o /tmp/rustup-init \
 && curl -fsSL https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init.sha256 | sed 's|[^ ]*$|/tmp/rustup-init|' | sha256sum -c - \
 && chmod +x /tmp/rustup-init \
 && /tmp/rustup-init -y --profile minimal --default-toolchain "$RUST_CHANNEL" --component rust-src \
 && rm /tmp/rustup-init && rustc -V
WORKDIR /work
