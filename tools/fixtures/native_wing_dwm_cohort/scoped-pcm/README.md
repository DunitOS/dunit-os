# One-transition Wing owner with private PCM: native control

This is a developer-only lifecycle test, not a WebKit port, audio-playback test, network-site test or browser screenshot. It uses the native x86-64 kernel, PID1, sealed DWM and SDK window, unchanged NetRoot/NET_CONNECT grant gate, genuine two-peer PCM service and small native Web/Network controls. The GUI draws a two-color test window, then closes it via actual compositor input. No external peer, host service/GPU or fake PCM server is used.

The combined init feature is `private-wing-scoped-pair-audio`; the matched DWM feature is `private-wing-dwm-web-replacement`. The two audio-client pairs are created only after the authenticated UI submits SELECT. Network keeps its one scoped grant and fixed reserve. Each Web receives UI/Network endpoints 20/21 and its own PCM peer on 23, never fd24 or an IP grant. **UI also has a descriptor 23, but it is its reserved Web-control endpoint, not audio.** Only the trusted service inherits both PCM peers on 23/24. Unused future Web audio is closed on an admitted no-swap shutdown. During a swap the same real PCM owner and Network stay alive; PID1 must reap old Web normally before acknowledging handover.

## Reproduce

Use an isolated x86-64 DunitOS checkout with its exact submodules (including the DWM gitlink), repository Rust toolchain, normal image/build prerequisites, and QEMU. Prepare the real Dunit musl SDK and the compatible LLVM 23.1.5 + builtins described by `../../native_wing_cohort/audio-service/build-native.sh`. No SDK content should be changed by this gate. Set `DUNIT_SYSROOT`, `DUNIT_LLVM_BIN`, `DUNIT_BUILTINS`, and `DUNIT_PB` (matching Dunit-PB checkout); target libc, builtins and Network bootstrap header are hash-checked. Set `OUT` to an absolute, new work directory outside the checkout. Do not use a release or shared build tree: ISO assembly rewrites the checkout's own `build/` staging area.

```sh
make IMAGE_PROFILE=minimal LIMINE_CONFIG=limine_dwm.conf all
bash tools/fixtures/native_wing_dwm_cohort/scoped-pcm/build-roles.sh
bash tools/fixtures/native_wing_dwm_cohort/scoped-pcm/run.sh
```

Set `DUNIT_QEMU_FIRMWARE` if QEMU requires an explicit firmware directory; `ACCEL=tcg` is the tested setting. Both runs use ordinary restricted SLIRP/E1000: the fixture actually opens/closes a permitted TCP socket but performs no external connect. Each genuine Web sends PCM HELLO/STATUS on its sole fd23 using its own sequence numbers and checks typed, formatted replies. No PCM samples are submitted. The second Web must receive STATUS after old Web's actual WAIT. Both cases require a real DHCP lease; a fixed sleep is not readiness.

Acceptance is stricter than a final marker. `verify_guest.py` matches observed role PIDs to the kernel's own EXIT/WAIT lines, normal owner status, authenticated RETIRED, UI/DWM reap, exact eligible role cardinality (4/5), real same-Network continuity, no Web IP, and mapped/unmapped controlled window pixels. Failing any check is not a pass. Browser COOP signals, actual WebKit media, real HTTPS and site pixels must be qualified separately with genuine browser processes.

The ordinary stock/singleton features, single-audio catalog, raw kernel/net/audio/GUI contracts and system policies are not changed by this test. Never enable the combined profile on release images by default.
