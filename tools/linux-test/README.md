# Test Linux audio from a Mac

Run `tools/linux-test/run.sh` for Linux Clippy and the live microphone and speaker tests, or append a command to run it inside the same unprivileged audio session. The speaker test plays a marker followed by a 1 kHz tone into `pocketperiph_speaker` using `paplay`; it checks that capture contains the tone and not the previous player's audio. Docker mounts the checkout read-only; build output and the session disappear with the container. The default test does not publish any ports or require a phone.

Use `tools/linux-test/run.sh --stress` to repeat the same checks with one busy CPU worker. The `Audio/Source/Virtual` node is a selectable microphone. A passive F32LE feed writes to its input. Only links **from** the microphone count as readers: neither that feed nor its stream state can keep the phone microphone enabled.

The external-removal regression probe is opt-in: `tools/linux-test/run.sh cargo test -p pocketperiphd --test pipewire writes_fail_after_external_removal -- --ignored`. It forcibly destroys a live node. Run it only in the disposable container: that operation has also terminated the Ubuntu 24.04 PipeWire daemon during testing. Normal source shutdown does not use this operation.

## Real phone

The container runs its private audio graph at 48 kHz with a 20 ms quantum. This leaves scheduling headroom without realtime privileges; it does not change the host audio graph or the source's requested 10 ms latency.

1. Create a writable output directory on the Mac: `mkdir -p /tmp/pocketperiph-recordings`.
2. Start the daemon: `OUTPUT_DIR=/tmp/pocketperiph-recordings tools/linux-test/run.sh --phone`.
3. On the Mac, run `adb reverse tcp:47800 tcp:47800`, then connect the phone app. Only host loopback is published. Inside the container a TCP forwarder connects port 47800 to the daemon's loopback port 47801.
4. After the phone handshake, run `docker exec pocketperiph-phone tools/linux-test/record.sh 8 /out/mic.wav` in another terminal. Starting the recorder makes the daemon request phone audio on its next consumer poll; speak into the phone until the recorder exits. With no other readers, capture switches off again. Listen on the Mac with `afplay /tmp/pocketperiph-recordings/mic.wav`. The script refuses to record another device if the PocketPeriph source is missing.
5. To stop, use `docker stop pocketperiph-phone`.
