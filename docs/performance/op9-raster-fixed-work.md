# OP9 raster fixed-work checks

Agreement between the serial and threaded paths does not itself prove the
intended scene ran. For example, a broken simulation or painter can produce
the same wrong pixels on both paths. The current reference now requires the
existing fixed-scene checksum `3693560208944190779` on every trial. The host
suite computes it independently of the guest publication and worker machinery
by running the same pure raster source for all sixteen frame updates.

Each guest trial records completed worker frames, not just whether a worker
was offered. The one-lane trial must complete zero frames on the worker; the
two-lane trial must complete sixteen. This confirms the worker rendered its
share; it does not measure overlap or prove that two guest processes ran at
the same instant. The measured trials still require one accepted publication
per frame and a successful frame-completion interval.

The reference report rejects missing worker evidence and agreement on the wrong
checksum. The [historical raster measurements](op7.md#fixed-game-and-native-raster-workers)
remain evidence as recorded; they do not contain the new explicit per-trial
worker count. Build a current fixture rather than using an older raster ISO
with this strict reference. The oracle change does not add a timing result.

A separate four-vCPU QEMU TCG boot of the stock SDK terminal image passed the
strict check: six ordered one-/two-lane pairs, sixteen frames per trial,
the pinned checksum, zero versus sixteen completed worker frames and clean
worker join and client exit. This is a fixed-work correctness result, not a
new KVM, single-vCPU or scaling measurement.
