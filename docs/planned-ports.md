# Planned upstream ports

Dunit OS plans native userspace ports of WPE WebKit, Git, and GCC. None is
implemented or qualified by this plan. Keep the ports on Dunit's native ABI
and musl sysroot, with pinned upstream sources and recorded build inputs.
Existing platform and technical milestone acceptance stays unchanged.

## WPE WebKit: a modern browser

[M10](../DUNIT_OS_TECHNICAL_ROADMAP.md#m10--browser) is the browser track.
[WPEPlatform](https://wpewebkit.org/about/architecture.html) provides a
platform interface for rendered buffers and input without requiring GTK or Qt.

- [ ] **Port prerequisites.** Qualify the POSIX and C++ runtime, GLib event
  loop, and process/IPC primitives used by the selected WPE build. Build a
  WPEPlatform adapter for Dunit window surfaces, input and shared buffers.
  Begin with a supported software rendering path; qualify an accelerated path
  separately. Port the [GStreamer multimedia path](https://docs.webkit.org/Ports/WebKitGTK%20and%20WPE%20WebKit/Multimedia.html)
  over Dunit audio/video output with the decoders required for the test media.
- [ ] **Local smoke test.** In QEMU, render a reproducible HTTPS page with
  HTML, CSS, JavaScript and media. Verify input, playback, certificate rejection,
  renderer shutdown and process isolation. Preserve the existing
  [browser network boundary](../DUNIT_OS_TECHNICAL_ROADMAP.md#n6--tls-http-and-browser-network-service):
  no ambient sockets for untrusted content, no bypass of certificate validation.
- [ ] **Public-site acceptance.** On the same named Dunit build, navigate a
  public GitHub repository, read its README and browse the file tree. Play,
  pause and seek a public YouTube video with audio and video. Record the browser
  build, tested URLs and date, plus startup, peak memory and playback results.
  Qualify those workflows on Dunit before claiming support; login and
  DRM-protected media are not part of this first acceptance.

## Git: a native command-line client

Build [upstream Git](https://github.com/git/git/blob/master/INSTALL) against
the Dunit C SDK, not a Linux binary. See
[M6](../DUNIT_OS_TECHNICAL_ROADMAP.md#m6--native-static-musl-and-c-toolchain)
for libc, filesystem and process prerequisites and
[M8](../DUNIT_OS_TECHNICAL_ROADMAP.md#m8--networking-and-platform-services)
for network and trust prerequisites.

- [ ] **Local repositories.** On a persistent Dunit volume, verify the CLI
  can init, add, commit, log, create and switch branches, and reopen a
  repository after reboot. Verify index locking and recovery after an
  interrupted write.
- [ ] **Remote repositories.** Add HTTPS transport with certificate and host
  identity validation. Test clone and fetch against a controlled remote, then
  authenticated push with test credentials. Confirm that credentials stay
  out of config, command arguments and logs, and failed authorization or
  certificate validation rejects the operation. SSH is a separate follow-up.

## GCC: cross-compiler first, native compiler later

Start after qualifying the LLVM/musl C++ runtime in
[P0.2](../DUNIT_OS_PLATFORM_ROADMAP.md#p02-c20--c23-cross-toolchain-x86_64-dunit).
GCC is a follow-on toolchain, not a prerequisite for the existing LLVM SDK.

- [ ] **Cross toolchain.** Build a host GCC targeting `x86_64-dunit` with Dunit
  musl, startup files, assembler/linker integration and target
  [`libgcc` and `libstdc++`](https://gcc.gnu.org/onlinedocs/gccint/Top-Level.html).
  Verify that host libraries do not enter the target link. Run static and PIE
  C/C++ samples in Dunit, including standard library use and C++ exception
  handling.
- [ ] **Native compiler.** Once libc, process creation and filesystem support
  cover the compiler and its tools, build GCC to run on Dunit. Verify that it
  compiles and links programs on Dunit and use it to rebuild a pinned GCC
  stage before claiming self-hosting.
