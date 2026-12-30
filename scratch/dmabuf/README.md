# Zero-copy frames on Linux: a throwaway

`src/`: one program that runs as two processes. The child draws with wgpu into
shared textures (DMA-BUF), and the parent shows them in a GTK window and checks
their pixels. `cargo build --release`, then `./try.sh 2560 1440 1 14` runs it in
a hidden KWin. Variables: `RESIZE=1`, `KILL=2` (kills the child after 2 s),
`OFFLOAD=1`, `SOFT=1` (the child draws in software), and `GSK_RENDERER`.
`src/export.rs` is adapted from Whisker (Apache-2.0).

`bench.patch`: the timing added to the editor and the stage to measure today's
copies (applies to 932fb41), and `run.sh`, which runs it from the repository's
root. `BENCH=static` shows two frames that GTK already has in turn, which is what
its painting costs without uploading ours.

Not part of the engine: this commit is only here to be read later.
