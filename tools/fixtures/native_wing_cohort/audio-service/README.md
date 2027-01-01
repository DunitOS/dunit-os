# Opt-in native Wing PCM service

This is the fixed private one-Web PCM service for the separate `private-wing-audio-fixture` init feature. It is not a PulseAudio-compatible protocol, not a stock service or a public ABI. PID1 grants precisely the existing typed local packet endpoint; only NetworkProcess retains the existing network scope. The service alone owns `/dev/audio`. The native fixed entry refuses wrong argv, wrong endpoint type, extra descriptors and network environment. The mixer core supports bounded private slots, but the selected native fixed startup admits one Web client. No kernel changes, new rights, or stock activation.

The corrected pump sends only real queued PCM. An empty running queue does not justify inventing samples while the hardware already has a runway. A pending END with idle peers drains actual hardware; a missing peer contributes zero only when another peer has real data. Device errors remain failures. Existing wire fields, ring bounds, sequence and gain/mute semantics are unchanged.

Run `./host-tests.sh` for actual host process and core controls. Run `DUNIT_SYSROOT=... DUNIT_LLVM_BIN=... DUNIT_BUILTINS=... ./build-native.sh` using the pinned strict native SDK. The static native service SHA256 is `17b7dc56464073df1a48f3165cff220b1439eed9ac28ebb07ad662e32444d3d9`. The earlier service inserted exact 256/512 frame zero runs between 960-frame PCM packets in the actual native browser; this was diagnosed from the independently recorded HDA waveform, not hidden by weakening the sound check. The new exact paced host process receives twelve 960-frame packets and drains 11520 contiguous stereo frames. Host fixed-startup negatives and the existing multi-peer core/retirement tests pass.

The exact tested boot supervisor source is a separately opt-in build on OS base `4823dfa57f34622b99f161e6bfdd88cf4be26b46` with native init SHA256 `f710e606c7b78418c57bfab2887b9a91fe82dec80855135362c23fcf132b0772`. Actual development ISO SHA256 `8d3fe73383b98cd9e65e9f5839ad5afe121c9c98e7248aad9f6ada939bea0a6e` passed both direct and muxed MediaSource native Wing CPU/TCG acceptance, actual 997Hz stereo S16 48kHz, all pause/seek/reload/close holds quiet, genuine Web/Network/Audio/UI zero reaps. See Wing-Browser's CPU media handoff for exact scope and browser source. This does not claim stock/physical device/recording/public internet qualification.

## Separate two-peer service candidate (one Web replacement)

`build-native.sh --scoped-pair` selects a different static service build in
`out/scoped-pair/` (or an explicitly fresh `OUT`). The one-peer entry is the
unchanged default. Neither executable accepts a runtime peer count or fd list.
Only the pair binary accepts `--dunit-private-wing-audio-pair`: it requires
both fixed inherited, nonblocking local packet endpoints, 23 and 24, and
refuses every other non-stdio descriptor and nonempty network environment.
Only the service talks to the PCM device. Its existing bounded per-peer state
and mixer are unchanged. EOF drops that slot's unsubmitted samples; it cannot
withdraw already submitted samples. One EOF does not stop the other peer.

This change is **service-side only**. In the future combined opt-in profile,
PID1 must create two genuinely distinct pairs itself at SELECT. The existing
endpoint metadata proves a descriptor's type, not its unique peer identity.
Do not derive two slots by dup'ing one pair. Give the service the two service
ends once, close the supervisor's copies, and give *only* the original Web the
first client end as local fd23. Keep the second client end parked CLOEXEC in
PID1 until the single permitted replacement; only that Web gets it as its own
local fd23. Both Web roles retain the existing Web audio arg, no `/dev/audio`
claim and no IP scope. No audio end is given to UI, Network or DWM. When no
replacement is needed, close the parked peer **before waiting for the audio
service**. Actual launch failure and cancellation must close parked/unused
ends and reap the exact children. Never restart the service just to switch
peers or conclude clean close from a closed endpoint alone.

`host-tests.sh` exercises the default regressions plus real pair-service child
processes: wrong startup/descriptor/environment refusals, both peer closure
orders, malformed old peer, independent counters, exact sink bytes, and two
separately reaped client processes each inheriting only fd23. This is host
transport and mixer evidence, **not** a DunitOS boot, a physical audio test or
a browser/media qualification. A native combined profile must still observe
old and new Web, the same Audio and Network, actual zero-status reaps, correct
PCM before/after swap, and clean no-swap shutdown. No kernel/public ABI or
boot supervisor changes are part of this candidate.
