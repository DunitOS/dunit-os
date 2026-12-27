# Public SDK related-surface witness
This fixture uses only public SDK window operations for creation, pixel submission, event dispatch, and child-first destruction; it does not construct protocol packets or import capabilities itself.

`connect_with_related(Xrgb8888)` requires MULTI + SCREEN and offers optional RELATED. The Stage4 run checks exact negotiated features 112; uses `create_related` with `Popup` (parent-local 96,70) and `Transient` (parent-local 100,100). A direct parent destroy while a child exists must return EBUSY without disturbing either object.

The ordinary QMP test moves the parent using its visible native title bar and checks exact child geometry, genuine input and repainted badges, refusal of scoped popup close and subsequent response, second popup dismissal, decorated nonmodal transient anchoring and outside parent input, transient-specific close, parent survival and clean exit.

Use `build.sh` with the pinned native toolchain. Stage a disposable normal GUI ISO using `tests/stage.sh` with a verified Stage4 WM ELF and normal base paths (see script's required environment variables); then `python3 tests/live.py ISO OUTPUT --os DUNIT_OS_ROOT --firmware QEMU_FIRMWARE`. The output contains serial, screenshots and a SHA-256 receipt. This does not claim modal Qt support, arbitrary placement, related resize-race cleanup qualification, or ARM/physical-hardware coverage.
