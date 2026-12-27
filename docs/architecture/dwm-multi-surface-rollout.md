# Native DWM multi-surface rollout

Status: stages 1–4 are implemented for the qualified x86-64 native
profile. The normal compositor negotiates `FEATURE_MULTI_SURFACE_V1`
and `FEATURE_RELATED_SURFACE_V1` only for clients offering the respective
capabilities. Existing single-surface clients remain compatible; no extra
process-launch, device or framebuffer authority is granted.

The adapter keeps a single primary process/connection record and independent
surface rows, with reference-counted connection imports and unique stable
shell identities. Admission is limited to one live legacy surface or four
multi surfaces per peer and 32 live surfaces in total. Multi backing budgets
are 64 MiB per peer and 128 MiB globally; retained CPU images are independent
and trimmed on resize or released on unmap. These are bounded logical budgets,
not a blanket guarantee of total system RAM use. Legacy transfer/pointer-mode
extensions remain mutually exclusive with multi; Qt multi-window and Qt related
window binding remain separate capabilities.

The [native witness](../../tools/fixtures/multi_surface_witness/README.md)
checks two independent top-level surfaces from one PID, actual pointer and
keyboard focus, one-surface resize, close of a single surface without
process exit, survivor input and final Exit 0. Real native x86-64 QEMU is the
qualified profile; no hardware or ARM claim.

## Original identity and ownership inventory

The old live binding authenticates IPC sender PID, then finds one ClientState. It also uses that PID as the identity of the only window. This collapses distinct surfaces, even though the GUI-v1 reference model already has a connection-scoped surface/buffer namespace. The native source contains 274 references to PID/connection/surface across the primary files below, including 71 in main.rs alone. This is not a request merely to add an array of extra windows.

| Boundary | Existing path (WM/src) | Required target |
|---|---|---|
| Transport and admission | protocol_pump, bringup, protocol_runtime: sender PID maps to one ClientState; one HELLO, feature set, connection serial, buffer announcements per peer | process-owned Peer/Connection record; route authenticated sender only; dispatch by protocol header.object and accepted server result; object IDs are untrusted per-peer names |
| Buffer lifetime | client_buffers: announced handle/imports/pixel snapshot/frame/copy counters mixed; gpu_scanout chooses client by w.pid | connection-owned one-shot announcements/imports; per-surface retained CPU snapshot from only accepted frame; GPU scanout exact surface + owner mapping, no global object aliases |
| Window lifecycle | window_lifecycle: single surface_lost/ready/win_created/suspended and placement; process reap removes all Win.pid; legacy recreation parks logical Win | real SurfaceKey, separate logical legacy slot; multi destroy/unmap retires only that surface; peer death removes all its surfaces child-first; no stale captures/scene refs |
| Configure/frame callbacks | protocol_runtime reconfigure_client/send_pending_config/complete_desktop_frames; bringup initial resize; main resize Lua state reconciles client.surf_w/h | per-surface ConfigureQueue and commitment; release/frame routing exact object; complete only after real frame composition; visibility/presentation semantics unchanged unless explicitly revised |
| Pointer/capture/focus | main hit tests and pressed_win indices, input_focus and pointer_session.captured_pid; pointer_runtime/pointer_mode; input_lifecycle key owners keyed by PID | internal WindowId/SurfaceKey for each surface, authenticated PID only for send; preserve key cancellation across sibling focus switches and parent retirement |
| Close/min/maximize | main and desktop_actions currently IN_QUIT by PID; window_model reconfigure; close state/effects | per-surface DGUI RequestClose; unrelated sibling remains. Legacy IN_QUIT still receives existing behavior. Process kill/wait exclusively process-owned, never from a surface close |
| Visual and compositing | damage_runtime VisualKey, window_effects alpha/animation/snapshots, window_painter, desktop_navigation, z indices, shell title hover, GPU scanout | unique internal WindowId with surface generation; no PID alias; invalidate stale snapshots/cursor/damage/reconfiguration on map loss |
| Frame pacing | frame_runtime visible(pid), dirty flags and callback completion | visible(WindowId), per-surface dirty, conservative composition until correct partial/damage routing verified |
| Lua policy | desktop_actions grants and geometry, lua_windows Grant(pid,born,workspace), main.observed/focus/events, lua_policy window_id layout/animations | non-reused opaque WindowId (u32 for worker API), never PID/object directly; grant revalidation exact surface generation + current workspace visibility and geometry; popup surfaces excluded from tiling/window-manager Lua policy unless separate explicit policy later |
| Clipboard/drag-drop | transfer_runtime Peer/target PID, source capture, destination opener binding; INP1 and XFR1 sidebands have no surface object | initially explicitly incompatible with multi; legacy-only negotiated feature remains unchanged. A future target-aware XFR protocol must authenticate surface/focus/grab independently |
| Session persistence | window_session stores geometry per app ID; reload re-enters display session with one Placement/client | per-surface live placement across display re-entry, legacy persistence unchanged; first multi scope no persistent multiple-instance geometry and no popup session persistence |
| Process/dock identity | client spawn/wait/reap, app registry, dock process indicator, private Viewer lease | keep actual PID exclusively here (plus IPC); one dock app may own several toplevel windows; existing per-app icon/launcher unchanged |

