# Foreground SDK glyph cache pressure

Run the foreground-only fixture with the standard SDK terminal boot:

```sh
python3 tools/test_sdk_glyph_pressure_cli.py --output build/glyph-pressure
```

The runner installs only the checked executable under `/app`; it does not
register the command as a DWM desktop application. Use `--prepare-only` to
build the exact CLI, ELF check and minimal overlay without launching QEMU.
Use `--verify-only PATH` to check the named foreground command in a saved
serial log, separately from any commands that ran later in that boot.

The fixture compares all 640 real outline masks with uncached rasterizer
output, including every byte and offset, through evictions and refills.
It checks both budgets and uses referenced masks to distinguish a real
LRU hit from a recreated glyph. It must report the exact-mask witness
and return code zero under its own foreground path.

The foreground fixture passed in a QEMU TCG boot of the exact cache change.
A later, separate desktop setup command in that boot rejected the test
CLI's catalog manifest: backdrop failed and raster was not launched. Neither is
qualified. This standalone recipe omits the unnecessary registration.
The [host churn comparison](glyph-cache-pressure.md) is separate; the
native correctness check is not a timing measurement.
