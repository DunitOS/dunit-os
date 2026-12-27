# Extended Related native popup + decorated transient witness

Ordinary same-process test fixture for Stage4. Negotiates exactly MULTI +
RELATED bits 5 and 6 (value 96). No fallback, legacy bits, privileged calls or
synthetic DGUI events. Uses authenticated bootstrap, strict native GUI-v1 packet
codec, ordinary capability-backed XRGB buffers and release/destroy barriers.

Parent 440×300 orange, popup 220×130 blue at content-local (96,70). Real
parent title drag (+120,+70), popup exact anchored movement, actual popup
click/key B. First ordinary outside close refused, popup remains visible and
new actual D key repaints green badge. Second outside press consumed and
scoped RequestClose; popup destroyed first. Parent remains visible, accepts
actual A key and creates one decorated transient 240×150 green, local
(100,100). Real parent title drag (-80,+60) must carry transient precisely.
Actual ordinary parent content click while transient shown is delivered without
auto-dismiss (nonmodal scope). Actual transient click/T key updates badge,
red close scopes only transient. Parent then accepts E key and repaints green
badge, red close exits normally and compositor reaps. The QMP test checks
actual geometry, screenshot pixel badges and strict lifecycle/input order.

Build using the pinned Rust nightly, SDK target and locked offline dependencies.
Run build.sh from this directory within the DunitOS checkout. See tests/stage.sh
for explicit input paths to a disposable ISO; set DUNIT_STAGE3_WM to the exact
native compositor candidate under test. Run tests/live.py ISO OUTPUT
--os /path/to/OS --firmware /path/to/qemu/firmware. The QMP test gates on actual
GUI protocol events, pixels, process exit and reaping; it does not fabricate
guest events. It does not qualify nested children, parent minimize/reload,
background activation, general modality, full Qt/GPU/ARM or security properties.