## Data model

- PeerKey = authenticated connection identity (stable Server ConnId). Peer stores actual PID, app metadata/capabilities, accepted features, one protocol serial stream, ConnectionImports (including pending capability announcements) and bounded collection of live surfaces.
- SurfaceKey = (ConnId, nonzero ObjectId u64), never derive from PID. SurfaceImage binds to this key, not buffer or commit alone. A copied frame cannot cross to another connection/surface, even when numeric IDs coincide.
- SurfaceRecord owns SurfaceKey, role/immutable parent relation from accepted protocol, optional mapped SurfaceImage, per-surface dirty/resize/commit queue, mapping generation, logical window link, and presentation state. Related popup placement is derived from parent content coordinates and actual screen bounds; never allow sibling/foreign parents.
- WindowId = shell-allocated monotonic opaque nonzero u32 (checked nonwrapping, no reuse in session; never a process capability). A separate lookup maps WindowId to SurfaceKey and current generation. Legacy logical slot can retain geometry across destroy/recreate as it does now, but old SurfaceKey/generation, input ownership and Lua grants retire. For negotiated multi each surface has independent shell id. Do not mix incoming client object IDs or PID values into shell tokens. The existing Lua documentation says tokens are opaque, so preserve wire representation and update docs/test semantics rather than treating token as OS process id.
- z order/hit-test records may still use checked vector indices for local iteration, but capture/focus/switcher and deferred actions retain stable identity and revalidate on lookup/removal. Reap and surface remap must cancel all held keys, grab, window drag, animation, configure, scanout and clipboard references before reuse. No pointers held from retired pixel allocations across IPC pump or vector growth.
- Existing protocol supports 64 connections, 64 surfaces per connection, 192 buffers per connection; this is not a sensible live memory budget. First live admission must explicitly bound accepted surfaces/top-levels/popups and aggregate retained CPU bytes/import bytes before allocation, with recoverable errors through the existing protocol serial pipeline. Proposed conservative initial limits (subject to verified configuration and Qt dialog requirements): <=4 live surfaces per peer, <=32 compositor-wide, <=64MiB retained/import budget per peer, <=128MiB global retained budget (checked arithmetic; monitor peak source+copy allocation). Choose final policy after measurement; do not silently make old single-surface limits stricter. Model admission should accept configuration prior to HELLO and reject CREATE/IMPORT/COMMIT within normal serial/error pipeline rather than inventing IPC replies externally. Existing CAP1 buffer object announcement is u32; require SDK shared-buffer object IDs within u32 while surface IDs remain u64 or introduce explicit new negotiated wire only later.

## Stages and acceptance gates

