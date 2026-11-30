FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    pipewire pipewire-bin wireplumber pipewire-pulse pulseaudio-utils dbus \
    libpipewire-0.3-dev libclang-dev pkg-config build-essential cmake curl \
    ca-certificates python3 && rm -rf /var/lib/apt/lists/*
USER ubuntu
ENV PATH=/home/ubuntu/.cargo/bin:$PATH CARGO_TARGET_DIR=/tmp/target XDG_RUNTIME_DIR=/tmp/pw-runtime
RUN curl -fsS https://sh.rustup.rs -o /tmp/rustup.sh && \
    sh /tmp/rustup.sh -y --profile minimal --default-toolchain stable --component clippy && rm /tmp/rustup.sh
WORKDIR /repo
ENTRYPOINT ["/repo/tools/linux-test/start.sh"]
