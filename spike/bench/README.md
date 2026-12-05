# Spike benchmarks

Everything runs from `spike/`. Tools and outputs live in `target/bench/` (git-ignored).

1. Tools (no sudo): `cargo install --root target/bench/tools alacritty hyperfine`
2. Build: `cargo build --release --workspace`
3. Run, in this order (each opens short-lived terminal windows on your desktop):
   - `bench/throughput.sh` (`RUNS=5` by default)
   - `bench/idle.sh`
   - `bench/memory.sh`
   - `bench/vtebench.sh` (`MAX_SECS=5` by default), then `bench/vtebench_interleaved.sh` for the interleaved A/B rounds
   - `cargo run --release -p spike_server --example parse_bench` (headless parser baseline)
   - `--shape-rows` cost: run the throughput spike-inproc command with `--shape-rows --metrics FILE`.
4. Latency, with the owner at the screen: Typometer under XWayland (start each terminal with
   `WAYLAND_DISPLAY=` unset), plus `spike_client --metrics FILE` while typing; read
   `key_to_frame_us` from the CSV.

Record the CPU governor (`/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor`) and the load
average with every run. Numbers are only comparable within one session.