1. **Completed: connection imports vs surface image**. Split native mapping ownership from retained pixel/Frame copy. Legacy adapter still exactly one SurfaceImage, no change to negotiated feature lists. SurfaceImage uses accepted Server::frame + checked SurfaceKey and validation; rebind forces full copy even where numerical buffer/commit IDs coincide. Invalid/missing frame is withheld; retired allocation cannot expose stale metadata. Pure host tests exercise two independent images with a shared borrowed source, separate damage/counters, unmap/remap, cross-connection rebind and invalid copy. Integrate tests in official host suite. Validate native legacy QEMU launch + move/undo/close and screen/layout reentry before accepting.
2. **Completed: live identity seam**. Introduce Peer and SurfaceRecord at accepted CREATE/Destroy, stable WindowId on Win; migrate configure, frame, damage/effects, scanout, focus, Lua grants and local captures from PID to key. Keep old sidebands translated to the sole stable legacy slot. Host cross-sibling identity tests with no new wire advertisement; native legacy native SDK + Peg-E regression, surface recovery/recreation and resize/reload. Avoid broad mechanical replacement of pid: genuine process reap/IPC/lease retains PID.
3. **Completed for the tested x86 native profile: two independent top-level surfaces**. Enable FEATURE_MULTI_SURFACE_V1 only after the actual DWM adapter owns/renders two validated SurfaceRecords. No related bit yet; reject/mask incompatible legacy INP1, POINTER_MODE and DATA_TRANSFER bits according to protocol model. Use standard DGUI header.object for key/pointer/close/configure, map source to correct accepted surface, emit SurfaceGeometry only from actual compositor layout. Test sibling overlapping hit/focus, held-key cancellation, independent partial damage and resize, close one without exiting peer, peer exit retires both, geometry notification exact. Frame callbacks preserve mapped/visible behavior; if needed conservative full paint first, then optimization. No arbitrary client geometry trust.
4. **Completed: anchored native related surfaces; Qt binding pending**. Enable FEATURE_RELATED_SURFACE_V1 only after independent toplevel gate. Immutable same-peer parent and bounded depth checked by protocol; actual parent content placement, popup clipping to screen/parent policy, transient z above parent, workspace ownership inherited, popup input grab scoped to related subtree; outside-click dismissal means surface RequestClose, never process kill. Parent cannot outlive destruction of children; on disconnect retire child-first and cancel focus/grab. Popup not a dock/window/session/Lua tiling target. Negotiate popup bit only when matching binding. Test related focus, popup overlapping independent peer, outside-click dismiss, parent lifecycle and remap, no stale pixels/captures, topology/reload under real QEMU.
5. **Qt bridge and existing applications**. Qt QPlatformWindow remains per QWindow and the single process connection owns IPC. Distinguish QWindow roles, support ordinary related popups through explicit parent surface registration; handle geometry/focus/input only by actual surface object, route close/resize exact surface. Test real Qt separate two toplevels, menu/modal dialogs and transient close; then Peg-E's actual Game/New dialog/menu rather than merely rendered controls. Keep clipboard/XFR/relative pointer unqualified until correctly negotiated surface-aware extensions.

## Protocol extension alignment

The protocol defines bit5 MULTI_SURFACE_V1, bit6 RELATED_SURFACE_V1 (requires bit5), CreateRelatedSurface 0x0015, ROLE_TRANSIENT/ROLE_POPUP and SurfaceGeometry 0x8051. Multi incompatible with INP1, POINTER_MODE and XFR1; model rejects required conflict. Adapter explicitly enables model extension after all corresponding binding gates. Parent relation same live connection, immutable, bounded depth 8, parent unmapped cannot publish child, parent unmap/destroy Busy until child ordering valid. Standard DGUI input and RequestClose carry exact header.object. The live adapter offers bits 5 and 6 for explicitly negotiated peers.

## Public SDK top-level session

`dunit::window::multi::MultiWindowConnection` is an explicit alternative to
the legacy `Window` API. It acquires the same once-per-process transport
owner, requires MULTI and SCREEN_INFO, and retains independent surface IDs,
configure tokens, current buffers, and mapped geometry. Destroying a surface
does not disconnect the application; explicit disconnect owns the whole
session. A stale raster can request redraw at the acknowledged size, and an
uncommittable pending attach retires only that surface. The
[public SDK witness](../../tools/fixtures/sdk_multi_witness/README.md)
was exercised natively in QEMU. Qt's multi-window bridge is a separate package candidate. Related SDK
creation is opt-in via `connect_with_related` and `create_related`. The
[related SDK witness](../../tools/fixtures/sdk_related_witness/README.md)
checks native parent-linked surfaces, advisory refusal and actual input,
child-first retirement and parent survival. This does not claim modal Qt
or native related resize-race recovery.


## Related-surface qualification

Role 3 is a borderless popup anchored in actual parent content coordinates,
with compositor clamping, inherited workspace/visibility and grouped stacking.
Only the foreground group can consume an outside press with an advisory
scoped close request. Declining a close leaves the popup responsive. Role 2
is an anchored decorated transient with its own scoped close; ordinary parent
content presses do not dismiss it (nonmodal scope). Parent/child object
retirement follows the reference model's child-first ordering.

The [related native witness](../../tools/fixtures/related_surface_witness/README.md)
checks actual placement/parent motion, ordinary input, refusal of the first
popup close followed by fresh repaint, second outside dismissal, decorated
transient interaction and scoped close, parent survivor input and final
Exit 0. Existing multi-window, Screen and Peg-E native regressions passed;
foreground group isolation, inherited visibility and root-cycle order also
have targeted host coverage. Exact native mode-reentry while related surfaces
are mapped, arbitrary nested descendants, oversized translucent ARGB
related surfaces, independent transient drag/resize, modality, title updates,
and native hardware/ARM are not qualified. The SDK exposes opt-in related creation; the Qt popup/transient binding
remains a separate milestone.
